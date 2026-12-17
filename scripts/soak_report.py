"""Summarize an eight-lap run, retaining original rows for every slow frame."""
import csv
import math
from pathlib import Path
import sys


def percentile(values, percent):
    return sorted(values)[math.ceil(len(values)*percent/100)-1]


def main(root):
    with (root/"soak.csv").open() as f:
        rows = list(csv.DictReader(f))
    with (root/"soak-memory.csv").open() as f:
        memory = list(csv.DictReader(f))
    assert len(memory) == 961 and float(rows[-1]["seconds"]) == 960
    assert all(float(r["height_m"])-float(r["ground_m"]) >= 1.699998 for r in rows)
    with (root/"hitches.csv").open("w") as out:
        writer = csv.DictWriter(out, fieldnames=list(rows[0]) + ["largest_component"])
        writer.writeheader()
        for r in rows:
            frame, cpu = float(r["frame_ms"]), float(r["cpu_ms"])
            if frame <= 50:
                continue
            gpu = float(r["gpu_ms"] or 0)
            # These intervals may overlap. Largest component is diagnostic
            # only, not attribution to a driver, thread, or tile request.
            parts = dict(cpu=cpu, gpu=gpu, remainder=frame-cpu-gpu)
            writer.writerow(dict(r, largest_component=max(parts, key=parts.get)))
    with (root/"laps.csv").open("w") as out:
        stats = ["cpu_ms", "gpu_ms", "frame_ms"]
        writer = csv.writer(out)
        writer.writerow(["lap", "frames"] + [f"{key}_p{p}" for key in stats
                         for p in (50,95,99)] + ["slow", "max_ms", "cache_end", "footprint_end_bytes"])
        for lap in range(1,9):
            group = [r for r in rows if max(1, math.ceil(float(r["seconds"])/120)) == lap]
            assert max(float(r["height_m"]) for r in group) == 400000
            data = [[float(r[key]) for r in group if r[key]] for key in stats]
            end = memory[lap*120]
            writer.writerow([lap, len(group)] + [
                f"{percentile(values, p):.3f}" if values else "" for values in data
                for p in (50,95,99)] + [sum(v>50 for v in data[-1]), max(data[-1]),
                                        end["cache_groups"], end["footprint_bytes"]])
    for key in ("resident_bytes","footprint_bytes","metal_bytes","cache_groups","pending","pressure"):
        values = [int(r[key]) for r in memory]
        print(key, "start", values[0], "peak", max(values), "end", values[-1])


if __name__ == "__main__":
    main(Path(sys.argv[1] if len(sys.argv)>1 else "runs"))
