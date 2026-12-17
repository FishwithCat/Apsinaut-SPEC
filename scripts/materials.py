# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Offline M0.4 surface maps. Requires the verified GLO-30 cache from tiles.py."""
import json
import warnings
import numpy as np
import rasterio
from rasterio.errors import NotGeoreferencedWarning

import prepare
from tiles import CACHE, OUT, NOTICE


def coast():
    # 6144 square, point samples from 156.25 W, 20.5 N. The entire Big Island
    # fits with margin. Positive inside, encode up to 16 cells each side.
    grid = np.zeros((6144, 6144), bool)
    manifest = json.loads((OUT / "tiles.json").read_text())
    inputs = []
    for item in manifest["inputs"]:
        if not item["name"].startswith("N"):
            continue
        path = CACHE / item["name"]
        assert prepare.digest(path) == item["sha256"]
        inputs.append(item["name"])
        with rasterio.open(path) as src:
            x = round((src.bounds.left + 156.25) * 3600 + .5)
            y = round((20.5 - src.bounds.top) * 3600 + .5)
            i, j = max(-x, 0), max(-y, 0)
            w, h = min(3600, 6144-x), min(3600, 6144-y)
            grid[y+j:y+h, x+i:x+w] = src.read(1)[j:h, i:w] > 0
    # Work only around the boundary. Alternate axial and diagonal steps.
    edge = (grid != np.roll(grid, 1, 0)) | (grid != np.roll(grid, 1, 1))
    y, x = np.where(edge)
    dist = np.full(grid.shape, 16, np.uint8)
    for j, i in [(0, 0), (-1, 0), (0, -1)]:
        valid = grid[y, x] != grid[y+j, x+i] if i or j else slice(None)
        dist[y[valid]+j, x[valid]+i] = 0
    for k in range(1, 16):
        for j, i in [(0, 1), (0, -1), (1, 0), (-1, 0)] + (
                [(1, 1), (-1, -1), (1, -1), (-1, 1)] if k % 2 else []):
            dist[y+j, x+i] = np.minimum(k, dist[y+j, x+i])
        y, x = np.where(dist == k)
    val = np.minimum(dist.astype(np.uint16)*8 + 132, 255).astype(np.uint8)
    return np.where(grid, val, 255-val)[None], inputs


def slopes(inputs):
    # Retain 2 m cliff detail independently of which LOD is visible.
    z = np.zeros((2000, 2000), np.float32)
    for item in json.loads((OUT / "tiles.json").read_text())["inputs"]:
        if item["name"] not in prepare.TILES:
            continue
        path = prepare.CACHE / item["name"]
        assert prepare.digest(path) == item["sha256"]
        inputs.append(item["name"])
        with rasterio.open(path) as src:
            x = round((src.bounds.left-258000)/2)
            y = round((2150000-src.bounds.top)/2)
            z[y:y+250, x:x+250] = src.read(1).reshape(250, 8, 250, 8).mean((1, 3))
    assert z.min() > 0
    dy, dx = np.gradient(z, 2)
    length = np.sqrt(1 + dx*dx + dy*dy)
    concavity = np.zeros_like(z)
    for step in [1, 4, 12, 36]:
        for axis in [0, 1]:
            curve = np.roll(z, step, axis) + np.roll(z, -step, axis) - 2*z
            concavity += np.clip(curve/(step*2), -1, 1)
    return np.clip(np.stack([.5-.5*dx/length, .5+.5*dy/length, 1/length,
                             .5-.14*concavity])*255, 0, 255).astype(np.uint8)


def waves():
    rng = np.random.default_rng(2026)
    # Periodic, wind-biased slope field. Filter short wavelengths by mip.
    freq = np.fft.fftfreq(512)
    y, x = np.meshgrid(freq, freq)
    k2 = x*x+y*y+1e-8
    spectrum = np.exp(-.0003/k2)*(x+.36*y)**2/k2**3
    h = np.fft.ifft2(np.fft.fft2(rng.normal(size=x.shape))*np.sqrt(spectrum)).real
    def slope(axis):
        return np.roll(h, 1, axis)-np.roll(h, -1, axis)
    field = np.stack([slope(1), slope(0)])
    return np.clip(127.5+field*40/field.std(), 0, 255).astype(np.uint8)


def basalt():
    # Periodic, 4 m across. Warp the larger fracture network independently
    # of small angular grains. Store linear tangent slopes for mip filtering.
    rng = np.random.default_rng(190819)
    size = 1024
    y, x = np.mgrid[:size, :size] / size

    def noise(n):
        t = rng.random((n, n))
        return prepare.sample(np.pad(t, ((0, 1), (0, 1)), mode="wrap"), x*n, y*n) - .5

    def cells(n, u, v):
        px, py, color = rng.random((3, n, n))
        u, v = u*n, v*n
        a, b = np.floor(u).astype(int), np.floor(v).astype(int)
        first, second, tone = 10., 10., 0.
        for i in range(-1, 2):
            for j in range(-1, 2):
                key = (b+j) % n, (a+i) % n
                d = (a+i+px[key]-u)**2 + (b+j+py[key]-v)**2
                tone = np.where(d < first, color[key], tone)
                second = np.minimum(second, np.maximum(first, d))
                first = np.minimum(first, d)
        return np.sqrt(second)-np.sqrt(first), tone

    def warp():
        return .032*noise(9) + .013*noise(24) + .005*noise(75) + .002*noise(250)
    gap, slab = cells(8, x+warp(), y+warp())
    chips, tint = cells(98, x, y)
    crack = np.exp(-gap*29)
    grit = np.minimum(chips*4, 1)
    dust = np.clip(.52 + noise(5) + .6*noise(13) + .4*noise(41), 0, 1)
    fine = noise(975) + .8*noise(382) + .6*noise(170)
    z = (.009*slab - .014*crack + .013*noise(38) + .008*noise(108))*(1-.7*dust)
    z += (.001+.008*dust)*tint*grit + .0024*fine
    value = (.42+.14*slab+.28*noise(17)+.19*noise(72)+.26*fine
             + dust*(.42*grit*tint-.11))*(1-.69*crack)*(1-.34*dust*(1-grit))
    def normal(axis):
        return .5 + (np.roll(z, -1, axis)-np.roll(z, 1, axis)) * (size/32)
    return np.clip(np.stack([normal(1), normal(0), value, dust])*255, 0, 255).astype(np.uint8)


if __name__ == "__main__":
    warnings.filterwarnings("ignore", category=NotGeoreferencedWarning)
    shore, inputs = coast()
    cliffs = slopes(inputs)
    report = dict(slopes="USGS HI_Volcano_2019_D19, EPSG:32605 258000 E 2150000 N east/south 2 m",
                  waves="Procedural slopes, PCG64 seed 2026", attribution=NOTICE, sources="See tiles.json for input checksums and URLs",
                  inputs=inputs, coast="GLO-30 > 0 m, WGS84 from -156.25,20.5 east/south at 1 arcsec",
                  basalt="Procedural 4 m, PCG64 seed 190819", outputs={})
    for name, data in [("coast.png", shore), ("basalt.png", basalt()), ("slopes.png", cliffs), ("waves.png", waves())]:
        path = OUT / name
        count, height, width = data.shape
        with rasterio.open(path, "w", driver="PNG", width=width, height=height,
                           count=count, dtype="uint8") as out:
            out.write(data)
        report["outputs"][name] = prepare.digest(path)
    (OUT / "materials.json").write_text(json.dumps(report, indent=2, ensure_ascii=False)+"\n")
