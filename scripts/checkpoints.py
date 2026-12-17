# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Independent native DEM pixel centres, not tile vertices or resampled DEMs."""
from pathlib import Path
import json
import random
import rasterio
from rasterio.warp import transform
from rasterio.windows import Window
import prepare

digests = {s["name"]: s["sha256"] for s in
           json.loads((prepare.OUT / "tiles.json").read_text())["inputs"]}


def source(name):
    path = prepare.CACHE / name
    assert prepare.digest(path) == digests[name]
    return rasterio.open(path)


def points():
    rng = random.Random(526)
    # One per original 500 m block. Exclude the 250 m blend with GLO-30.
    for name in sorted(prepare.TILES):
        with source(name) as dem:
            assert dem.res == (.25, .25)
            while True:
                i, j = rng.randrange(2000), rng.randrange(2000)
                x, y = dem.xy(i, j)
                if 258250 < x < 261750 and 2146250 < y < 2149750:
                    break
            h = float(dem.read(1, window=Window(j, i, 1, 1))[0, 0])
            assert 0 < h < 2000
            lon, lat = transform("EPSG:32605", "EPSG:4326", [x], [y])
            yield x, y, lat[0], lon[0], h


with source("geoid.tif") as geoid, Path("assets/checkpoints.csv").open("w") as out:
    out.write("utm_e,utm_n,lat,lon,dem_m,geoid_m\n")
    for x, y, lat, lon, h in points():
        u, v = (~geoid.transform) * (lon+360, lat)
        i, j = int(u-.5), int(v-.5)
        dx, dy = u-.5-i, v-.5-j
        area = geoid.read(1, window=Window(i, j, 2, 2)).astype(float)
        n = sum(area[b, a]*wx*wy for b, wy in enumerate([1-dy, dy])
                for a, wx in enumerate([1-dx, dx]))
        out.write(f"{x},{y},{lat:.12f},{lon:.12f},{h:.6f},{n:.6f}\n")
