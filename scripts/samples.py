# /// script
# requires-python = ">=3.12"
# dependencies = ["rasterio==1.5.2", "tifffile==2026.12.12"]
# ///
"""Probe small windows only. Run with uv run scripts/samples.py."""
from datetime import date
from hashlib import sha256
import json
from pathlib import Path
import struct
import sys
from urllib.request import Request, urlopen
import zlib

import rasterio
from rasterio.windows import Window
import tifffile

ROOT = Path("data/probes")
ROOT.mkdir(parents=True, exist_ok=True)
ETOPO = "https://www.ngdc.noaa.gov/mgg/global/relief/ETOPO2022/data/15s/15s_surface_elev_gtif/ETOPO_2022_v1_15s_N30W165_surface.tif"
GLO30 = "https://copernicus-dem-30m.s3.amazonaws.com/Copernicus_DSM_COG_10_N19_00_W156_00_DEM/Copernicus_DSM_COG_10_N19_00_W156_00_DEM.tif"
USGS = "https://www.sciencebase.gov/catalog/item/5eb19f3882cefae35a29c363?format=json"
manifest = {}


def fetch(name, url, length, offset=0):
    if "--offline" in sys.argv:
        data = (ROOT / name).read_bytes()
    else:
        request = Request(url, headers={"Range": f"bytes={offset}-{offset+length-1}"})
        with urlopen(request, timeout=60) as response:
            if offset and not response.headers.get("Content-Range", "").startswith(f"bytes {offset}-"):
                raise ValueError("Missing range support")
            data = response.read(length)
    if not data:
        raise ValueError(f"Empty sample: {name}")
    (ROOT / name).write_bytes(data)
    manifest[name] = dict(url=url, offset=offset, bytes=len(data), sha256=sha256(data).hexdigest())
    return data


def inspect(name, path, row, col):
    with rasterio.open(path) as src:
        sample = src.read(1, window=Window(col, row, 16, 16), masked=True)
        assert sample.count() > 0 and sample.max() > sample.min()
        manifest[name]["window"] = dict(
            crs=str(src.crs), resolution=src.res, width=src.width, height=src.height,
            x=col, y=row, sample_size=16, valid=int(sample.count()),
            min=float(sample.min()), max=float(sample.max()))
        print(name, manifest[name]["window"])


def elevation(name, url):
    # Sparse local file: GeoTIFF metadata and one compressed tile over Kilauea.
    path = ROOT / (name + ".partial.tif")
    path.write_bytes(fetch(name, url, 65536))
    with rasterio.open(path) as src:
        row, col = src.index(-155.28, 19.42)
        h, w = src.block_shapes[0]
        i = row // h * ((src.width + w - 1) // w) + col // w
    with tifffile.TiffFile(path) as tif:
        page = tif.pages[0]
        offset, size = page.dataoffsets[i], page.databytecounts[i]
        assert 0 < size < 4_000_000
    with path.open("r+b") as file:
        file.seek(offset)
        file.write(fetch(name + ".tile", url, size, offset))
    inspect(name, path, min(row, (row // h + 1)*h-16), min(col, (col // w + 1)*w-16))


def crater():
    # The public shaded relief belongs to the same survey as the restricted
    # large-file download. It contains intensities, never interpret them as DEM.
    item = json.loads(fetch("usgs.json", USGS, 100_000))
    files = {f["name"]: f for f in item["files"]}
    fetch("usgs.xml", files["kil_2019dem_metadata_fgdc.xml"]["url"], 100_000)
    data = fetch("relief.zip.part", files["kil_2019dem_hs.zip"]["url"], 4194304)
    # Only decompress the TFW and a prefix of the TIFF; no paths from the ZIP
    # are used as filesystem paths.
    for suffix in (b".tfw", b".tif"):
        assert data[:4] == b"PK\x03\x04" and data[8:10] == b"\x08\x00"
        length = struct.unpack_from("<I", data, 18)[0]
        n, extra = struct.unpack_from("<HH", data, 26)
        assert data[30:30+n].endswith(suffix)
        start = 30 + n + extra
        chunk = zlib.decompressobj(-15).decompress(data[start:start+length], 16000000)
        data = data[start+length:]
        path = ROOT / ("relief.partial" + suffix.decode())
        path.write_bytes(chunk)
    # Largest complete compressed block in the prefix.
    with tifffile.TiffFile(path) as tif:
        page = tif.pages[0]
        _, i = max((size, i) for i, size in enumerate(page.databytecounts)
                   if page.dataoffsets[i] + size <= len(chunk))
        y, x = divmod(i, (page.imagewidth + page.tilewidth - 1) // page.tilewidth)
        row, col = y*page.tilelength, x*page.tilewidth
    inspect("relief.zip.part", path, row+56, col+56)


if __name__ == "__main__":
    elevation("etopo", ETOPO)
    elevation("glo30", GLO30)
    crater()
    report = dict(date=date.today().isoformat(), samples=manifest)
    (ROOT / "manifest.json").write_text(json.dumps(report, indent=2) + "\n")
