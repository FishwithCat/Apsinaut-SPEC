# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Compare independent NIR and GLO-30 nearshore samples around Hilo Bay."""
import csv
import sys
import numpy as np
import rasterio
from rasterio.windows import Window

from region import relief
from sentinel import COG, LEFT, TOP, SIDE


def check():
    dem = relief("N19_00_W156.tif")
    # PixelIsPoint grid. Use the shipped coast distance to avoid counting
    # unrelated inland shadows and vegetation as disagreement at the coast.
    with rasterio.open("assets/coast.png") as f:
        coast = f.read(1)[1800:5400,900:4500]
    y,x = np.where((coast>4)&(coast<251))
    u = np.rint(x/.3-LEFT-.5).astype(int)
    v = np.rint(y/.3-TOP-.5).astype(int)
    keep = (u>=12)&(v>=12)&(u<SIDE-12)&(v<SIDE-12)
    u,v,x,y = [a[keep] for a in (u,v,x,y)]
    land = dem[y,x]>0
    assert ((coast[y,x]>127)==land).all()
    with rasterio.open(COG) as src:
        nir = src.read(4, window=Window(LEFT, TOP, SIDE, SIDE))
    # Use a 3x3 median to suppress breaker foam. Sweep offsets across the
    # same nearshore samples without fitting the image transform to them.
    writer = csv.writer(sys.stdout)
    writer.writerow(["east_px","south_px","samples","water_as_land","land_as_water","agreement"])
    for j in range(-9,10,3):
        for i in range(-9,10,3):
            samples = [nir[v+j+dy,u+i+dx] for dy in (-1,0,1) for dx in (-1,0,1)]
            bright = np.median(samples, axis=0)>440
            writer.writerow([i,j,len(land),sum(bright&~land),sum(~bright&land),f"{(land==bright).mean():.6f}"])


if __name__ == "__main__":
    check()
