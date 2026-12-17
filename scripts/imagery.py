# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Build a sparse APS4 colour layer from selected WorldCover COG ranges."""
from datetime import date
import json
from pathlib import Path
import struct
import time
import zlib

import numpy as np

import cog
from prepare import digest, OUT
from region import mips
from tiles import CONFIG, HEADER

ROOT = Path("data/m14")
SCALE = 12000
SIDE = 2048
URL = "https://esa-worldcover-s2.s3.eu-central-1.amazonaws.com/rgbnir/2021"
META = OUT/"imagery.json"
OLD = json.loads(META.read_text())["sources"] if META.exists() else {}


def source(x, y, width, height, stats, sources):
    lat, lon = 89-y//SCALE, x//SCALE % 360-180
    row = f'{"NS"[lat<0]}{abs(lat):02}'
    key = row+f'{"EW"[lon<0]}{abs(lon):03}'
    url = f"{URL}/{row}/ESA_WorldCover_10m_2021_v200_{key}_S2RGBNIR.tif"
    data,tags = cog.read(key,url,SCALE,x%SCALE,y%SCALE,width,height,stats,sources,OLD)
    meta = sources[key]
    meta.update(attribution=tags["copyright"],license=tags["license"],bands=tags["bands"],
                period=[tags["time_start"],tags["time_end"]])
    return data


def crop(area, stats, sources):
    x = round((area["longitude"]+180)*SCALE)-SIDE//2
    y = round((90-area["latitude"])*SCALE)-SIDE//2
    assert 0 <= y <= 180*SCALE-SIDE
    data = np.empty((4,SIDE,SIDE),np.uint16)
    v = 0
    while v < SIDE:
        h = min(SIDE-v,SCALE-(y+v)%SCALE)
        u = 0
        while u < SIDE:
            w = min(SIDE-u,SCALE-(x+u)%SCALE)
            data[:,v:v+h,u:u+w] = source(x+u,y+v,w,h,stats,sources)
            u += w
        v += h
    r,g,b,nir = data.astype(np.float32)
    valid = data.min(0)>0
    # Preserve bright annual snow. Water classification is separate.
    confidence = valid*np.clip((nir-120)/200,0,1)
    rgb = np.clip(np.stack([r-60,g-100,b-150],-1)/2350,.035,.97)
    image = np.empty((SIDE,SIDE,4), np.uint8)
    image[:,:,:3] = 4*np.rint(63.75*rgb*confidence[:,:,None])
    image[:,:,3] = np.rint(255*confidence)
    area.update(west=x/SCALE-180,north=90-y/SCALE,span=SIDE/SCALE,source_m=10,
                nodata=int((~valid).sum()),zero_confidence=int((confidence==0).sum()))
    return image


def pages(image):
    # Mips are computed on the entire patch before extracting shared borders.
    levels = list(mips(image,6))
    for level in range(4):
        n = 1 << level
        chain = [np.pad(a, ((b,b),(b,b),(0,0)), mode="edge")
                 for a,b in zip(levels[3-level:],(16,8,4))]
        for j in range(n):
            for i in range(n):
                raw = b"".join(a[j*s:j*s+w,i*s:i*s+w].tobytes()
                               for a,s,w in zip(chain,(256,128,64),(288,144,72)))
                yield zlib.compress(raw,4)


def build():
    areas = json.loads(Path(__file__).with_suffix(".json").read_text())
    sources = {}
    report = []
    directory = bytearray()
    head = lambda kind,crc: HEADER.pack(b"APS4",CONFIG["version"],kind,crc)
    target = OUT/"imagery.aps4"
    with target.with_suffix(".part").open("wb") as out:
        out.write(head(b"ORTH",0))
        for area in areas:
            stats = []
            start = time.monotonic()
            image = crop(area,stats,sources)
            ready = time.monotonic()
            directory.extend(struct.pack("<dddd",*(area[k] for k in ("west","north","span","source_m"))))
            for data in pages(image):
                directory.extend(struct.pack("<QII",out.tell(),len(data),zlib.crc32(data)))
                out.write(data)
            row = dict(area=area["name"],requests=len(stats),bytes=sum(stats),
                       usable_s=round(ready-start,3),pack_s=round(time.monotonic()-start,3))
            print(row,flush=True)
            report.append(row)
        crc = zlib.crc32(directory)
        out.seek(0)
        out.write(head(b"ORTH",crc))
    target.with_suffix(".part").replace(target)
    index = OUT/"imagery.idx"
    index.write_bytes(head(b"IMDX",crc)+directory)
    manifest = dict(sources=sources,areas=areas,version=CONFIG["version"],date=str(date.today()),
                    crs="EPSG:4326 pixel areas, 1/12000 degree, no heights",
                    processing="2021 Sentinel-2 RGBNIR annual composite, haze offset and linear reflectance x4, premultiplied NIR confidence, any zero missing. Four quadtree levels, 256 px + 16 px aprons, 3 mips.",
                    outputs={p.name:digest(p) for p in (index,target)})
    META.write_text(json.dumps(manifest,indent=2,sort_keys=True)+"\n")
    (ROOT/"timings.json").write_text(json.dumps(report,indent=2)+"\n")


if __name__ == "__main__":
    build()
