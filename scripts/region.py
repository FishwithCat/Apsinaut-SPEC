# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Build the optional, premultiplied M1.1 patch from pinned local COG blocks."""
import json
import struct
import zlib

import numpy as np
import rasterio
from rasterio.windows import Window

from prepare import digest, OUT, sample
from sentinel import CACHE, COG, ETAG, LEFT, SIDE, TOP, URL, ranges
from tiles import CACHE as DEM, NOTICE


def relief(name):
    path = DEM / name
    source = next(x for x in json.loads((OUT/"tiles.json").read_text())["inputs"] if x["name"] == name)
    assert digest(path) == source["sha256"]
    with rasterio.open(path) as f:
        return f.read(1)


def mips(image, levels):
    yield image
    for _ in range(1, levels):
        h, w, c = image.shape
        cells = image.reshape(h//2, 2, w//2, 2, c)
        image = ((cells.sum((1, 3), dtype=np.uint16)+2)//4).astype(np.uint8)
        yield image


def build():
    header = (CACHE/"0-65536").read_bytes()
    blocks = [f"{s}-{e}" for s, e in ranges(header)]
    dem = relief("N19_00_W156.tif")
    dy, dx = np.gradient(dem, 30.75, 29.1)
    scale = np.sqrt(1+dx*dx+dy*dy)
    # Align slope texel centres with the composite footprint, GLO is PixelIsPoint.
    xy = (np.arange(2048)+.5)*3
    u = (LEFT+xy[None, :])*.3
    v = (TOP+xy[:, None])*.3
    slope = np.stack([sample(g/scale, u, v) for g in (-dx, dy)], -1)
    slope = np.clip(np.rint(127.5+slope*127.5), 0, 255).astype(np.uint8)
    color = np.empty((SIDE, SIDE, 4), np.uint8)
    missing = rejected = 0
    with rasterio.open(COG) as f:
        tags = f.tags()
        assert f.crs.to_epsg() == 4326 and f.width == f.height == 12000
        assert "B04 (Red)" in tags["bands"] and f.nodata == 0
        for row in range(0, SIDE, 256):
            r, g, b, nir = f.read(window=Window(LEFT, TOP+row, SIDE, 256)).astype(np.float32)
            valid = (r*g*b*nir > 0)
            missing += int((~valid).sum())
            # Suppress bright residual cloud, foam and low-NIR water without
            # treating the radiometric test as a land/water classification.
            confidence = valid*np.clip((1800-b)/850, 0, 1)*np.clip((nir-220)/220, 0, 1)
            rejected += int((confidence == 0).sum())
            # Reduce haze and the baked-in broad slope bias of the annual median.
            yy = (np.arange(row, row+256)[:, None]+TOP+.5)*.3
            xx = (np.arange(SIDE)[None, :]+LEFT+.5)*.3
            bias = np.clip(sample(dx-.4*dy, xx, yy), -.35, .35).astype(np.float32)
            rgb = np.stack([r-60, g-100, b-150], -1)
            rgb = np.clip(rgb*(1+.32*bias[:, :, None])/2350, .035, .97)
            color[row:row+256, :, :3] = 4*np.rint(63.75*rgb*confidence[:, :, None])
            color[row:row+256, :, 3] = np.rint(255*confidence)
    path = OUT / "hawaii.aps"
    # Filter in linear light, premultiplied by confidence. Each chain uses
    # native wgpu layer-major order. No runtime mip generation or resampling.
    with path.open("wb") as out:
        out.write(b"APS1")
        for image, levels in [(color, 12), (slope, 11)]:
            enc = zlib.compressobj(4)
            crc = 0
            for level in mips(image, levels):
                crc = zlib.crc32(level, crc)
                out.write(enc.compress(level))
            out.write(enc.flush())
            out.write(struct.pack("<I", crc))
    meta = dict(source=URL, etag=ETAG, ranges_sha256={k:digest(CACHE/k) for k in ["0-65536"]+blocks},
                attribution=tags["copyright"], license=tags["license"], bands=tags["bands"],
                period=[tags["time_start"],tags["time_end"]], crs="EPSG:4326, pixel areas",
                bounds_wsen=[-156+LEFT/12000, 20-(TOP+SIDE)/12000, -156+(LEFT+SIDE)/12000, 20-TOP/12000],
                rgb="6144 square, 1/12000 degree, 12 levels. Linear reflectance x4, adjusted haze, slope and contrast",
                slope="2048 square, east/north normal from N19_00_W156.tif in tiles.json, EGM2008, 11 levels",
                dem_attribution=NOTICE, nodata_any_zero=missing, zero_confidence=rejected,
                partial_confidence=int(((color[:,:,3]>0)&(color[:,:,3]<255)).sum()),
                mask="Heuristic blue and NIR confidence, no classification. Zero falls back to Blue Marble.",
                outputs={path.name:digest(path)})
    (OUT/"region.json").write_text(json.dumps(meta, indent=2, ensure_ascii=False)+"\n")


if __name__ == "__main__":
    build()
