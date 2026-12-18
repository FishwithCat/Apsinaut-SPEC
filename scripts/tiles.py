# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Build APS4 from the pinned tiles.json sources. Preserve the APS3 fallback."""
from concurrent.futures import ThreadPoolExecutor
import math
import tempfile
import warnings
from contextlib import ExitStack
from pathlib import Path
import json
import struct
from functools import partial
import zlib

import numpy as np
import rasterio
from rasterio.warp import transform
import prepare
import water

CACHE = Path("data/m03")
OUT = prepare.OUT
GLO = "https://copernicus-dem-30m.s3.amazonaws.com"
SOURCES = {
    "world.tif": "https://www.ngdc.noaa.gov/mgg/global/relief/ETOPO2022/data/60s/60s_surface_elev_gtif/ETOPO_2022_v1_60s_N90W180_surface.tif",
    "egm08.tif": "https://cdn.proj.org/us_nga_egm08_25.tif",
}
for lat, lon in [(18,156), (19,157), (19,156), (19,155), (20,157), (20,156)]:
    key = f"N{lat}_00_W{lon}"
    stem = f"Copernicus_DSM_COG_10_{key}_00_DEM"
    SOURCES[key+".tif"] = f"{GLO}/{stem}/{stem}.tif"

N = 32
LAT, LON = 19.403315589686887, -155.29243806030556
NOTICE = ("produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus "
          "Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved.")


def inputs():
    CACHE.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(3) as pool:
        files = list(pool.map(partial(prepare.fetch, cache=CACHE), SOURCES.items()))
    previous = json.loads((OUT/"manifest.json").read_text())
    for item in previous["inputs"]:
        if item["name"] in prepare.TILES or item["name"] == "geoid.tif":
            assert prepare.digest(prepare.CACHE/item["name"]) == item["sha256"]
            files.append(item)
    manifest = OUT/"tiles.json"
    if manifest.exists() and files != json.loads(manifest.read_text())["inputs"]:
        raise ValueError("Source checksums differ from assets/tiles.json")
    return files


def read_sources():
    global world, egm, island, dem, local_geoid, geoid_transform, hydro, lake_level
    _, shapes = water.sources()
    hydro = water.raster(shapes, -180, 90, 360, 180, 60)
    lake_level = json.loads((OUT/"water.json").read_text())["dead_sea"]["ellipsoid_m"]
    with rasterio.open(CACHE/"world.tif") as src:
        assert src.shape == (10800,21600) and src.bounds.left == -180
        world = np.pad(src.read(1), ((0,0),(1,1)), mode="wrap")
        assert world.min() > -12000 and world.max() < 9000
    with rasterio.open(CACHE/"egm08.tif") as src:
        assert src.shape == (4321,8640) and src.tags()["AREA_OR_POINT"] == "Point"
        egm = np.pad(src.read(1), ((0,0),(0,1)), mode="wrap")
    island = np.zeros((10800,10800), np.float32)
    for key in SOURCES:
        if not key.startswith("N"):
            continue
        with rasterio.open(CACHE/key) as src:
            assert src.shape == (3600,3600) and src.tags()["AREA_OR_POINT"] == "Point"
            x = round((src.bounds.left+157)*3600+.5)
            y = round((21-src.bounds.top)*3600+.5)
            island[y:y+3600,x:x+3600] = src.read(1)
    assert 4100 < island.max() < 4300 and island.min() > -100
    with rasterio.open(prepare.CACHE/"geoid.tif") as src:
        local_geoid, geoid_transform = src.read(1), ~src.transform
    dem = np.full((16000,16000), np.nan, np.float32)
    for key in prepare.TILES:
        with rasterio.open(prepare.CACHE/key) as src:
            x = round((src.bounds.left-258000)*4)
            y = round((2150000-src.bounds.top)*4)
            dem[y:y+2000,x:x+2000] = src.read(1)
    assert dem.min() > 0 and dem.max() < 2000


