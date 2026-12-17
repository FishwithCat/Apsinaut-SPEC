"""Bounded Range reader for pinned WorldCover 2021 classic TIFF blocks."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import struct
import subprocess
import sys

import rasterio
from rasterio.windows import Window
from prepare import digest

ROOT = Path("data/m14")


def read(key, url, side, left, top, width, height, stats, sources, old):
    folder = ROOT/key
    folder.mkdir(parents=True, exist_ok=True)
    meta = sources.setdefault(key,dict(url=url, ranges={}))
    pin = old.get(key, {})
    blocks = (side+1023)//1024

    def block(interval):
        start,end = interval
        size = end-start
        if not 0 < size <= 32000000:
            raise ValueError(f"Invalid COG range {interval}")
        path = folder/f"{start}-{end}"
        expected = pin.get("ranges",{}).get(path.name)
        if not path.exists() or (not start and not pin and "etag" not in meta):
            if "--offline" in sys.argv:
                raise FileNotFoundError(path)
            tmp = path.with_suffix(".part")
            args = ["curl", "-fsS", "--max-time", "90", "--max-filesize", str(size),
                    "--range", f"{start}-{end-1}", "-D", "-", url, "-o", str(tmp)]
            etag = meta.get("etag",pin.get("etag"))
            if etag:
                args += ["-H", f'If-Match: "{etag}"']
            headers = subprocess.check_output(args).decode().lower()
            extent = re.search(fr'(?m)^content-range: bytes {start}-{end-1}/(\d+)\r?$', headers)
            tag = re.search('(?m)^etag: "([^"]+)"', headers)
            if not (re.search(r'(?m)^http/\S+ 206\b', headers) and extent and tag):
                raise ValueError(f"Expected a partial TIFF response for {key} {interval}")
            total, actual = int(extent[1]), tag[1]
            if (total < end or tmp.stat().st_size != size
                    or not meta.setdefault("etag", actual) == actual == pin.get("etag", actual)
                    or not meta.setdefault("size", total) == total == pin.get("size", total)
                    or (expected and digest(tmp) != expected)):
                raise ValueError(f"Invalid TIFF response for {key} {interval}")
            tmp.replace(path)
            stats.append(size)
        elif start == 0 and "etag" not in meta:
            meta.update(etag=pin["etag"],size=pin["size"])
        sha = digest(path)
        if path.stat().st_size != size or (expected and sha != expected):
            raise ValueError(f"Corrupt source block {path}")
        return start, path, sha

    _, path, sha = block((0,65536))
    meta["ranges"][path.name] = sha
    header = path.read_bytes()
    assert header[:4] == b"II*\0"
    pos, = struct.unpack_from("<I",header,4)
    tags = {}
    for i in range(struct.unpack_from("<H",header,pos)[0]):
        tag,typ,n,offset = struct.unpack_from("<HHII",header,pos+2+i*12)
        if tag in (324,325):
            assert typ == 4 and n == blocks**2
            tags[tag] = struct.unpack_from(f"<{n}I",header,offset)
    ranges = []
    for j in range(top//1024,(top+height-1)//1024+1):
        a,b = j*blocks+left//1024, j*blocks+(left+width-1)//1024
        ranges.append((tags[324][a]-4,tags[324][b]+tags[325][b]+4))
    cog = folder/"window.tif"
    with ThreadPoolExecutor(3) as pool, cog.open("wb") as out:
        out.write(header)
        out.truncate(meta["size"])
        for start,path,sha in pool.map(block,ranges):
            out.seek(start)
            out.write(path.read_bytes())
            meta["ranges"][path.name] = sha
    # Preserve manifest order on rebuilds regardless of download order.
    known = list(pin.get("ranges", {}))
    hashes = meta["ranges"]
    meta["ranges"] = {k: hashes[k] for k in known + sorted(hashes) if k in hashes}
    with rasterio.open(cog) as f:
        assert f.crs.to_epsg()==4326 and f.width==f.height==side and f.nodata==0
        assert f.block_shapes[0]==(1024,1024)
        return f.read(window=Window(left,top,width,height)), f.tags()
