# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Build the installed APS4 terrain extension without rewriting global parents."""
import json
from pathlib import Path
import struct
import sys
import zlib

import numpy as np
import rasterio

import tiles as t
from prepare import digest, fetch, sample

CACHE = Path("data/m22")
OUT = t.OUT/"packs/himalaya"
BOUNDS = [86.69, 27.76, 87.16, 28.21]
FADE = .055
REGIONS = [
    dict(bounds=BOUNDS, source_m=30, max_error_m=65),
    dict(bounds=[86.79, 27.84, 87.06, 28.14], source_m=30, max_error_m=35),
    dict(bounds=[86.88, 27.94, 86.97, 28.04], source_m=30, max_error_m=20),
]
KEY = struct.Struct("<BBHH")
URL = "https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM"


def sources(pilot=False):
    urls = {}
    for lat in (27, 28):
        for lon in (86, 87):
            stem = f"Copernicus_DSM_COG_10_N{lat}_00_E{lon:03}_00_DEM"
            name = f"N{lat}" + ("E087" if lon == 87 else "") + ".tif"
            urls[name] = f"{t.GLO}/{stem}/{stem}.tif"
    CACHE.mkdir(exist_ok=True, parents=True)
    if pilot:
        reference = json.loads(Path("docs/m22/reference.json").read_text())
        item = next(i for i in reference["inputs"] if i["name"]=="15s.tif")
        if fetch((item["name"],item["url"]), CACHE) != item:
            raise ValueError("15 arcsec reference mismatch")
        inputs = [item]
    else:
        inputs = [fetch(item, CACHE) for item in urls.items()]
    base = json.loads((t.OUT/"tiles.json").read_text())
    t.CACHE.mkdir(exist_ok=True, parents=True)
    for item in base["inputs"]:
        if item["name"] in ("world.tif", "egm08.tif"):
            raw = fetch((item["name"], item["url"]), t.CACHE)
            if raw["sha256"] != item["sha256"]:
                raise ValueError(f"base input version mismatch: {item['name']}")
            inputs.append(item)
    manifest = OUT/"pack.json"
    if not pilot and manifest.exists() and inputs != json.loads(manifest.read_text())["inputs"]:
        raise ValueError("terrain input version mismatch")
    return inputs


class Survey:
    def __init__(self, inputs):
        self.pilot = inputs[0]["name"] == "15s.tif"
        if self.pilot:
            with rasterio.open(CACHE/inputs[0]["name"]) as src:
                assert list(src.bounds) == [75.,15.,90.,30.]
                self.dsm = src.read(1)
        else:
            self.dsm = np.empty((7200, 7200), "f4")
            for item in inputs[:4]:
                with rasterio.open(CACHE/item["name"]) as src:
                    assert src.shape == (3600, 3600) and src.tags()["AREA_OR_POINT"] == "Point"
                    x, y = src.xy(0, 0)
                    i, j = round((x-86)*3600), round((29-y)*3600)
                    assert i in (0,3600) and j in (0,3600)
                    data = src.read(1, masked=True)
                    assert not np.ma.getmaskarray(data).any() and np.isfinite(data).all()
                    self.dsm[j:j+3600, i:i+3600] = data
        # Only high, inland terrain. Read a padded window for the transition.
        for name, step in [("world", 60), ("egm08", 24)]:
            with rasterio.open(t.CACHE/(name+".tif")) as src:
                data = src.read(1, window=rasterio.windows.Window(260*step,55*step,14*step,14*step))
                setattr(self, name, data)

    def heights(self, lat, lon, base=None):
        west, south, east, north = BOUNDS
        margin = np.minimum.reduce([lat-south,north-lat,lon-west,east-lon])
        w = np.clip(margin/FADE,0,1)
        w = w*w*(3-2*w)
        if self.pilot:
            z = sample(self.dsm, (lon-75)*240-.5, (30-lat)*240-.5)
        else:
            z = sample(self.dsm, (lon-86)*3600, (29-lat)*3600)
        h = sample(self.world, (lon-80)*60-.5, (35-lat)*60-.5)
        n = sample(self.egm08, (lon-80)*24, (35-lat)*24)
        assert z[w>0].min(initial=9000)>120
        if base is None:
            assert h.min()>120 and lon.min()>80 and lon.max()<94 and lat.min()>21 and lat.max()<35
        q = np.rint((h+w*(z-h)+n)*10).astype("<i4")
        return q if base is None else np.where(w>0,q,base)


def finer_error(q):
    """Residual on a half-cell lattice against the actual alternating diagonals."""
    h = q.astype(float)*.1
    a = h[:,::2,::2]
    j,i = np.indices((t.N,t.N))
    diag = np.where((i+j)%2, a[:,1:,:-1]+a[:,:-1,1:], a[:,:-1,:-1]+a[:,1:,1:])
    return np.maximum.reduce([
        abs(h[:,::2,1::2]-.5*(a[:,:,:-1]+a[:,:,1:])).max((1,2)),
        abs(h[:,1::2,::2]-.5*(a[:,:-1,:]+a[:,1:,:])).max((1,2)),
        abs(h[:,1::2,1::2]-.5*diag).max((1,2))])