def heights(lat, lon, *, regional=True):
    # One sampler at every level, including sibling and face boundaries.
    h = prepare.sample(world, (lon+180)*60+.5, (90-lat)*60-.5)
    region = regional & (abs(lat-19.55)<.95) & (abs(lon+155.45)<1.05)
    if region.any():
        la, lo = lat[region], lon[region]
        d = np.maximum(abs(la-19.55)-.85, abs(lo+155.45)-.95)
        z = prepare.sample(island, (lo+157)*3600, (21-la)*3600)
        h[region] += np.clip(1-d*10,0,1)*(z-h[region])
    geoid = prepare.sample(egm, (lon+180)*24, (90-lat)*24)
    # Keep depressions on land. Exclude coastal bathymetry leaking into
    # coarse mixed cells and the existing clipped regional DSM.
    x = ((lon+180)*60).astype(int) % 21600
    y = np.minimum(((90-lat)*60).astype(int), 10799)
    kind = hydro[y, x]
    interior = (kind != 1) & ~region & (h >= -500)
    for i,j in [(1,0),(-1,0),(0,1),(0,-1)]:
        interior &= hydro[np.clip(y+j,0,10799), (x+i)%21600] != 1
    h = np.where(interior, h, np.maximum(0, h))
    h += geoid*np.clip(abs(h)/120,0,1)
    h[kind == 4] = lake_level
    near = regional & (abs(lat-LAT)<.05) & (abs(lon-LON)<.05)
    if near.any():
        la, lo = lat[near], lon[near]
        x, y = map(np.asarray,transform("EPSG:4326", "EPSG:32605", lo, la))
        margin = np.minimum.reduce([x-258000,262000-x,y-2146000,2150000-y])
        z = prepare.sample(dem, (x-258000)*4-.5, (2150000-y)*4-.5)
        i,j = geoid_transform * (lo+360,la)
        z += prepare.sample(local_geoid,i-.5,j-.5)
        h[near] += np.clip(margin/250,0,1)*(z-h[near])
    assert np.isfinite(h).all() and h.min() >= -650 and h.max() < 9000
    return np.rint(h*10).astype("<i4")


