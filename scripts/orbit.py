# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Build the optional local Earth colour and emission layers. No runtime URLs."""
from datetime import date
import json
from pathlib import Path
import struct
import warnings
import zlib

import numpy as np
import rasterio
from rasterio.windows import Window

from imagery import pages, SIDE
from prepare import BASE, OUT, digest, fetch
from tiles import CONFIG, HEADER

CACHE = Path("data/m25")
PACK = OUT/"packs/orbit"
VERSION = CONFIG["version"]
SOURCES = [
    ("D1.jpg", BASE+"21600x21600.D1.jpg",
     "d2358197c6cbc479051141a8455ee456425c6479e94498888338813daecade68"),
    ("D1_gray.jpg", "https://assets.science.nasa.gov/content/dam/science/esd/eo/images/imagerecords/144000/144897/BlackMarble_2016_D1_gray.jpg",
     "46f7261c8f70f6efea9505b86605ff3e0dee514a00f95f96339da04c2bb58662"),
    ("night.jpg", "https://assets.science.nasa.gov/content/dam/science/esd/eo/images/imagerecords/144000/144897/BlackMarble_2016_3km_gray.jpg",
     "3fbc8aae3529dc1ebfcf3aa9361bd3dfc11d19950a6af6d8ed2df61bd8b0134d")
]


def header(layer, data):
    return HEADER.pack(b"APS4", VERSION, layer, zlib.crc32(data))


def build():
    warnings.filterwarnings("ignore", category=rasterio.errors.NotGeoreferencedWarning)
    CACHE.mkdir(parents=True, exist_ok=True)
    PACK.mkdir(parents=True, exist_ok=True)
    sources = []
    for name, url, sha in SOURCES:
        record = fetch((name, url), CACHE)
        if record["sha256"] != sha:
            raise ValueError(name)
        sources.append(record)

    west, north, span = 135., 40., SIDE/240
    with rasterio.open(CACHE/"D1.jpg") as src:
        assert src.width == src.height == 21600
        rgb = src.read(window=Window((west-90)*240, (90-north)*240, SIDE, SIDE))
    with rasterio.open(CACHE/"D1_gray.jpg") as src:
        assert src.width == src.height == 21600
        local = src.read(1, window=Window((west-90)*240, (90-north)*240, SIDE, SIDE))
    image = np.empty((SIDE, SIDE, 4), np.uint8)
    image[:, :, 3] = local-np.minimum(local, 5)
    image[:, :, :3] = rgb.transpose(1, 2, 0)
    directory = bytearray(struct.pack("<dddd", west, north, span, 111320/240))
    with (PACK/"orbit.aps4").open("wb") as out:
        out.write(bytes(16))
        for block in pages(image):
            directory.extend(struct.pack("<QII", out.tell(), len(block), zlib.crc32(block)))
            out.write(block)
        out.seek(0)
        out.write(header(b"BMNG", directory))
    (PACK/"orbit.idx").write_bytes(header(b"OMDX", directory)+directory)

    with rasterio.open(CACHE/"night.jpg") as src:
        assert (src.width, src.height) == (13500, 6750)
        light = src.read(1, out_shape=(4096, 8192), resampling=rasterio.enums.Resampling.average)
    # Suppress JPEG pedestal before filtering. Preserve mean intensity at distance.
    light = (light-np.minimum(light, 5)).astype(np.uint8)
    chain = bytearray()
    while True:
        chain.extend(light.tobytes())
        h, w = light.shape
        if h == 1:
            break
        cells = light.reshape(h//2, 2, w//2, 2)
        light = ((cells.sum((1, 3), dtype=np.uint16)+2)//4).astype(np.uint8)
    data = zlib.compress(chain, 6)
    (PACK/"night.aps4").write_bytes(header(b"NITE", data)+data)

    manifest = dict(id="orbit", body="earth", version=VERSION, built=str(date.today()),
                    sources=sources, crs="Geographic longitude/latitude degrees, pixel areas, no vertical datum",
                    attribution="NASA Earth Observatory. Reto Stöckli (Blue Marble Next Generation), NASA Earth Observatory / Joshua Stevens, Suomi NPP VIIRS (Black Marble).",
                    license="NASA Earth Observatory reuse with credit. https://science.gsfc.nasa.gov/sci/projects/297/",
                    day=dict(bounds_wsen=[west, north-span, west+span, north],
                             source="July 2004 BMNG unshaded D1, 240 px/degree (~464 m N-S)",
                             processing="2048 square sRGB crop, alpha stores co-registered 2016 Black Marble D1 intensity minus 5 codes, four levels, 256 px + 16 px aprons, three mips. No missing pixels. Invalid pages fall back to parent then world."),
                    night=dict(bounds_wsen=[-180, -90, 180, 90],
                               source="Black Marble 2016 grayscale, 3 km composite",
                               processing="Area average to 8192 x 4096 (~4.9 km N-S), subtract 5 codes, clamp, R8 box mips. Within the day bounds use D1 (240 px/degree) with this map as parent. Zero or missing night layer means no emission. Display intensities, not calibrated radiance."),
                    sha256={n:digest(PACK/n) for n in ["orbit.idx","orbit.aps4","night.aps4"]})
    (PACK/"pack.json").write_text(json.dumps(manifest, indent=2)+"\n")


if __name__ == "__main__":
    build()
