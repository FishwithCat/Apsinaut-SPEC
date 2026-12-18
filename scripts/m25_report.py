"""Validate paired trajectories and summarise the real-time orbit review."""
import csv
import json
from math import radians, sin
from pathlib import Path
import struct
import sys
from time import perf_counter_ns
import zlib

from PIL import Image, ImageChops, ImageStat

from m21_report import FRAMES, read, summary
from soak_report import percentile

FRAMES["coast"] = 360


def save(path, rows):
    with path.open("w") as file:
        writer = csv.DictWriter(file, rows[0].keys(), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def native(root, version, scene):
    folder = root/version
    lines = (folder/("native.log" if scene == "scan" else "coast.log")).read_text().splitlines()
    stages = {line.split(",")[1]:float(line.split(",")[0]) for line in lines
              if line[:1].isdigit() and "," in line}
    t = [float(row["seconds"]) for row in read(folder/f"{scene}-native.csv")]
    assert t[0] == 0 and t[-1] >= (FRAMES[scene]-1)/30
    dt = [(b-a)*1000 for a,b in zip(t,t[1:])]
    return dict(version=version, scene=scene, input_ms=stages["input_ready"],
                present_ms=stages["first_present"], intervals=len(dt),
                **{f"p{q}_ms":round(percentile(dt,q),3) for q in (50,95,99)},
                max_ms=round(max(dt),3), over_50=sum(d>50 for d in dt))


def capacity():
    pack = Path("assets/packs/orbit")
    manifest = json.loads((pack/"pack.json").read_text())
    west,south,east,north = manifest["day"]["bounds_wsen"]
    area = 6371**2*radians(east-west)*(sin(radians(north))-sin(radians(south)))
    index = (pack/"orbit.idx").read_bytes()
    blob = (pack/"orbit.aps4").read_bytes()
    assert zlib.crc32(index[16:]) == struct.unpack_from("<I", index, 12)[0]
    timings, sizes = [], []
    for offset, size, crc in struct.iter_unpack("<QII",index[48:]):
        block = blob[offset:offset+size]
        assert zlib.crc32(block)==crc
        start = perf_counter_ns()
        raw = zlib.decompress(block)
        timings.append((perf_counter_ns()-start)*1e-6)
        assert len(raw)==435456
        sizes.append(size)
    assert len(sizes)==85 and sum(sizes)+16==len(blob)
    return dict(area_km2=round(area), index_bytes=len(index), pack_bytes=len(blob),
                night_bytes=(pack/"night.aps4").stat().st_size,
                bytes_per_km2=round(len(blob)/area,3),
                **{f"inflate_p{q}_ms":round(percentile(timings,q),3) for q in (50,95,99)})


def motion(root, out):
    """Measure the coast clip before encoding. Include the initial page arrivals."""
    import subprocess
    from PIL import ImageOps

    viewer = Path("target/release/apsinaut").resolve()
    rows = []
    for name, binary, flags in (("before", (root/"baseline").resolve(), []),
                                ("base", viewer, ["--no-detail"]), ("final", viewer, [])):
        folder = root/"motion"/name
        folder.mkdir(parents=True)
        args = [binary, "--offline", *flags, "--review", "movie", "--segments", "coast"]
        with subprocess.Popen(args, cwd=folder, stdout=subprocess.PIPE) as process:
            means, differences = [], []
            for i in range(FRAMES["coast"]):
                raw = process.stdout.read(1600*1000*4)
                frame = ImageOps.grayscale(Image.frombytes("RGBA", (1600,1000), raw))
                means.append(ImageStat.Stat(frame).mean[0])
                if i:
                    differences.append(ImageStat.Stat(ImageChops.difference(frame, previous)).mean[0])
                previous = frame
            assert not process.stdout.read(1) and process.wait()==0
        assert (folder/"runs/coast.csv").read_bytes()==Path("docs/m25/coast.csv").read_bytes()
        jumps = [abs(a-b) for a,b in zip(means,means[1:])]
        for start,end in [(0,32),(32,360)]:
            values = differences[max(0,start-1):end-1]
            peak = max(jumps[max(0,start-1):end-1])
            rows.append(dict(version=name, start=start, end_inclusive=end-1,
                             mean_jump_max=round(peak,5), frame=jumps.index(peak)+1,
                             pixel_mae_p95=round(percentile(values,95),5),
                             pixel_mae_max=round(max(values),5)))
    save(out/"motion.csv",rows)


def report(root, out):
    out.mkdir(exist_ok=True, parents=True)
    tracks, errors, bench, windows, comparisons = {}, [], [], [], []
    for version in ("before","final","legacy"):
        folder = root/version/"runs"
        if version != "legacy":
            rows = list(summary(folder,"bench",tracks))
            assert [r["segment"] for r in rows]==["A1","A2","up","down","O1","scan","coast"]
            bench.extend(dict(version=version,**r) for r in rows)
            windows.append(native(root,version,"scan"))
            assert (folder/"coast.csv").read_bytes()==Path("docs/m25/coast.csv").read_bytes()
            assert len(read(folder/"movie.csv"))==960
        rows = {r["segment"]:r for r in summary(folder,"errors",tracks)}
        for segment in ("up","down","base","hover","top","turn","return"):
            errors.append(dict(version=version,**rows[segment]))
    windows.append(native(root,"final","coast"))
    for version in ("base","final","unlit"):
        folder = root/version/"runs"
        views = read(folder/"orbit.csv")
        assert len(views)==16
        for row in views:
            assert row["stable"]=="true" and row["failed"]=="0"
            assert int(row["peak_upload"])<=2<<20
            if version != "final":
                continue
            view = row["view"]
            def image(name, suffix=""):
                return Image.open(root/name/"runs"/f"{view}{suffix}.png").convert("RGB")
            def delta(a,b):
                return round(sum(ImageStat.Stat(ImageChops.difference(a,b)).mean)/3,5)
            day = image("final")
            # The full disc includes terrain across the terminator even
            # when the sub-camera point is illuminated.
            day_emission=delta(day,image("unlit"))
            if view != "nadir-36000":
                assert day_emission==0, view
            comparisons.append(dict(**row, day_lights_mae=day_emission, base_day_mae=delta(day,image("base")),
                                    lights_mae=delta(image("final","-night"),image("unlit","-night"))))
    assert any(r["lights_mae"]>0 for r in comparisons)
    cross = []
    for version in ("default", "legacy-weather", "no-orbit"):
        subset = list(summary(root/("cross-"+version)/"runs","bench",tracks))
        assert [r["segment"] for r in subset]==["up","down"]
        cross.extend(dict(version=version, **r) for r in subset)
    save(out/"cross.csv",cross)
    save(out/"orbit.csv",comparisons)
    save(out/"windows.csv",windows)
    save(out/"bench.csv",bench)
    save(out/"errors.csv",errors)
    save(out/"capacity.csv",[capacity()])


if __name__ == "__main__":
    if sys.argv[1]=="--motion":
        motion(*map(Path,sys.argv[2:]))
    else:
        report(*map(Path,sys.argv[1:]))
