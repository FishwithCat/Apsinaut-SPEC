# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Offline material weights. WorldCover patches feather into a BMNG proxy."""
import json
import math
from pathlib import Path
import struct
import zlib

import numpy as np
import rasterio

import cog
from prepare import digest, OUT

AREAS = [(47.4,106.5),(23.2,12.2),(35.3606,138.7274),(19.614,110.951),
         (-2.8,-60.2),(27.9881,86.925),(19.4033,-155.2924)]


def build():
    cog.ROOT = Path("data/m15")
    manifest = OUT/"landcover.json"
    old = json.loads(manifest.read_text())["sources"] if manifest.exists() else {}
    sources = {}
    # Linear weights for herbaceous, woody, bare and snow. Zero sum = unknown.
    with rasterio.open(OUT/"world.png") as f:
        r,g,b = f.read([1,2,3]).astype(np.float32)
    green = np.clip((g-r+10)/22,0,1)
    dense = np.clip((110-g)/60,0,1)*green
    snow = np.clip((np.minimum(r,b)-140)/70,0,1)
    base = np.stack([(green-dense)*(1-snow),dense*(1-snow),(1-green)*(1-snow),snow],2)
    base[b>g+5] = [0.4,0.25,0.35,0]
    base[:1] = base[-1:] = [0,0,0,1]
    raw = bytearray(struct.pack("<I",len(AREAS)))
    raw.extend(np.rint(base*255).astype("uint8").tobytes())
    lut = np.zeros((256,4),"uint8")
    lut[[30,40,90,100],0] = 255
    lut[[10,95],1] = 255
    lut[20] = [135,80,40,0]
    lut[50] = [55,0,200,0]
    lut[60,2] = lut[70,3] = 255
    for lat,lon in AREAS:
        south,west = (math.floor(x/3)*3 for x in (lat,lon))
        key = f"{'N' if south>=0 else 'S'}{abs(south):02}{'E' if west>=0 else 'W'}{abs(west):03}"
        url = f"https://esa-worldcover.s3.eu-central-1.amazonaws.com/v200/2021/map/ESA_WorldCover_10m_2021_v200_{key}_Map.tif"
        left = round((lon-west)*12000)-512
        top = round((south+3-lat)*12000)-512
        assert 0 <= min(left,top) and max(left,top)+1024 <= 36000
        data,tags = cog.read(key,url,36000,left,top,1024,1024,[],sources,old)
        assert tags["product_tile"] == key and tags["product_type"] == "LandCover Map"
        print(key,lat,lon,data[0,512,512],flush=True)
        raw.extend(struct.pack("<ff",lon,lat))
        raw.extend(lut[data[0]].tobytes())
    out = OUT/"landcover.bin"
    out.write_bytes(struct.pack("<II",len(raw),zlib.crc32(raw))+zlib.compress(raw))
    meta = dict(date="2026-12-18",source="ESA WorldCover 2021 v200",
                citation="Zanaga et al. (2022) https://doi.org/10.5281/zenodo.7254221",
                attribution=tags["copyright"],license=tags["license"],sources=sources,
                coordinates="EPSG:4326 pixel areas, no heights, 1024 square at 1/12000 degree",
                centers_lat_lon=AREAS, fallback="NASA Blue Marble July 2004 RGB heuristic, global 2700x1350. See manifest.json.",
                world_png=digest(OUT/"world.png"),
                processing="Grass, woody, bare and snow fractions. Shrubs and built areas mixed. Water and missing classes fall back to BMNG. Class uncertainty retained as approximate material only.",
                outputs={out.name:digest(out)})
    manifest.write_text(json.dumps(meta,indent=2)+"\n")


if __name__ == "__main__":
    build()
