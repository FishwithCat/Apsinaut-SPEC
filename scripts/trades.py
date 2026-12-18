# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Separate the moving trade-wind field from the slopes forcing it."""
import json
import warnings

import numpy as np
import rasterio

from cumulus import windward
from prepare import OUT, digest, sample
from tiles import LAT, LON, NOTICE


def build():
    warnings.filterwarnings("ignore", category=rasterio.errors.NotGeoreferencedWarning)
    slopes = windward(gradients=True)
    with rasterio.open(OUT/"weather.png") as source:
        noise_map = source.read()
    fields = np.pad(noise_map/255., ((0,0),(0,1),(0,1)), mode="wrap")
    # Co-pack stationary slope forcing at its native resolution. Centre
    # the flat-sea value exactly at 128 and fade before the chart edge.
    x = (np.arange(1024)+.5-512)*.25
    edge = np.clip((125-np.maximum(abs(x),abs(x[:,None])))/24,0,1)
    gradients = np.clip(np.rint(128+np.array(slopes)[:,::-1]*edge*1590),0,255).astype(np.uint8)
    banks = OUT/"banks.png"
    with rasterio.open(banks, "w", driver="PNG", width=1024, height=1024, count=4, dtype="uint8") as dst:
        dst.write(np.vstack([noise_map, gradients]))

    def noise(u, v, band=0):
        return sample(fields[band], (u*1024-.5)%1024, (v*1024-.5)%1024)-.5

    side = 4096
    result = np.empty((2,side,side), np.uint8)
    axis = ((np.arange(side)+.5)/side-.5)*640
    x = axis[None,:]
    for row in range(0,side,64):
        y = axis[row:row+64,None]
        # In the prevailing wind frame, bend the convergence lines slowly.
        # Cloud streets break into isolated cells in less humid air.
        u, v = .93*x+.37*y, -.37*x+.93*y
        bend = noise(u/1080, v/850, 1)
        cross = v + 27*bend + 1.8*noise(u/130, v/130)
        system = noise(u/750+.21, v/465+.74)
        bank = noise((u+15*bend)/326+.23, cross/135+.72)
        street = noise(u/167+.13, cross/27+.37, 1)
        cells = noise((u+2*bend)/46+.54, v/35+.11, 1)
        # Moist convergence zones vary on a larger scale than the cloud streets.
        front = noise((u-20*bend)/945+.83, cross/370+.49)
        wet = .55*system + .48*bank + .54*front
        density = .487 + wet + (.235+.12*np.tanh(7*wet))*street + .22*cells
        tendency = noise(u/163, v/92, 1)
        channels = [density, .5+np.rint(tendency*32)/32]
        result[:,row:row+64] = np.clip(np.rint(np.stack(channels)*255),0,255)

    path = OUT/"trades.png"
    with rasterio.open(path, "w", driver="PNG", width=side, height=side,
                       count=2, dtype="uint8") as dst:
        dst.write(result)
    meta = dict(seed=5102019, generator="scripts/trades.py", date="2026-12-18",
                source="Procedural weather.png and Copernicus GLO-30 DSM (EGM2008). Inputs, dates and hashes in tiles.json",
                attribution=NOTICE, coordinates=f"WGS84 ENU km around {LAT} N, {LON} E. +Y north, 640 km square, 156.25 m/texel",
                trades="Wind-aligned cover, growth tendency",
                banks="weather.png RG plus stationary east/north gradients (256 km square, 250 m/texel, 3 km Gaussian, ±0.08 m/m, fade at 101–125 km)",
                outputs={p.name:digest(p) for p in (path, banks)})
    (OUT/"trades.json").write_text(json.dumps(meta, indent=2, ensure_ascii=False)+"\n")


if __name__ == "__main__":
    build()
