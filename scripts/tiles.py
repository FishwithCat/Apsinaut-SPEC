# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Build nested, independently checked cube tiles. Run after prepare.py."""
from concurrent.futures import ThreadPoolExecutor
from datetime import date
from pathlib import Path
import json
import struct
from functools import partial
import zlib

import numpy as np
import rasterio
from rasterio.warp import transform
import prepare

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
    global world, egm, island, dem, local_geoid, geoid_transform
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


def heights(lat, lon):
    # One sampler at every level, including sibling and face boundaries.
    h = prepare.sample(world, (lon+180)*60+.5, (90-lat)*60-.5)
    region = (abs(lat-19.55)<.95) & (abs(lon+155.45)<1.05)
    if region.any():
        la, lo = lat[region], lon[region]
        d = np.maximum(abs(la-19.55)-.85, abs(lo+155.45)-.95)
        z = prepare.sample(island, (lo+157)*3600, (21-la)*3600)
        h[region] += np.clip(1-d*10,0,1)*(z-h[region])
    geoid = prepare.sample(egm, (lon+180)*24, (90-lat)*24)
    h = np.maximum(0, h) + geoid*np.clip(h/120,0,1)
    near = (abs(lat-LAT)<.05) & (abs(lon-LON)<.05)
    if near.any():
        la, lo = lat[near], lon[near]
        x, y = map(np.asarray,transform("EPSG:4326", "EPSG:32605", lo, la))
        margin = np.minimum.reduce([x-258000,262000-x,y-2146000,2150000-y])
        z = prepare.sample(dem, (x-258000)*4-.5, (2150000-y)*4-.5)
        i,j = geoid_transform * (lo+360,la)
        z += prepare.sample(local_geoid,i-.5,j-.5)
        h[near] += np.clip(margin/250,0,1)*(z-h[near])
    assert np.isfinite(h).all() and h.min() >= 0 and h.max() < 9000
    return np.rint(np.minimum(h,6000)*10 + np.maximum(h-6000,0)).astype("<u2")


def coords(face, level, x, y):
    scale = 2. / (N << level)
    u = ((x[:,None,None]*N + np.arange(N+1))*scale-1)
    v = ((y[:,None,None]*N + np.arange(N+1)[:,None])*scale-1)
    a,b,c = np.roll(np.broadcast_arrays(1-2*(face%2),u,v),face//2,axis=0)
    return np.degrees(np.arctan2(c,np.hypot(a,b))), np.degrees(np.arctan2(b,a))


def children(face, level, x, y):
    if level >= 20 or (level >= 6 and face != 1):
        return []
    if level >= 6:
        # Only -X covers Hawaiʻi. Test the centre plus a conservative
        # half-diagonal so refinement always includes complete sibling groups.
        u,v = ((i*2+1)/(1<<level)-1 for i in (x,y))
        lon = np.degrees(np.arctan2(u,-1.))
        lat = np.degrees(np.arctan2(v,np.hypot(1,u)))
        pad = 90/(1<<level)
        if level < 13:
            if abs(lat-19.55) > .82+pad or abs(lon+155.45) > .8+pad:
                return []
        else:
            radius = .025 if level < 17 else [.005,.0025,.0012][level-17]
            if max(abs(lat-LAT),abs(lon-LON)) > radius+pad:
                return []
    return [(2*x+i,2*y+j) for j in range(2) for i in range(2)]


def metres(a):
    h = a.astype(float)
    return np.minimum(h,60000)*.1 + np.maximum(h-60000,0)


def build():
    # Each 2x2 group of child samples estimates its parent's geometric error.
    # The centre in the renderer's eight-triangle fan is a grid point.
    entries = {}
    sizes = {}
    packs = [(CACHE/f"{s}.blocks").open("wb") for s in ("base","detail")]
    for face in range(6):
        keys = [(0,0)]
        level = 0
        while keys:
            print(face,level,len(keys),flush=True)
            sizes[level] = sizes.get(level,0)+len(keys)
            for start in range(0,len(keys),128):
                batch = keys[start:start+128]
                lat,lon = coords(face,level,*np.array(batch).T)
                tiles = heights(lat,lon)
                h = metres(tiles)
                error = np.maximum.reduce([
                    abs(h[:,:,1::2]-(h[:,:,0:-1:2]+h[:,:,2::2])*.5).max((1,2)),
                    abs(h[:,1::2,:]-(h[:,0:-1:2,:]+h[:,2::2,:])*.5).max((1,2)),
                    abs(h[:,1::2,1::2]-(h[:,0:-1:2,0:-1:2]+h[:,2::2,2::2]+
                                       h[:,0:-1:2,2::2]+h[:,2::2,0:-1:2])*.25).max((1,2))])
                for (x,y),tile,err,z in zip(batch,tiles,error,h):
                    if level:
                        parent = entries[face,level-1,x//2,y//2]
                        parent[0] = max(parent[0],err)
                    data = zlib.compress(tile.tobytes(),4) if tile.any() else b""
                    packs[int(level>9)].write(data)
                    entries[face,level,x,y] = [0.,float(z.min()),float(z.max()),len(data),zlib.crc32(data)]
            keys = [child for x,y in keys for child in children(face,level,x,y)]
            level += 1
    for f in packs:
        f.close()
    for (face,l,x,y), (err,low,high,_,_) in reversed(entries.items()):
        if l:
            p = entries[face,l-1,x//2,y//2]
            p[0],p[1],p[2] = max(p[0],err),min(p[1],low),max(p[2],high)
    files = {}
    for detail,name in enumerate(("base","detail")):
        index = b"".join(struct.pack("<BBIIfffHI",*key,*v) for key,v in entries.items()
                         if (key[1]>9)==detail)
        path = OUT/(name+".tiles")
        with path.open("wb") as f:
            f.write(struct.pack("<4sII",b"APS3",len(index),zlib.crc32(index)))
            f.write(index)
            f.write(Path(packs[detail].name).read_bytes())
        Path(packs[detail].name).unlink()
        files[path.name] = dict(bytes=path.stat().st_size,sha256=prepare.digest(path))
    return sizes,files


if __name__ == "__main__":
    files = inputs()
    read_sources()
    sizes,outputs = build()
    report = dict(date=date.today().isoformat(), attribution=NOTICE,
                  sources="NOAA NCEI ETOPO 2022 doi:10.25921/fd45-gt74, NGA EGM2008, Copernicus GLO-30, USGS 3DEP HI_Volcano_2019_D19, NOAA NGS GEOID12B",
                  coordinates="WGS84 geodetic normal cube; ellipsoid metres, sea=0; EGM2008 fade 0-120 m, GEOID12B summit blend 250 m",
                  cells=N, levels=sizes,outputs=outputs,inputs=files)
    (OUT/"tiles.json").write_text(json.dumps(report,indent=2,ensure_ascii=False)+"\n")
