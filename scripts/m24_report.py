"""Record the unencoded dawn sweep and check matching M2.4 review tracks."""
import csv
from pathlib import Path
import sys

from m21_report import FRAMES, read, summary
from soak_report import percentile

DAWN = ("valley", "peak", "10km", "30km", "100km", "400km", "disc")
FRAMES.update(dict.fromkeys(DAWN, 120))


def capture():
    import numpy as np
    from PIL import Image
    with open("dawn.csv", "w") as stream:
        out = csv.writer(stream, lineterminator="\n")
        out.writerow(["segment", "frame", "solar_deg", "mean", "delta", "over_32"])
        for segment in DAWN:
            for i in range(FRAMES[segment]):
                raw = sys.stdin.buffer.read(1600 * 1000 * 4)
                sys.stdout.buffer.write(raw)
                if i in (0, 30, 45, 60, 90, 119):
                    Image.frombytes("RGBA", (1600, 1000), raw).save(f"{segment}-{i}.png")
                pixels = np.frombuffer(raw, np.uint8).reshape(-1, 4).astype(np.int32)
                luma = (pixels @ np.array([54, 183, 19, 0], np.int32) + 128) >> 8
                diff = np.abs(luma - previous) if i else np.zeros_like(luma)
                out.writerow([segment, i, round(i * 4 / 30 - 6, 4), round(luma.mean(), 5),
                              round(diff.mean(), 5), int((diff > 32).sum())])
                previous = luma
    if sys.stdin.buffer.read(1):
        raise ValueError("unexpected extra frame")


def save(path, rows):
    with path.open("w") as stream:
        writer = csv.DictWriter(stream, rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def report(root, out):
    out.mkdir(exist_ok=True, parents=True)
    times, changes, windows, tracks = [], [], [], {}
    for version in ("before", "final", "single", "march", "refresh"):
        folder = root / version
        results = list(summary(folder / "runs", "bench", tracks))
        expected = (["A1", "A2", "up", "down", "O1", "scan", *DAWN]
                    if version in ("before", "final") else ["A1", "O1", "valley"])
        if [item["segment"] for item in results] != expected:
            raise ValueError(f"incomplete benchmark {version}")
        times.extend(dict(version=version, **r) for r in results)
        if version not in ("before", "final"):
            continue
        rows = read(folder / "dawn.csv")
        for segment in DAWN:
            group = [r for r in rows if r["segment"] == segment]
            if [int(r["frame"]) for r in group] != list(range(120)):
                raise ValueError(f"incomplete capture {version}/{segment}")
            for row, pose in zip(group, read(folder / "runs" / f"{segment}.csv"), strict=True):
                if any(pose[k] != v for k, v in {"ev": "0", "hfov_deg": "60", "clear": "0",
                                                  "seed": "5102019", "version": "2026121801"}.items()):
                    raise ValueError(f"unexpected configuration {segment} {row['frame']}")
            peak = max(group[1:], key=lambda r: float(r["delta"]))
            changes.append(dict(version=version, segment=segment, horizon_mean=group[45]["mean"],
                                delta_p95=percentile([float(r["delta"]) for r in group[1:]], 95),
                                delta_max=peak["delta"], frame=peak["frame"],
                                max_over_32=max(int(r["over_32"]) for r in group)))
        for scene in (["sunset"] if version == "before" else ["sunset", "valley"]):
            log = "native.log" if scene == "sunset" else "valley.log"
            lines = (folder / log).read_text().splitlines()
            stages = {line.split(",")[1]: float(line.split(",")[0]) for line in lines
                      if line[:1].isdigit() and "," in line}
            samples = [float(r["seconds"]) for r in read(folder / f"{scene}-native.csv")]
            duration = 12 if scene == "sunset" else 119 / 30
            if samples[0] != 0 or samples[-1] < duration - 1 / 30:
                raise ValueError(f"incomplete native run {version}/{scene}")
            intervals = [1000 * (b - a) for a, b in zip(samples, samples[1:])]
            windows.append(dict(version=version, scene=scene, input_ms=stages["input_ready"],
                                present_ms=stages["first_present"], intervals=len(intervals),
                                **{f"p{p}_ms": round(percentile(intervals, p), 3) for p in (50, 95, 99)},
                                max_ms=round(max(intervals), 3),
                                over_50=sum(dt > 50 for dt in intervals)))
    for segment in DAWN:
        path = root / "final/runs" / f"{segment}.csv"
        for a, b in zip(read(path), read(root / "final/runs/valley.csv"), strict=True):
            if any(a[k] != b[k] for k in ("seconds", "sun_x", "sun_y", "sun_z")):
                raise ValueError(f"inconsistent sun in {segment} at {a['seconds']}")
    from PIL import Image, ImageChops, ImageStat
    images = []
    for name in ("A1", "A2", "O1", "up-184", "down-18", "ridge", "downward"):
        reference = Image.open(root / "final/runs" / f"{name}.png").convert("RGB")
        for mode in ("before", "single", "march", "refresh"):
            current = Image.open(root / mode / "runs" / f"{name}.png").convert("RGB")
            delta = ImageChops.difference(reference, current)
            peak = max(x[1] for x in delta.getextrema())
            if mode == "refresh" and peak:
                raise ValueError(f"stale transport at {name}")
            images.append(dict(segment=name, comparison=mode,
                               rgb_mae=round(sum(ImageStat.Stat(delta).mean)/3, 5), peak=peak))
    save(out / "images.csv", images)
    save(out / "bench.csv", times)
    save(out / "dawn.csv", changes)
    save(out / "windows.csv", windows)


if __name__ == "__main__":
    if len(sys.argv) == 1:
        capture()
    elif len(sys.argv) == 3:
        report(Path(sys.argv[1]), Path(sys.argv[2]))
    else:
        raise SystemExit("m24_report.py [ROOT OUT]")
