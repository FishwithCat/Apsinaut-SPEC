# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Rasterize independent hydrography. Raw GeoJSON stays under data/."""
import json
from pathlib import Path
import struct
import zlib

import numpy as np
import rasterio
from rasterio.features import rasterize
from rasterio.transform import from_origin

import cog
from prepare import digest, fetch, OUT

CACHE = Path("data/m14")
URL = "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/v5.1.2/geojson/ne_10m_"
SHA = dict(land="1ac90796408bc6ad6911d69448485d3c4dbf2190370080368a09976e1c9f7416",
           lakes="2d036f53dedec578001c5c30c2959ee7d4eebc1306900fa4367c49929ec8f2d9")
# North basin, December 2021. Approximate MSL by the EGM2008 geoid.
DEAD = 1159126747
LEVEL = -436.32


def sources():
    CACHE.mkdir(exist_ok=True, parents=True)
    inputs, shapes = [], []
    for layer, expected in SHA.items():
        item = fetch((layer+".json", URL+layer+".geojson"), CACHE)
        assert item["sha256"] == expected
        inputs.append(item)
        for f in json.loads((CACHE/item["name"]).read_text())["features"]:
            code = 2 if layer == "land" else 4 if f["properties"]["ne_id"] == DEAD else 3
            shapes.append((f["geometry"], code))
    return inputs, shapes


def raster(shapes, west, north, width, height, scale):
    return rasterize(shapes, (height*scale, width*scale), fill=1, dtype="uint8",
                     transform=from_origin(west, north, 1/scale, 1/scale))


def coast(index, payload):
    # 2048px crop at the native resolution, spanning two 3-degree COGs.
    manifest = OUT/"water.json"
    previous = json.loads(manifest.read_text()) if manifest.exists() else {}
    old = previous.get("coast", {}).get("sources", {})
    chunks, inputs = [], {}
    for key,left,width in [("N18E108",34388,1612),("N18E111",0,436)]:
        url = f"https://esa-worldcover.s3.eu-central-1.amazonaws.com/v200/2021/map/ESA_WorldCover_10m_2021_v200_{key}_Map.tif"
        data,tags = cog.read(key,url,36000,left,15608,width,2048,[],inputs,old)
        assert tags["product_tile"] == key and tags["product_type"] == "LandCover Map"
        chunks.append(data[0])
    classes = np.hstack(chunks)
    # Four-connected water that reaches the open eastern sea. Other water
    # is inland. A missing class stays unknown rather than becoming land.
    wet = classes == 80
    mask = np.where(wet,3,np.where(classes==0,0,2)).astype("uint8")
    polygons = [g for g,_ in rasterio.features.shapes(wet.astype("uint8"),mask=wet)
                if any(x==2048 and y>1500 for x,y in g["coordinates"][0])]
    ocean = rasterize(polygons,wet.shape,dtype="uint8")
    assert ocean.sum() > 1000000
    mask[ocean>0] = 1
    start = index.size+len(payload)//4
    payload.extend((mask[:,::2] | (mask[:,1::2]<<4)).tobytes())
    for x in [290,291]:
        i = index.size+len(payload)//4
        payload.extend(struct.pack("<IIII",index[70,x],start,290*12000+10388,69*12000+15608))
        index[70,x] = i | (1<<30)
    return dict(sources=inputs,attribution=tags["copyright"],license=tags["license"],
                period="2021",bounds_pixels_from_180W_90N=[290*12000+10388,69*12000+15608,2048,2048],
                processing="1/12000 degree. Class 80 connected to southeast edge = ocean, remaining water inland. Class zero unknown.")


def build():
    inputs, shapes = sources()
    with rasterio.open("data/m03/egm08.tif") as geo:
        undulation = float(next(geo.sample([(35.5, 31.5)]))[0])
    level = round(LEVEL+undulation, 1)
    # A uniform degree is represented by its class alone. Otherwise address
    # a row-major array of nibbles by word offset; bit 31 selects finer cells.
    index = np.empty((180, 360), "<u4")
    payload = bytearray()
    fine = [(-157, 21, 3, 3), (110, 20, 2, 1), (138, 36, 1, 1), (35, 32, 1, 1)]
    overlays = {}
    for w, n, width, height in fine:
        area = raster(shapes, w, n, width, height, 2048)
        for y in range(height):
            for x in range(width):
                overlays[90-n+y, w+180+x] = area[y*2048:(y+1)*2048,x*2048:(x+1)*2048]
    for start in range(0, 180, 15):
        strip = raster(shapes, -180, 90-start, 360, 15, 128)
        for y in range(15):
            for x in range(360):
                key = start+y, x
                page = overlays.get(key, strip[y*128:(y+1)*128,x*128:(x+1)*128])
                if page.min() == page.max():
                    index[key] = page[0,0]
                else:
                    index[key] = index.size+len(payload)//4 | ((1 << 31) if key in overlays else 0)
                    packed = page[:,::2] | (page[:,1::2] << 4)
                    payload.extend(packed.tobytes())
    region = coast(index,payload)
    data = index.tobytes()+payload
    out = OUT/"water.bin"
    out.write_bytes(struct.pack("<IfI", len(data), level, zlib.crc32(data))+zlib.compress(data, 6))
    manifest = dict(coast=region,date="2026-12-18", inputs=inputs, source="Natural Earth 1:10m v5.1.2 land and lakes",
                    license="Public domain https://www.naturalearthdata.com/about/terms-of-use/",
                    crs="EPSG:4326 pixel areas, global, nearest centre polygon, 128 cells/degree",
                    fine_2048_per_degree_west_north_width_height=fine,
                    classes=["no coverage", "ocean", "land", "inland (terrain surface)", "Dead Sea north"],
                    dead_sea=dict(ne_id=DEAD, epoch="2021-12", msl_m=LEVEL, egm2008_m=undulation,
                                  sample_lon_lat=[35.5,31.5], geoid="tiles.json egm08.tif",
                                  ellipsoid_m=level, source="https://www.cbs.gov.il/he/publications/DocLib/isr_in_n/sr_in_n22e.pdf#page=28"),
                    uncompressed_bytes=len(data),outputs={out.name:digest(out)})
    (OUT/"water.json").write_text(json.dumps(manifest,indent=2)+"\n")


if __name__ == "__main__":
    build()
