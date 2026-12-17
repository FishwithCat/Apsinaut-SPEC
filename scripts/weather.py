# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "numpy==2.5.5"]
# ///
"""Two periodic, band-limited fields for cloud cover and erosion."""
import json
import warnings
import numpy as np
import rasterio
import prepare

seed = 5102019
rng = np.random.default_rng(seed)
n = 1024
y, x = np.mgrid[:n, :n] / n
k = np.fft.fftfreq(n) * n


def field(low, slope, stretch=1.):
    weight = (low**2 + k[:, None]**2 + (k * stretch)**2)**(-slope / 2)
    values = np.fft.ifft2(np.fft.fft2(rng.normal(size=x.shape)) * weight).real
    return (values - values.mean()) / values.std()


def warped(low, slope, stretch, strength):
    table = np.pad(field(low, slope, stretch), ((0, 1), (0, 1)), mode="wrap")
    u, v = [(a + strength * field(7, 1.72)) % 1 for a in (x, y)]
    return prepare.sample(table, u*n, v*n)


cover = warped(6, 1.36, 1.55, .015)
erosion = warped(14, 1.48, 1., .006)
data = np.clip(127.5 + 48*np.stack([cover, erosion]), 0, 255).astype('uint8')
path = prepare.OUT / 'weather.png'
warnings.filterwarnings("ignore", category=rasterio.errors.NotGeoreferencedWarning)
with rasterio.open(path, "w", driver="PNG", width=n, height=n, count=2, dtype="uint8") as dst:
    dst.write(data)
report = dict(seed=seed, generator="PCG64, scripts/weather.py", size=n,
              channels=["coverage", "erosion"], source="Procedural, fixed in ECEF",
              outputs={path.name: prepare.digest(path)})
(prepare.OUT / 'weather.json').write_text(json.dumps(report, indent=2)+'\n')
