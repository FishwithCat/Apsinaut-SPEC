"""Summarize --review CSVs and window recordings, without pooling phases."""
import csv
from pathlib import Path
import statistics
import sys

import numpy as np
from PIL import Image

from m11_video import SEGMENTS, poses
from soak_report import percentile


def load(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def report(out, baseline, candidate, name, versions=("M1.0", "M1.1")):
    perf = name == "bench"
    with (out/f"{name}.csv").open("w") as f:
        writer = csv.writer(f)
        header = ["version", "segment", "n"]
        columns = ["cpu_ms", "gpu_ms", "frame_ms", "cloud_ms", "fused_ms", "bypass_ms"]
        if perf:
            writer.writerow(header + [f"{k}_p{q}" for k in columns for q in [50,95,99]]
                            + ["median_paired_diff_ms","peak_metal_bytes","over_50ms","budget"])
        else:
            writer.writerow(header + ["opacity","reference","mae","delta_error","delta_p95","delta_max"])
        for version, root in zip(versions, (baseline, candidate)):
            rows = load(root/f"{name}.csv")
            assert len(rows) == sum(SEGMENTS.values())
            for segment, count in SEGMENTS.items():
                group = [r for r in rows if r["segment"] == segment]
                assert [int(r["frame"]) for r in group] == list(range(count))
                assert poses((baseline/f"{segment}.csv").read_bytes()) == poses((candidate/f"{segment}.csv").read_bytes())
                def values(k):
                    return [float(r[k]) for r in group]
                fields = [version, segment, count]
                if perf:
                    quantiles = [percentile(values(k),q) for k in columns for q in [50,95,99]]
                    p95 = percentile(values("frame_ms"),95)
                    diff = [a-b for a,b in zip(values("fused_ms"),values("bypass_ms"))]
                    budget = "target" if p95 <= 16.7 else "minimum" if p95 <= 33.3 else "fail"
                    fields += [f"{v:.3f}" for v in quantiles+[statistics.median(diff)]]
                    fields += [int(max(values("metal_bytes"))), sum(v>50 for v in values("frame_ms")), budget]
                else:
                    delta = values("delta_error")[1:]
                    means = [statistics.mean(values(k)) for k in ["opacity","reference","mae"]]
                    fields += [f"{v:.8f}" for v in means+[statistics.mean(delta),percentile(delta,95),max(delta)]]
                writer.writerow(fields)


def windows(out, root, version="20261218", names=("A1","A2","route")):
    with (out/"windows.csv").open("w") as summary, (out/"window-hitches.csv").open("w") as h:
        writer, hitches = csv.writer(summary), csv.writer(h)
        writer.writerow(["name","samples","seconds","hz","p50_ms","p95_ms","p99_ms","over_50ms","closed"])
        hitches.writerow(["name","start_s","interval_ms"])
        for name in names:
            rows = load(root/f"{name}.csv")
            assert all(r["body"]=="earth" and r["version"]==version for r in rows)
            times = np.array([float(r["seconds"]) for r in rows])
            dt = np.diff(times)*1000
            assert dt.min()>0 and times[0]==0
            for i in np.flatnonzero(dt>50):
                hitches.writerow([name,f"{times[i]:.6f}",f"{dt[i]:.3f}"])
            fields = ["latitude_rad","longitude_rad","height_m","yaw_rad","pitch_rad"]
            closed = all(rows[0][k] == rows[-1][k] for k in fields)
            writer.writerow([name,len(times),f"{times[-1]:.4f}",f"{(len(times)-1)/times[-1]:.2f}",
                             *(f"{percentile(dt,q):.3f}" for q in (50,95,99)),int(sum(dt>50)),closed])


def ablate(out, before, after):
    # Evaluate the same spectral bin for both versions. Horizontal and vertical
    # frequencies follow from the M1.0 code's 52.982 * (.06711,.005837).
    def rgb(directory, name):
        return np.asarray(Image.open(directory/f"{name}.png").convert("RGB"),dtype=np.float32)
    with (out/"ablation.csv").open("w") as f:
        writer = csv.writer(f)
        writer.writerow(["version","view","variant","rgb_mae_255","peak_255","amplitude_709_691"])
        for root,version,offset in [(before,"M1.0","mid"),(after,"M1.1","jitter")]:
            for view in ["A1","A2","O1","ridge"]:
                a = rgb(root,view)
                for suffix in [offset,"linear","undithered","stratified"]:
                    delta = a-rgb(root,f"{view}-{suffix}")
                    amp = abs(np.fft.rfft2(delta.mean(2))[691,709])/(1600*1000)
                    writer.writerow([version,view,suffix,f"{abs(delta).mean():.7f}",
                                     int(abs(delta).max()),f"{amp:.8f}"])


def reconstruction(out, views, reference):
    # Compare only pixels changed by the depth weights. Averaging the
    # entire sky and terrain into this score hides errors at the silhouette.
    def read(path):
        return np.asarray(Image.open(path).convert("RGB"), dtype=np.int16)

    with (out/"reconstruction.csv").open("w") as f:
        writer = csv.writer(f)
        writer.writerow(["view", "changed_pixels", "linear_mae_255", "depth_mae_255"])
        for view in ["A1", "A2", "O1", "downward", "ridge"]:
            target = read(reference/f"{view}-reference.png")
            depth = read(views/f"{view}.png")
            linear = read(views/f"{view}-linear.png")
            changed = np.any(linear != depth, axis=2)
            count = int(changed.sum())
            errors = [np.abs(img[changed]-target[changed]).mean() if count else ""
                      for img in (linear, depth)]
            writer.writerow([view, count, *errors])


if __name__ == "__main__":
    root, out = map(Path, sys.argv[1:])
    out.mkdir(parents=True, exist_ok=True)
    if (root/"after/runs/bench.csv").exists():
        report(out, root/"before/runs", root/"after/runs", "bench", ("M1.3","M1.4"))
        recordings = root/"native"
        names = [s for s in ("A1","A2","route","traverse") if (recordings/f"{s}.csv").exists()]
        windows(out, recordings, "2026121801", names)
        sys.exit()
    for mode in ["bench","errors"]:
        folder = root/("perf" if mode=="bench" else "errors")/"runs"
        if (folder/f"{mode}.csv").exists():
            report(out,root/"before/runs",folder,mode)
    if (root/"window/route.csv").exists():
        windows(out,root/"window")
    if (root/"views/runs/ridge-stratified.png").exists():
        ablate(out,root/"before/runs",root/"views/runs")
        if (root/"reference/runs/ridge-reference.png").exists():
            reconstruction(out, root/"views/runs", root/"reference/runs")
