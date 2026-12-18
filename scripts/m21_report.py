"""Check 30 Hz replay identity, then summarize per-segment M2 measurements."""
import csv
import math
from pathlib import Path
from statistics import mean
import sys

from soak_report import percentile

FRAMES = dict(A1=240, A2=240, up=300, down=150, O1=90, scan=600,
              base=120, hover=60, top=120, turn=90, **{"return": 120})
TIMES = ("cpu_ms", "gpu_ms", "frame_ms", "cloud_ms", "fused_ms", "bypass_ms")
WINDOWS = ("cold", "warm", "A2", "up", "down", "base", "hover", "top", "turn", "return")


def read(path):
    with path.open() as f:
        return list(csv.DictReader(f))


def summary(root, metric, tracks):
    rows = read(root / f"{metric}.csv")
    if not rows:
        raise ValueError(f"empty {root}/{metric}")
    for segment in dict.fromkeys(row["segment"] for row in rows):
        group = [row for row in rows if row["segment"] == segment]
        count = 600 if segment == "mountain" else FRAMES[segment]
        if [int(row["frame"]) for row in group] != list(range(count)):
            raise ValueError(f"incomplete {root}/{metric} {segment}")
        pose = (root / f"{segment}.csv").read_bytes()
        if len(pose.splitlines()) != count + 1 or tracks.setdefault(segment, pose) != pose:
            raise ValueError(f"different track: {root}/{segment}")

        result = dict(segment=segment, frames=count)
        if metric == "bench":
            for key in TIMES:
                values = [float(row[key]) for row in group]
                for q in (50, 95, 99):
                    result[f"{key}_p{q}"] = round(percentile(values, q), 3)
            result["peak_metal_bytes"] = max(int(r["metal_bytes"]) for r in group)
            times = [float(row["frame_ms"]) for row in group]
            within = percentile(times, 95) <= 16.7 and percentile(times, 99) <= 33.3
            result["budget"] = "pass" if within else "fail"
        else:
            for key in ("opacity", "reference", "mae"):
                result[key] = round(mean(float(r[key]) for r in group), 8)
            for key in ("delta_error", "edge_delta", "luma_delta", "luma_error_delta"):
                values = [float(r[key]) for r in group[1:]
                          if key != "edge_delta" or int(r["edge_pixels"]) > 0]
                result[f"{key}_p95"] = percentile(values, 95) if values else ""
            worst = max(group[1:], key=lambda r: float(r["delta_error"]))
            result.update(peak_frame=worst["frame"], peak_delta=worst["delta_error"])
            origins = [tuple(row["origin_"+c] for c in "xyz") for row in group]
            result["rebases"] = " ".join(str(i) for i in range(1, count)
                                          if origins[i] != origins[i-1])
        yield result


def matches_poses(segment, recording):
    # The fixed M2 Hawaii clips never wrap longitude or yaw, cross a pole,
    # change the sun, or switch bodies. The viewer clamps to the last pose.
    docs = Path(__file__).resolve().parents[1] / "docs"
    reference = read(docs / ("m11" if segment in ("A1", "A2") else "m20") / f"{segment}.csv")
    fields = ("latitude_rad", "longitude_rad", "height_m", "yaw_rad", "pitch_rad",
              "sun_x", "sun_y", "sun_z", "ev", "hfov_deg", "clear")
    for row in recording:
        frame = min(float(row["seconds"])*30, len(reference)-1)
        a, b = reference[int(frame)], reference[math.ceil(frame)]
        for key in fields:
            expected = float(a[key]) + (float(b[key])-float(a[key])) * (frame-int(frame))
            if not math.isclose(float(row[key]), expected, rel_tol=0, abs_tol=1e-9):
                return False
    return True


def native(out, directories):
    with (out / "windows.csv").open("w") as f, (out / "startup.csv").open("w") as s, \
            (out / "window-hitches.csv").open("w") as h:
        windows, stages, hitches = (csv.writer(stream, lineterminator="\n") for stream in (f, s, h))
        windows.writerow(["version", "name", "intervals", "seconds", "hz", "p50_ms",
                          "p95_ms", "p99_ms", "max_ms", "over_50ms", "status"])
        stages.writerow(["version", "name", "ms", "stage"])
        hitches.writerow(["version", "name", "start_s", "interval_ms", "timing"])
        for version, root in directories.items():
            for name in WINDOWS:
                path = root / f"{name}.log"
                if not path.exists():
                    continue
                trace = []
                for line in path.read_text().splitlines():
                    if line.startswith("hitch "):
                        trace.append(line)
                    elif line[:1].isdigit() and "," in line:
                        stages.writerow([version, name, *line.split(",")])
                track = read(root / f"{name}.csv")
                times = [float(row["seconds"]) for row in track]
                intervals = [(b-a)*1000 for a, b in zip(times, times[1:])]
                if not intervals or times[0] != 0 or min(intervals) <= 0 or any(
                    r["body"] != "earth" or r["version"] != "2026121801" for r in track
                ):
                    raise ValueError(f"invalid recording: {root}/{name}")
                slow = [i for i, dt in enumerate(intervals) if dt > 50]
                segment = "A1" if name in ("cold", "warm") else name
                end = (FRAMES[segment] - 1) / 30
                complete = times[-2] < end <= times[-1] and matches_poses(segment, track)
                for i, frame in enumerate(slow):
                    hitches.writerow([version, name, round(times[frame], 6),
                                      round(intervals[frame], 3), trace[i] if i < len(trace) else ""])
                windows.writerow([version, name, len(intervals), round(times[-1], 4),
                                  round(len(intervals)/times[-1], 2),
                                  *(round(percentile(intervals, q), 3) for q in (50, 95, 99, 100)),
                                  len(slow), "interrupted" if not complete else
                                  "fail" if slow else "pass"])


