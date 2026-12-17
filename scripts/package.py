"""Build and check an offline Apple Silicon release using the locked Cargo cache."""
import hashlib
import json
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
NAME = "Apsinaut-M0.6-arm64"


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)


def sha(path):
    with path.open('rb') as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


def notices(folder):
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--offline",
         "--filter-platform", "aarch64-apple-darwin"], cwd=ROOT)
    with (folder / "ThirdParty.txt").open("w") as out:
        for item in json.loads(metadata)["packages"]:
            if not item["source"]:
                continue
            root = Path(item["manifest_path"]).parent
            print(item["name"], item["version"], item["license"], file=out)
            print(item["repository"] or "", *item["authors"], sep="\n", file=out)
            texts = [p for p in sorted(root.iterdir()) if p.is_file() and
                     p.name.lower().startswith(("license", "notice", "copyright", "copying"))]
            for path in texts:
                print(path.read_text(errors="replace"), file=out)
            if not texts and "MIT" in item["license"]:
                mit = (ROOT/"LICENSE").read_text().split("\n\n", 2)[2]
                print("MIT License", mit, sep="\n", file=out)
            print("\n" + "-" * 78, file=out)


def assemble(folder):
    app = folder / "Apsinaut.app"
    contents = app / "Contents"
    binary = contents / "MacOS/apsinaut"
    detail = contents / "Resources/assets/detail.tiles"
    for path in [binary, detail]:
        path.parent.mkdir(parents=True)
    shutil.copy2(ROOT/"target/release/apsinaut", binary)
    shutil.copyfile(ROOT/"assets/detail.tiles", detail)
    run("lipo", "-verify_arch", "arm64", binary)
    info = dict(CFBundleIdentifier="app.apsinaut.viewer", CFBundleName="Apsinaut",
                CFBundlePackageType="APPL", CFBundleExecutable="apsinaut",
                CFBundleVersion="6", CFBundleShortVersionString="0.6.0",
                NSHighResolutionCapable=True)
    (contents/"Info.plist").write_bytes(plistlib.dumps(info))
    run("codesign", "--force", "--sign", "-", app)
    run("codesign", "--verify", "--strict", app)
    shutil.copyfile(ROOT/"docs/QuickStart.txt", folder/"QuickStart.txt")
    shutil.copyfile(ROOT/"LICENSE", folder/"LICENSE")
    notices(folder)
    manifests = folder/"manifests"
    manifests.mkdir()
    for name in ["manifest", "tiles", "materials", "weather"]:
        path = ROOT / "assets" / (name+".json")
        for asset, digest in json.loads(path.read_text())["outputs"].items():
            if asset == "terrain.bin":  # retired M0.2 mesh
                continue
            if isinstance(digest, dict):
                digest = digest["sha256"]
            if sha(ROOT/"assets"/asset) != digest:
                raise ValueError(asset)
        shutil.copyfile(path, manifests/path.name)
    tiles = json.loads((manifests/"tiles.json").read_text())
    if sha(detail) != tiles["outputs"]["detail.tiles"]["sha256"]:
        raise ValueError("detail.tiles")
    (folder/"DATA.txt").write_text("\n".join([
        "Apsinaut M0.6 · WGS84",
        "NASA Earth Observatory Blue Marble Next Generation, July 2004",
        "NOAA NCEI ETOPO 2022, NOAA NGS GEOID12B, NGA EGM2008",
        "USGS 3DEP HI_Volcano_2019_D19, Copernicus GLO-30",
        tiles["attribution"], tiles["coordinates"],
        "See manifests/ for sources, processing and SHA-256. terrain.bin is retired.",
        "Fixed procedural clouds (PCG64 seed 5102019), rock scatter and material detail.\n"
    ]))
    paths = sorted(p for p in folder.rglob("*") if p.is_file())
    (folder/"SHA256SUMS").write_text("".join(
        f"{sha(p)}  {p.relative_to(folder)}\n" for p in paths))


if __name__ == "__main__":
    run("cargo", "build", "--release", "--locked", "--offline")
    DIST.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=DIST) as temp:
        folder = Path(temp)/NAME
        assemble(folder)
        archive = Path(temp)/(NAME+".zip")
        run("ditto", "-c", "-k", "--keepParent", folder, archive)
        run("unzip", "-tq", archive)
        archive.replace(DIST/archive.name)
        print(sha(DIST/archive.name), archive.name)
