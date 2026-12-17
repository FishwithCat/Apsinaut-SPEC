"""Fetch only the COG blocks covering the east side of Hawaiʻi. Python 3.11+."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import hashlib
import json
import struct
import subprocess

CACHE = Path(__file__).resolve().parents[1] / "data/m11"
URL = ("https://esa-worldcover-s2.s3.eu-central-1.amazonaws.com/rgbnir/2021/N19/"
       "ESA_WorldCover_10m_2021_v200_N19W156_S2RGBNIR.tif")
ETAG = 'd6cdca44dfc738f9b2a5a4ccfcf4c4e9-65'
SIZE = 544436655
COG = CACHE / "N19W156.tif"
LEFT, TOP, SIDE = 5856, 1536, 6144


def verify(path, key):
    manifest = CACHE.parents[1] / "assets/region.json"
    if manifest.exists():
        expected = json.loads(manifest.read_text())["ranges_sha256"][key]
        with path.open("rb") as src:
            if hashlib.file_digest(src, "sha256").hexdigest() != expected:
                raise ValueError(f"COG block checksum mismatch: {path}")


def fetch(interval):
    start, end = interval
    n = end-start
    assert 0 <= start < end <= SIZE and n < 50_000_000
    path = CACHE / f"{start}-{end}"
    if not path.exists() or path.stat().st_size != n:
        response = subprocess.check_output([
            "curl", "-fsS", "--retry", "3", "--max-time", "180",
            "-H", f'If-Match: "{ETAG}"', "--max-filesize", str(n),
            "--range", f"{start}-{end-1}", "-D", "-", URL, "-o", str(path)+".part"
        ]).decode().lower()
        assert f"content-range: bytes {start}-{end-1}/{SIZE}" in response and ETAG in response
        verify(Path(str(path)+".part"), path.name)
        Path(str(path)+".part").replace(path)
    else:
        verify(path, path.name)
    assert path.stat().st_size == n
    return start, path


def ranges(header):
    # The pinned classic TIFF is little-endian, 12x12 interleaved 1024px blocks.
    assert header[:4] == b"II*\0"
    pos, = struct.unpack_from("<I", header, 4)
    count, = struct.unpack_from("<H", header, pos)
    tags = {}
    for i in range(count):
        tag, typ, n, offset = struct.unpack_from("<HHII", header, pos+2+i*12)
        if tag in (324, 325):
            assert typ == 4 and n == 144
            tags[tag] = struct.unpack_from("<144I", header, offset)
    for y in range(TOP//1024, (TOP+SIDE-1)//1024+1):
        i = y*12 + LEFT//1024
        j = y*12 + (LEFT+SIDE-1)//1024
        yield tags[324][i]-4, tags[324][j]+tags[325][j]+4


if __name__ == "__main__":
    CACHE.mkdir(exist_ok=True, parents=True)
    header = fetch((0, 65536))[1].read_bytes()
    tmp = COG.with_suffix(".partial")
    with ThreadPoolExecutor(4) as pool, tmp.open("wb") as out:
        out.write(header)
        out.truncate(SIZE)
        for start, block in pool.map(fetch, ranges(header)):
            print(start, block.stat().st_size, flush=True)
            out.seek(start)
            out.write(block.read_bytes())
    tmp.replace(COG)