def coords(face, level, x, y, cells=N):
    scale = 2. / (cells << level)
    u = ((x[:,None,None]*cells + np.arange(cells+1))*scale-1)
    v = ((y[:,None,None]*cells + np.arange(cells+1)[:,None])*scale-1)
    a,b,c = np.roll(np.broadcast_arrays(1-2*(face%2),u,v),face//2,axis=0)
    return np.degrees(np.arctan2(c,np.hypot(a,b))), np.degrees(np.arctan2(b,a))


CONFIG = json.loads(Path(__file__).with_name("coverage.json").read_text())
R = 6399594.  # upper bound on the WGS84 radius of curvature
ROW = struct.Struct("<fffQIIQI")  # error, low, high, block and child page
HEADER = struct.Struct("<4sI4sI")


def depth(region):
    # Limit the distance to the nearest grid sample (half a cell
    # diagonal), stopping at native source spacing. Propagate measured
    # vertical residuals independently for runtime screen-space LOD.
    if min(region["source_m"],region["max_error_m"]) <= 0:
        raise ValueError("Expected positive metric resolution and tolerance")
    spacing = max(region["source_m"], math.sqrt(2)*region["max_error_m"])
    return min(20, max(0, math.ceil(math.log2(2*R/N/spacing))))


def children(face, level, x, y):
    return [(face, level+1, 2*x+i, 2*y+j) for j in range(2) for i in range(2)]


def intersects(key, bounds):
    west,south,east,north = bounds
    if south == -90 and north == 90 and east-west == 360:
        return True
    face,level,x,y = key
    u,v = ((i*2+1)/(1<<level)-1 for i in (x,y))
    a,b,c = (1-2*(face%2),u,v)
    for _ in range(face//2):
        a,b,c = c,a,b
    lat = math.degrees(math.atan2(c,math.hypot(a,b)))
    lon = math.degrees(math.atan2(b,a))
    pad = math.degrees(math.sqrt(2)/(1<<level))
    if lat+pad < south or lat-pad > north:
        return False
    if abs(lat)+pad >= 90:
        return True
    span = pad/math.cos(math.radians(abs(lat)+pad))
    width = east-west if east >= west else east-west+360
    return abs((lon-west-width/2+180)%360-180) <= span+width/2


def neighbors(key):
    face,l,x,y = key
    n = 1<<l
    for i,j in ((x-1,y),(x+1,y),(x,y-1),(x,y+1)):
        if 0 <= i < n and 0 <= j < n:
            yield face,l,i,j
        else:
            d = [(1-2*(face%2))*n, 2*i+1-n, 2*j+1-n]
            k = face//2
            d = d[-k:]+d[:-k]
            axis = max(range(3),key=lambda a:abs(d[a]))
            coord = lambda a: min(n-1,(d[a%3]+n+1)*n//(2*n+2))
            yield axis*2+int(d[axis]<0),l,coord(axis+1),coord(axis+2)


def plan(regions=CONFIG["regions"]):
    splits = set()
    for region in regions:
        level = depth(region)
        todo = [(f,0,0,0) for f in range(6)]
        while todo:
            key = todo.pop()
            if key[1] < level and intersects(key,region["bounds"]):
                splits.add(key)
                todo.extend(children(*key))
    # A split needs a same-level neighbour on every edge, including
    # across faces. Close this set from the leaves up.
    todo = list(splits)
    while todo:
        key = todo.pop()
        if key[1]:
            for f,l,x,y in neighbors(key):
                parent = (f,l-1,x//2,y//2)
                if parent not in splits:
                    splits.add(parent)
                    todo.append(parent)
    return splits


def build(folder):
    splits = plan()
    sizes = {}
    version = CONFIG["version"]
    def new(name, layer, crc=0):
        f = stack.enter_context((folder/name).open("wb"))
        f.write(HEADER.pack(b"APS4",version,layer,crc))
        return f
    with ExitStack() as stack:
        index = new("earth.aps4",b"ROOT")
        index.write(bytes(6*ROW.size))
        detail = new("detail.aps4",b"DETL")
        roots = []
        for face in range(6):
            base = new(f"face{face}.aps4",f"DEM{face}".encode())
            keys = [(face,0,0,0)]
            entries = {}
            while keys:
                level = keys[0][1]
                output = index if level <= 6 else base if level <= 9 else detail
                print(face,level,len(keys),flush=True)
                sizes[level] = sizes.get(level,0)+len(keys)
                for start in range(0,len(keys),128):
                    batch = keys[start:start+128]
                    lat,lon = coords(face,level,*np.array(batch).T[2:])
                    tiles = heights(lat,lon)
                    h = tiles.astype(float)*.1
                    error = np.maximum.reduce([
                        abs(h[:,:,1::2]-(h[:,:,0:-1:2]+h[:,:,2::2])*.5).max((1,2)),
                        abs(h[:,1::2,:]-(h[:,0:-1:2,:]+h[:,2::2,:])*.5).max((1,2)),
                        abs(h[:,1::2,1::2]-(h[:,0:-1:2,0:-1:2]+h[:,2::2,2::2]+
                                           h[:,0:-1:2,2::2]+h[:,2::2,0:-1:2])*.25).max((1,2))])
                    for key,tile,err,z in zip(batch,tiles,error,h):
                        if level:
                            _,_,x,y = key
                            parent = entries[face,level-1,x//2,y//2]
                            parent[0] = max(parent[0],err)
                        # Byte shuffle signed decimetres before deflate.
                        data = zlib.compress(tile.view("u1").reshape(-1,4).T.tobytes(),4) if tile.any() else b""
                        entries[key] = [0.,float(z.min()),float(z.max()),output.tell(),len(data),zlib.crc32(data),0,0]
                        output.write(data)
                keys = [c for k in keys if k in splits for c in children(*k)]
            for key,e in reversed(entries.items()):
                if key in splits:
                    page = b"".join(ROW.pack(*entries[c]) for c in children(*key))
                    e[6:] = index.tell(),zlib.crc32(page)
                    index.write(page)
                _,l,x,y = key
                if l:
                    p = entries[face,l-1,x//2,y//2]
                    p[:3] = max(p[0],e[0]),min(p[1],e[1]),max(p[2],e[2])
                else:
                    roots.append(ROW.pack(*e))
        index.seek(0)
        index.write(HEADER.pack(b"APS4",version,b"ROOT",zlib.crc32(b"".join(roots))))
        index.writelines(roots)
        with warnings.catch_warnings():
            warnings.simplefilter("ignore", rasterio.errors.NotGeoreferencedWarning)
            with rasterio.open(OUT/"world.png") as src:
                assert src.shape == (1350,2700) and src.count == 4
                maps = new("world.aps4",b"RGBA")
                for l in range(11):
                    image = src.read(out_shape=(4,1350>>l,2700>>l),
                                     resampling=rasterio.enums.Resampling.average)
                    data = zlib.compress(image.transpose(1,2,0).tobytes(),4)
                    maps.write(struct.pack("<II",len(data),zlib.crc32(data)))
                    maps.write(data)
    return sizes


def manifest(sizes,outputs):
    source = json.loads((OUT/"tiles.json").read_text())
    return dict(config=CONFIG, date=source["date"], sources="tiles.json", world="manifest.json",
                hydrography="water.json", coordinates="WGS84 ellipsoid metres, EGM2008 fade |h| 0-120 m, ocean zero, negative ETOPO inland to -500 m with one cell ocean exclusion, Dead Sea north at December 2021 level, GEOID12B summit blend 250 m", attribution=source["attribution"],
                processing="Dyadic normal cube, bilinear heights, signed decimetres, byte planes + zlib. Blue Marble RGBA 2700x1350, 11 area-average levels.",
                cells=N, levels=sizes, outputs=outputs,
                temporary_bytes=sum(v["bytes"] for v in outputs.values()))


if __name__ == "__main__":
    inputs()
    assert prepare.digest(OUT/"world.png") == json.loads((OUT/"manifest.json").read_text())["outputs"]["world.png"]
    read_sources()
    with tempfile.TemporaryDirectory(dir=CACHE) as temp:
        folder = Path(temp)
        sizes = build(folder)
        outputs = {p.name:dict(bytes=p.stat().st_size,sha256=prepare.digest(p)) for p in sorted(folder.iterdir())}
        report = manifest(sizes,outputs)
        for p in folder.iterdir():
            p.replace(OUT/p.name)
        (OUT/"aps4.json").write_text(json.dumps(report,indent=2)+"\n")
