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
NAME = "Apsinaut-M2.6-arm64"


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
    assets = contents/"Resources/assets"
    pack = assets/"packs/hawaii"
    detail = pack/"detail.tiles"
    for path in [binary, detail]:
        path.parent.mkdir(parents=True)
    shutil.copy2(ROOT/"target/release/apsinaut", binary)
    shutil.copyfile(ROOT/"assets/detail.tiles", detail)
    aps4 = json.loads((ROOT/"assets/aps4.json").read_text())
    for name, info in aps4["outputs"].items():
        target = (pack if name=="detail.aps4" else assets)/name
        shutil.copyfile(ROOT/"assets"/name,target)
        if sha(target) != info["sha256"]:
            raise ValueError(name)
    ortho = json.loads((ROOT/"assets/imagery.json").read_text())
    if ortho["version"] != aps4["config"]["version"]:
        raise ValueError("imagery snapshot mismatch")
    for name,digest in ortho["outputs"].items():
        target = assets/name
        shutil.copyfile(ROOT/"assets"/name,target)
        if sha(target) != digest:
            raise ValueError(name)
    imagery = detail.with_name("hawaii.aps")
    shutil.copyfile(ROOT/"assets/hawaii.aps", imagery)
    for name in ["hawaii.png", "basalt.png", "coast.png", "slopes.png"]:
        shutil.copyfile(ROOT/"assets"/name, pack/name)
    # The pack is self-contained apart from its versioned global parents.
    # Export via the same camera definitions and contact mesh as the viewer.
    with tempfile.TemporaryDirectory(dir=folder) as work:
        subprocess.run([binary, "--assets", assets, "--offline", "--cache-mib", "0",
                        "--review", "pack"], cwd=work, check=True)
        shutil.move(Path(work)/"runs", pack/"routes")
    metadata = pack/"manifests"
    metadata.mkdir()
    for name in ["manifest", "tiles", "materials", "region", "aps4"]:
        shutil.copyfile(ROOT/"assets"/(name+".json"), metadata/(name+".json"))
    (pack/"pack.json").write_text(json.dumps(dict(
        id="hawaii", body="earth", version=aps4["config"]["version"],
        bounds_wsen=[-158,17,-152,22], coordinates=aps4["coordinates"],
        coverage=aps4["config"]["regions"][1:],
        imagery="manifests/region.json", textures="manifests/materials.json",
        sha256={str(p.relative_to(pack)):sha(p) for p in sorted(pack.rglob("*")) if p.is_file()}
    ),indent=2)+"\n")
    orbit = assets/"packs/orbit"
    shutil.copytree(ROOT/"assets/packs/orbit", orbit)
    layer = json.loads((orbit/"pack.json").read_text())
    if layer["version"] != aps4["config"]["version"] or layer["body"] != "earth":
        raise ValueError("incompatible orbital pack")
    for name in ("orbit.idx", "orbit.aps4", "night.aps4"):
        if sha(orbit/name) != layer["sha256"][name]:
            raise ValueError(name)
    shutil.copyfile(ROOT/"docs/m25/coast.csv", folder/"coast.csv")
    mountain = assets/"packs/himalaya"
    shutil.copytree(ROOT/"assets/packs/himalaya", mountain)
    meta = json.loads((mountain/"pack.json").read_text())
    if meta["version"] != aps4["config"]["version"] or meta["body"] != "earth":
        raise ValueError("incompatible mountain pack")
    for name, expected in meta["sha256"].items():
        if sha(mountain/name) != expected:
            raise ValueError(name)
    shutil.copyfile(ROOT/"docs/m20/everest.csv", folder/"everest.csv")
    for view in ("valley.csv", "peak.csv"):
        shutil.copyfile(ROOT/"docs/m24"/view, folder/view)
    run("lipo", "-verify_arch", "arm64", binary)
    info = dict(CFBundleIdentifier="app.apsinaut.viewer", CFBundleName="Apsinaut",
                CFBundlePackageType="APPL", CFBundleExecutable="apsinaut",
                CFBundleVersion="26", CFBundleShortVersionString="2.6.0",
                NSHighResolutionCapable=True)
    (contents/"Info.plist").write_bytes(plistlib.dumps(info))
    run("codesign", "--force", "--sign", "-", app)
    run("codesign", "--verify", "--strict", app)
    shutil.copyfile(ROOT/"docs/QuickStart.txt", folder/"QuickStart.txt")
    shutil.copyfile(ROOT/"LICENSE", folder/"LICENSE")
    notices(folder)
    manifests = folder/"manifests"
    manifests.mkdir()
    for name in ["manifest", "tiles", "aps4", "materials", "weather", "fronts", "trades", "cumulus", "region", "imagery", "water", "landcover", "base_surface", "grain"]:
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
    region = json.loads((manifests/"region.json").read_text())
    if sha(imagery) != region["outputs"]["hawaii.aps"]:
        raise ValueError("hawaii.aps")
    (folder/"DATA.txt").write_text("\n".join([
        "Apsinaut M2.6 · WGS84",
        "NASA Earth Observatory Blue Marble Next Generation, July 2004",
        layer["attribution"], layer["license"],
        "Optional Japan colour and light pages plus global 2016 night lights. See packs/orbit/pack.json.",
        "NOAA NCEI ETOPO 2022, NOAA NGS GEOID12B, NGA EGM2008",
        "USGS 3DEP HI_Volcano_2019_D19, Copernicus GLO-30",
        tiles["attribution"], tiles["coordinates"], aps4["processing"],
        meta["source"], meta["notice"], meta["license"],
        aps4["coordinates"], "Made with Natural Earth land and lakes v5.1.2 (public domain).",
        "Dead Sea level from Israel Central Bureau of Statistics, December 2021.",
        "ESA WorldCover 2021 v200, class 80 recoded as water near Wenchang.",
        "Land cover patches converted to material weights. Zanaga et al. (2022), https://doi.org/10.5281/zenodo.7254221",
        "© ESA WorldCover project 2021 / Contains modified Copernicus Sentinel data (2021) processed by ESA WorldCover consortium",
        "Fuji and Wenchang annual composite crops, confidence masked and paged.",
        region["attribution"], region["license"], region["source"],
        "Cropped, tone adjusted, masked by confidence and filtered into a mip chain.",
        "See manifests/ for sources, processing and SHA-256. terrain.bin is retired.",
        "Procedural weather and waves (PCG64 seed 5102019), rock scatter and material detail.\n"
    ]))
    checksums(folder)


