"""Test independent M2.6 installs and local failure recovery on Metal."""
import csv
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT/"dist"


def check(out):
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory(dir=out) as temp:
        temp = Path(temp).resolve()
        for name in ("Apsinaut-M2.6-arm64", "Apsinaut-Base-M2.6-arm64"):
            subprocess.run(["unzip", "-q", DIST/(name+".zip"), "-d", temp], check=True)
            folder = temp/name
            subprocess.run(["codesign", "--verify", "--strict", folder/"Apsinaut.app"], check=True)
            subprocess.run(["shasum", "-a", "256", "-c", "SHA256SUMS"], cwd=folder,
                           check=True, stdout=subprocess.DEVNULL)
            print(name, "verified", len((folder/"SHA256SUMS").read_text().splitlines()), flush=True)
        full = temp/"Apsinaut-M2.6-arm64/Apsinaut.app/Contents"
        base = temp/"Apsinaut-Base-M2.6-arm64/Apsinaut.app/Contents"
        external = temp/"external"
        shutil.copytree(base/"Resources/assets", external)
        subprocess.run(["unzip", "-q", DIST/"Apsinaut-Orbit-M2.6.zip", "-d", external], check=True)
        layer = external/"packs/orbit"
        original = layer/"orbit.aps4"
        # Break one finest page over Honshu, leaving its three parents intact.
        index = (layer/"orbit.idx").read_bytes()
        offset = struct.unpack_from("<Q", index, 48+(21+4*8+3)*16)[0]
        def flip(path, position):
            with path.open("r+b") as f:
                f.seek(position)
                value = f.read(1)[0]
                f.seek(position)
                f.write(bytes([value^1]))

        def render(name, app, *flags):
            folder = (out/name).resolve()
            folder.mkdir()
            with (folder/"run.log").open("w") as log:
                subprocess.run([app/"MacOS/apsinaut", "--stream-stats", "--cache", folder/"cache",
                                "--cache-mib", "0", "--review", "orbit", *flags],
                               cwd=folder, check=True, stdout=log, stderr=log)
            assert "APS4 cache_hits=0 requests=0 bytes=0" in (folder/"run.log").read_text()
            with (folder/"runs/orbit.csv").open() as file:
                views = list(csv.DictReader(file))
            assert len(views)==16
            print(name, "failed pages", sum(int(r["failed"]) for r in views), flush=True)
            return views

        flags = ["--assets", external]
        mirror = ["--remote","http://127.0.0.1:1"]
        render("full", full)
        render("base", base, "--offline", *mirror)
        flip(original, offset)
        flip(layer/"night.aps4", 42)
        damaged = render("damaged", base, *flags, *mirror, "--offline")
        assert any(int(row["failed"]) and int(row["ready"]) for row in damaged)
        flip(original, offset)
        flip(layer/"night.aps4", 42)
        restored = render("restored", base, *flags, "--offline")
        assert all(r["stable"]=="true" for r in restored)
        for path in sorted((out/"full/runs").glob("*.png")):
            # Whole-disc images also show the independent Hawaii pack,
            # which is deliberately absent in this standalone installation.
            if "36000" not in path.stem:
                assert path.read_bytes()==(out/"restored/runs"/path.name).read_bytes(), path
            if path.stem.endswith("-night"):
                assert (out/"base/runs"/path.name).read_bytes()==(out/"damaged/runs"/path.name).read_bytes(),path
        assert (out/"base/runs/nadir-400.png").read_bytes()!=(out/"full/runs/nadir-400.png").read_bytes()
        print("Offline signatures matched after restoration.")


if __name__ == "__main__":
    check(Path(sys.argv[1]))
