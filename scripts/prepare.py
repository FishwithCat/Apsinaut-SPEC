# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Rebuild the embedded M0.2 data. Run from the project root with uv."""
from concurrent.futures import ThreadPoolExecutor
from datetime import date
from hashlib import file_digest
import json
from pathlib import Path
import subprocess
import sys
import warnings

import numpy as np
import rasterio
from rasterio.warp import transform
from rasterio.windows import Window

CACHE = Path("data/m02")
OUT = Path("assets")
BASE = "https://assets.science.nasa.gov/content/dam/science/esd/eo/images/bmng/bmng-base/july/world.200407.3x"
USGS = "https://prd-tnm.s3.amazonaws.com/StagedProducts/Elevation/OPR/Projects/HI_Volcano_2019_D19/HI_Volcano_B1_2019/TIFF/USGS_OPR_HI_Volcano_2019_D19_5QKB"
TILES = {f"{x}{y}.tif": USGS + f"{x}{y}.tif"
         for x in range(2580, 2620, 5) for y in range(1460, 1500, 5)}
SOURCES = {
    "world.jpg": BASE + "5400x2700.jpg",
    "hawaii.jpg": BASE + "21600x21600.A1.jpg",
    "geoid.tif": "https://cdn.proj.org/us_noaa_g2012bh0.tif",
    "etopo.tif": "https://www.ngdc.noaa.gov/mgg/global/relief/ETOPO2022/data/15s/15s_surface_elev_gtif/ETOPO_2022_v1_15s_N30W165_surface.tif",
    **TILES,
}


def digest(path):
    with path.open("rb") as f:
        return file_digest(f, "sha256").hexdigest()


def fetch(item, cache=CACHE):
    name, url = item
    path = cache / name
    if not path.exists() and "--offline" not in sys.argv:
        tmp = path.with_suffix(".part")
        subprocess.run(["curl", "-L", "-fsS", "--retry", "3", url, "-o", tmp], check=True)
        tmp.replace(path)
    return dict(name=name, url=url, bytes=path.stat().st_size, sha256=digest(path))


def sample(data, x, y):
    """Bilinear interpolation at pixel-centre coordinates."""
    x = np.clip(x, 0, data.shape[1]-1.000001)
    y = np.clip(y, 0, data.shape[0]-1.000001)
    i, j = x.astype(int), y.astype(int)
    u, v = x-i, y-j
    return ((1-v)*((1-u)*data[j, i]+u*data[j, i+1])
            + v*((1-u)*data[j+1, i]+u*data[j+1, i+1]))


def maps(topo):
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", rasterio.errors.NotGeoreferencedWarning)
        with rasterio.open(CACHE / "world.jpg") as f:
            rgb = f.read(out_shape=(3, 1350, 2700), resampling=rasterio.enums.Resampling.average)
        # The BMNG unshaded base map uses very dark blue offshore.
        r, g, b = rgb.astype(float)
        mask = np.clip((r+g-1.4*b+12)*6, 0, 255).astype("uint8")
        with rasterio.open(OUT / "world.png", "w", driver="PNG", width=2700,
                           height=1350, count=4, dtype="uint8") as dest:
            dest.write(np.vstack([rgb, mask[None]]))

        # A1 spans [-180,-90] x [0,90], 240 pixels per degree.
        with rasterio.open(CACHE / "hawaii.jpg") as f:
            rgb = f.read(window=Window(22*240, 68*240, 1440, 1200))
        mask = np.where(topo[8*240:13*240, 7*240:13*240] > 0, 255, 0).astype("uint8")
        with rasterio.open(OUT / "hawaii.png", "w", driver="PNG", width=1440,
                           height=1200, count=4, dtype="uint8") as dest:
            dest.write(np.vstack([rgb, mask[None]]))