def checksums(folder):
    paths = sorted(p for p in folder.rglob("*") if p.is_file() and p != folder/"SHA256SUMS")
    (folder/"SHA256SUMS").write_text("".join(
        f"{sha(p)}  {p.relative_to(folder)}\n" for p in paths))


def archive(folder, name, signed=False):
    target = folder.parent/(name+".zip")
    run("ditto", "-c", "-k", "--norsrc", "--keepParent", folder, target)
    run("unzip", "-tq", target)
    if signed:
        with tempfile.TemporaryDirectory(dir=folder.parent) as check:
            run("unzip", "-q", target, "-d", check)
            run("codesign", "--verify", "--strict", Path(check)/folder.name/"Apsinaut.app")
    target.replace(DIST/target.name)
    print(sha(DIST/target.name),target.name)


if __name__ == "__main__":
    run("cargo", "build", "--release", "--locked", "--offline")
    DIST.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=DIST) as temp:
        folder = Path(temp)/NAME
        assemble(folder)
        archive(folder, NAME, signed=True)
        app = folder/"Apsinaut.app"
        packs = app/"Contents/Resources/assets/packs"
        for region in ["hawaii","himalaya","orbit"]:
            staging = Path(temp)/region/"packs"
            staging.mkdir(parents=True)
            (packs/region).rename(staging/region)
            archive(staging, f"Apsinaut-{region.title()}-M2.6")
        # Keep the empty pack directory to distinguish an installed base
        # from a cache-only mirror. Sign the base after removing all packs.
        run("codesign", "--force", "--sign", "-", app)
        checksums(folder)
        base = folder.rename(Path(temp)/"Apsinaut-Base-M2.6-arm64")
        archive(base, base.name, signed=True)
