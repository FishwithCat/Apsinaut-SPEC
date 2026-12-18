"""Build the offline height readout from the already verified terrain input."""
from hashlib import sha256
import json
from pathlib import Path

import numpy as np
from PIL import Image

src = Path("data/m03/egm08.tif")
digest = sha256(src.read_bytes()).hexdigest()
assert digest == "4191d471eefebf24091b56dbc604353cb3b8cf8cc70e448bb9ae56a272bef17a"
grid = np.asarray(Image.open(src))
assert grid.shape == (4321, 8640) and np.isfinite(grid).all()
# Global 30' lattice followed by two 2x2-degree original-spacing patches.
data = b""
for north, west, size, step in [(90, -180, 180, 12), (29, 86, 2, 1), (21, -156, 2, 1)]:
    x, y = (west + 180) * 24, (90 - north) * 24
    width = 360 if step == 12 else size
    region = grid[y:y+size*24+1:step, x:x+width*24+1:step]
    data += np.rint(region*100).astype("<i2").tobytes()
Path("assets/geoid.bin").write_bytes(data)
Path("assets/geoid.json").write_text(json.dumps({
    "source": "https://cdn.proj.org/us_nga_egm08_25.tif",
    "source_sha256": digest, "date": "2019-12-27", "prepared": "2026-12-18",
    "license": "Public domain, derived from work by NGA",
    "license_url": "https://github.com/OSGeo/PROJ-data/blob/master/us_nga/us_nga_README.txt",
    "coordinates": "WGS84 lon/lat, N = ellipsoid height minus EGM2008 height, diagnostic only",
    "coverage": "Global 30 arcmin, original 2.5 arcmin in [86,88]x[27,29] and [-156,-154]x[19,21]",
    "processing": "scripts/geoid.py, decimation, signed little-endian centimetres, no missing nodes",
    "sha256": sha256(data).hexdigest()
}, indent=2)+"\n")
