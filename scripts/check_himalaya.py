"""Install the distributed add-ons independently, damage a leaf, then restore it."""
import csv
import hashlib
import json
import math
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
from zipfile import ZipFile

DIST = Path(__file__).resolve().parents[1]/"dist"


def summit_block(data):
    # Locate the finest sample group through the sparse L8 roots, not a
    # hardcoded byte offset. Face +Y has coordinates z/y and x/y.
    lat,lon = map(math.radians,(27.988,86.925))
    u,v = math.tan(lat)/math.sin(lon),1/math.tan(lon)
    row = struct.Struct("<fffQIIQI")
    length, = struct.unpack_from("<I",data,16)
    roots = {struct.unpack_from("<BBHH",data,i):row.unpack_from(data,i+6)
             for i in range(60,20+length,6+row.size)}
    for level in range(8,15):
        x,y = [int((a+1)*(1<<(level-1))) for a in (u,v)]
        if level == 8:
            entry = roots[2,level,x,y]
        else:
            assert entry[6]
            entry = row.unpack_from(data,entry[6]+row.size*((x&1)+2*(y&1)))
    assert entry[4] and not entry[6]
    return entry[3]


def check(out):
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        tmp = Path(tmp)
        subprocess.run(["unzip","-q",DIST/"Apsinaut-Base-M2.2-arm64.zip","-d",tmp],check=True)
        app = tmp/"Apsinaut-M2.2-arm64/Apsinaut.app/Contents"
        binary = app/"MacOS/apsinaut"
        assets = tmp/"outside"
        shutil.copytree(app/"Resources/assets",assets,copy_function=shutil.copyfile)
        packs = assets/"packs"
        assert not list(packs.iterdir())
        def install(name):
            with ZipFile(DIST/f"Apsinaut-{name}-M2.2.zip") as archive:
                archive.extractall(assets)
            folder = packs/name.lower()
            manifest=json.loads((folder/"pack.json").read_text())
            for path,sha in manifest["sha256"].items():
                assert hashlib.sha256((folder/path).read_bytes()).hexdigest()==sha
        def run(name,expected,*flags,bundled=None):
            args = [bundled] if bundled else [binary,"--assets",assets]
            folder = out/name
            folder.mkdir()
            with (folder/"log.txt").open("w") as log:
                subprocess.run([*args,"--cache","empty","--cache-mib","0",
                                "--verify-stream","--stream-stats",*flags],cwd=folder,
                               stdout=log,stderr=log,check=True,timeout=60)
            assert "requests=0 bytes=0" in (folder/"log.txt").read_text()
            with (folder/"runs/stream.csv").open() as f:
                rows=list(csv.DictReader(f))
            assert len(rows)==26
            for group in (rows[:13],rows[13:]):
                sites={r["site"]:r for r in group}
                assert tuple(int(sites[k]["level"]) for k in ("Everest","Hawaii"))==expected
                assert sites["Everest"]["status"]==("Corrupt" if name=="damaged" else "Ready")
                assert float(sites["DeadSea"]["height_m"])<0
            print(name,expected,sites["Everest"]["height_m"],sites["Everest"]["status"])
        run("bundled-base",(8,8),bundled=binary)
        run("base",(8,8))
        install("Himalaya")
        run("mountains",(14,8),"--offline")
        path=packs/"himalaya/terrain.aps4"
        data=bytearray(path.read_bytes())
        data[summit_block(data)] ^= 1
        path.write_bytes(data)
        run("damaged",(13,8))
        path.write_bytes(data[:12])
        run("truncated",(8,8))
        install("Himalaya")
        install("Hawaii")
        run("both",(14,20),"--remote","http://127.0.0.1:1","--offline")
        run("disabled",(8,8),"--offline","--remote","http://127.0.0.1:1","--no-detail")
        (packs/"himalaya").rename(tmp/"uninstalled")
        run("hawaii",(8,20))
        with tempfile.TemporaryDirectory(dir=out) as full:
            subprocess.run(["unzip","-q",DIST/"Apsinaut-M2.2-arm64.zip","-d",full],check=True)
            run("bundled-full",(14,20),bundled=Path(full)/binary.relative_to(tmp))


if __name__=="__main__":
    check(Path(sys.argv[1]).resolve())