def terrain(topo):
    # East/north offsets in a local equirectangular projection, increasing
    # resolution towards G1. Keep one contiguous grid across both surveys.
    half = np.concatenate([np.arange(a, b, s) for a, b, s in
                           [(0, 24, .5), (24, 120, 2), (120, 1800, 6),
                            (1800, 4000, 20), (4000, 10000, 150), (10000, 130001, 500)]])
    axis = np.r_[-half[:0:-1], half]
    lat0, lon0 = 19.403315589686887, -155.29243806030556
    lat = lat0 + axis[:, None]/110700
    lon = lon0 + axis[None, :]/105000
    regional = sample(topo, (lon+165)*240-.5, (30-lat)*240-.5)
    with rasterio.open(CACHE / "geoid.tif") as f:
        x, y = (~f.transform) * (lon+360, lat)
        geoid = sample(f.read(1), x-.5, y-.5)
    # ETOPO is EGM2008. Use it for distant relief only, approximating local
    # undulation by GEOID12B and fading to the reference sea at the coast.
    height = np.maximum(regional, 0) + geoid*np.clip(regional/100, 0, 1)
    local = np.abs(axis) <= 4500
    ij = np.ix_(local, local)
    xx, yy = np.meshgrid(lon[0, local], lat[local, 0])
    # PACP00 / GRS80 horizontal axes approximated by WGS84 at this stage.
    x, y = transform("EPSG:4326", "EPSG:32605", xx.ravel(), yy.ravel())
    x, y = np.reshape(x, xx.shape), np.reshape(y, yy.shape)
    dem = np.full_like(x, np.nan)
    for name in TILES:
        with rasterio.open(CACHE / name) as f:
            assert f.res == (.25, .25) and f.nodata == -999999 and "Geoid12B" in str(f.crs)
            i, j = (~f.transform) * (x, y)
            use = (i >= 0) & (i < f.width) & (j >= 0) & (j < f.height)
            a = f.read(1)
            assert np.all((a > 0) & (a < 2000)), name
            dem[use] = sample(a, i[use]-.5, j[use]-.5)
    margin = np.minimum.reduce([x-258000, 262000-x, y-2146000, 2150000-y])
    assert np.array_equal(np.isfinite(dem), margin > 0)
    blend = np.clip(margin/250, 0, 1)
    height[ij] += blend*(np.nan_to_num(dem)+geoid[ij]-height[ij])
    assert np.isfinite(height).all() and 0 <= height.min() <= height.max() < 6553
    with (OUT / "terrain.bin").open("wb") as f:
        np.array([axis.size], "<u4").tofile(f)
        np.array([lat0, lon0], "<f8").tofile(f)
        axis.astype("<f4").tofile(f)
        np.rint(height*10).astype("<u2").tofile(f)
    c = len(dem)//2
    return dict(side=axis.size, centre=[lat0, lon0], utm=[x[c,c], y[c,c]],
                orthometric_m=dem[c,c], geoid_m=geoid[ij][c,c],
                range_m=[np.nanmin(dem), np.nanmax(dem)])


if __name__ == "__main__":
    CACHE.mkdir(parents=True, exist_ok=True)
    OUT.mkdir(exist_ok=True)
    with ThreadPoolExecutor(5) as pool:
        sources = list(pool.map(fetch, SOURCES.items()))
    expected = OUT / "manifest.json"
    if expected.exists():
        prior = json.loads(expected.read_text())
        if prior["inputs"] != sources:
            raise ValueError("Source checksums differ from assets/manifest.json")
    with rasterio.open(CACHE / "etopo.tif") as src:
        assert src.shape == (3600,3600) and src.bounds.left == -165
        topo = src.read(1)
    maps(topo)
    info = terrain(topo)
    print(info)
    files = {name: digest(OUT / name) for name in ("world.png", "hawaii.png", "terrain.bin")}
    report = dict(date=date.today().isoformat(), terrain=info, outputs=files, inputs=sources)
    (OUT / "manifest.json").write_text(json.dumps(report, indent=2)+"\n")