def rgb(path):
    import numpy as np
    from PIL import Image

    with Image.open(path) as image:
        if image.size != (1600, 1000):
            raise ValueError(f"unexpected resolution: {path}")
        return np.asarray(image.convert("RGB"), dtype=np.float32)


def stills(out, baseline, candidate):
    # Use the same high-sample frame for both RGB comparisons. This is a
    # screen-space contrast check, not a substitute for watching the clip.
    import numpy as np

    with (out / "stills.csv").open("w") as f:
        writer = csv.writer(f, lineterminator="\n")
        writer.writerow(["view", "version", "rgb_mae_vs_reference_255",
                         "mean_absolute_gradient_255", "mean_luma_255"])
        for view in ("A1", "A2", "O1", "downward", "ridge", "up-184", "down-18"):
            ref = rgb(candidate / f"{view}-reference.png")
            for version, frame in (("baseline", rgb(baseline / f"{view}.png")),
                                   ("candidate", rgb(candidate / f"{view}.png")),
                                   ("reference", ref)):
                y = frame @ np.array([.2126, .7152, .0722], dtype=np.float32)
                gradient = sum(abs(np.diff(y, axis=i)).mean() for i in (0, 1))/2
                writer.writerow([view, version, round(float(abs(frame-ref).mean()), 5),
                                 round(float(gradient), 5), round(float(y.mean()), 5)])


def quality(out, directories):
    """Compare independent lighting/field trials to their own references.

    Each run uses the up and down tracks. Do not apply a cross-field gate.
    """
    out.mkdir(exist_ok=True, parents=True)
    control = next(iter(directories.values()))
    tracks = {}
    fields = {}
    with (out / "quality.csv").open("w") as stream:
        writer = None
        for name, path in directories.items():
            times = {r["segment"]: r for r in summary(path, "bench", tracks)}
            errors = {r["segment"]: r for r in summary(path, "errors", tracks)}
            rows = read(path / "errors.csv")
            for segment, view in (("up", "up-184"), ("down", "down-18")):
                opacity = [(r["opacity"], r["reference"], r["mae"], r["delta_error"])
                           for r in rows if r["segment"] == segment]
                unchanged = fields.setdefault(segment, opacity) == opacity
                if not unchanged and name in ("shadow", "scatter"):
                    raise ValueError(f"lighting changed opacity: {name} {segment}")
                media = path.parent / "media/runs" if path == control else path
                frame = rgb(media / f"{view}.png")
                ref = rgb(media / f"{view}-reference.png")
                base = rgb(control.parent / "media/runs" / f"{view}.png")
                result = dict(version=name, **(times[segment] | errors[segment]),
                              same_opacity_metrics=unchanged, view=view,
                              rgb_mae_vs_control=round(float(abs(frame-base).mean()), 5),
                              rgb_mae_vs_reference=round(float(abs(frame-ref).mean()), 5),
                              mean_rgb_change=round(float((frame-base).mean()), 5))
                if writer is None:
                    writer = csv.DictWriter(stream, result, lineterminator="\n")
                    writer.writeheader()
                writer.writerow(result)


def report(out, directories):
    out.mkdir(exist_ok=True, parents=True)
    tracks = {}
    if any((p.parent / "cold.log").exists() for p in directories.values()):
        native(out, {v: p.parent for v, p in directories.items()})
    media = [p.parent / "media/runs" for p in directories.values()]
    if (len(media) == 2 and (media[0] / "up-184.png").exists()
            and (media[1] / "up-184-reference.png").exists()):
        stills(out, *media)
    for metric in ("errors", "errors16", "bench"):
        results = []
        for name, path in directories.items():
            if (path / f"{metric}.csv").exists():
                results.extend(dict(version=name, **r) for r in summary(path, metric, tracks))
        if not results:
            continue
        if metric in ("errors", "errors16"):
            baseline = {}
            for row in results:
                segment = row["segment"]
                if segment in ("up", "down"):
                    current = row["delta_error_p95"]
                    first = segment not in baseline
                    initial = baseline.setdefault(segment, current)
                    row["ratio_to_first"] = round(current / initial, 6) if initial else ""
                    row["within_40pct"] = "" if first else current <= 0.4 * initial
                else:
                    row.update(ratio_to_first="", within_40pct="")
        with (out / f"{metric}.csv").open("w") as f:
            writer = csv.DictWriter(f, results[0], lineterminator="\n")
            writer.writeheader()
            writer.writerows(results)


if __name__ == "__main__":
    trials = sys.argv[1:2] == ["--quality"]
    args = sys.argv[2:] if trials else sys.argv[1:]
    dirs = {Path(p).name: Path(p) / "runs" for p in args[1:]}
    if len(dirs) < (2 if trials else 1) or len(dirs) != len(args) - 1:
        sys.exit("usage: m21_report.py [--quality] OUTPUT BASELINE [CANDIDATE ...] (unique names)")
    (quality if trials else report)(Path(args[0]), dirs)