def parent_grid(index, face, level, x, y):
    at = 16+face*t.ROW.size
    for bit in reversed(range(level)):
        page = t.ROW.unpack_from(index,at)[6]
        at = page+t.ROW.size*(2*((y>>bit)&1)+((x>>bit)&1))
    _,_,_,offset,size,crc,_,_ = t.ROW.unpack_from(index,at)
    if level <= 6:
        data = index[offset:offset+size]
    else:
        with (t.OUT/f"face{face}.aps4").open("rb") as f:
            f.seek(offset)
            data = f.read(size)
    assert zlib.crc32(data)==crc
    if not size:
        return np.zeros((33,33),"<i4")
    return np.frombuffer(zlib.decompress(data),"u1").reshape(4,-1).T.copy().view("<i4").reshape(33,33)


def build(survey, out):
    pilot = [dict(bounds=BOUNDS, source_m=460, max_error_m=320)]
    splits = t.plan(pilot if survey.pilot else REGIONS)
    # Only the sparse roots and changed ancestors are needed at startup.
    # All descendants use ordinary APS4 sibling pages and byte planes.
    roots = sorted(k for k in splits if k[1] == 8)
    assert {k[0] for k in roots} == {2}
    snapshot = json.loads((t.OUT/"aps4.json").read_text())
    for name in ("earth.aps4", "face2.aps4"):
        if digest(t.OUT/name) != snapshot["outputs"][name]["sha256"]:
            raise ValueError(f"parent snapshot mismatch: {name}")
    index = (t.OUT/"earth.aps4").read_bytes()
    parents = {}
    for key in sorted(splits):
        face, level, x, y = key
        if level >= 8:
            continue
        lat,lon = t.coords(face,level,np.array([x]),np.array([y]))
        base = parent_grid(index,*key)
        grid = survey.heights(lat,lon,base)[0]
        if not np.array_equal(grid,base):
            parents[key] = grid
    records = list(parents)+roots
    prefix = struct.pack("<5d", *BOUNDS, FADE)
    length = len(prefix)+len(records)*(KEY.size+t.ROW.size)
    out.write(bytes(20+length))
    entries = {}
    def write(key, q, error):
        planes = np.ascontiguousarray(q,dtype="<i4").view("u1").reshape(-1,4).T
        block = zlib.compress(planes.tobytes(),4)
        entries[key] = [error,q.min()*.1,q.max()*.1,out.tell(),len(block),zlib.crc32(block),0,0]
        out.write(block)
    for k,q in parents.items():
        write(k,q,0.)
    keys = roots
    counts = {}
    while keys:
        level = keys[0][1]
        counts[level] = len(keys)
        for start in range(0,len(keys),32):
            group = keys[start:start+32]
            lat,lon = t.coords(2,level,*np.array(group).T[2:],cells=t.N*2)
            fine = survey.heights(lat,lon)
            for k,q,err in zip(group, fine[:,::2,::2], finer_error(fine)):
                write(k,q,err)
        keys = [c for k in keys if k in splits for c in t.children(*k)]
    for k,row in reversed(entries.items()):
        if k[1]<8 or k not in splits:
            continue
        children = [entries[c] for c in t.children(*k)]
        page = b"".join(t.ROW.pack(*c) for c in children)
        row[6:] = out.tell(),zlib.crc32(page)
        out.write(page)
        row[0] += max(c[0] for c in children)
        row[1] = min(c[1] for c in children)
        row[2] = max(c[2] for c in children)
    table = prefix+b"".join(KEY.pack(*k)+t.ROW.pack(*entries[k]) for k in records)
    out.seek(0)
    out.write(t.HEADER.pack(b"APS4",t.CONFIG["version"],b"HIM1",zlib.crc32(table)))
    out.write(struct.pack("<I",length)+table)
    return counts


if __name__ == "__main__":
    if "--pilot" in sys.argv:
        # Never install the experimental 15 arcsec layer.
        import resource
        import time
        start = time.perf_counter()
        survey = Survey(sources(pilot=True))
        with (CACHE/"pilot.aps4").open("wb") as f:
            counts = build(survey, f)
            print(counts, "bytes", f.seek(0,2), "seconds", time.perf_counter()-start,
                  "maxrss", resource.getrusage(resource.RUSAGE_SELF).ru_maxrss)
        sys.exit()
    inputs = sources()
    OUT.mkdir(parents=True,exist_ok=True)
    path = OUT/"terrain.aps4"
    tmp = path.with_suffix(".part")
    with tmp.open("wb") as f:
        counts = build(Survey(inputs),f)
    tmp.replace(path)
    info = dict(id="himalaya",body="earth",version=t.CONFIG["version"],layer="HIM1",
        date="2026-12-18",bounds_wsen=BOUNDS,fade_degrees=FADE,coverage=REGIONS,
        inputs=inputs, levels=counts, coordinates="WGS84 lon/lat, EGM2008 orthometric H + NGA undulation N",
        source="Copernicus GLO-30 edited DSM (2011-2015), 1 arcsec point samples. NOAA ETOPO 2022 60 arcsec and NGA EGM2008 public domain.",
        processing="scripts/himalaya.py. Reject voids. Bilinear, smoothstep blend to ETOPO, signed ellipsoidal decimetres. Half-cell triangle residuals summed down the tree.",
        license=URL, attribution=t.NOTICE,
        notice="The organisations in charge of the Copernicus programme by law or by delegation do not incur any liability for any use of the Copernicus WorldDEM-30. Subsequent users must comply with the same licence and attribution requirements.",
        bytes=path.stat().st_size,sha256={path.name:digest(path)})
    (OUT/"pack.json").write_text(json.dumps(info,indent=2,ensure_ascii=False)+"\n")
    print(counts,info["bytes"],info["sha256"])
