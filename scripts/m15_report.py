"""Compare the ground transects with an M1.4 build carrying the review driver."""
import csv
from pathlib import Path
import shutil
import sys

from m11_report import load, percentile, report, windows


def ground(out, old, new, fallback):
    metrics = ["cpu_ms", "gpu_ms", "frame_ms"]
    with (out/"ground.csv").open("w") as stream:
        writer = csv.writer(stream)
        writer.writerow(["version","segment","level","n"]+
                        [f"{k}_p{q}" for k in metrics for q in (50,95,99)] +
                        ["peak_metal_bytes","over_50ms"])
        for version,folder in [("M1.4",old),("M1.5",new)]:
            rows = load(folder/"ground.csv")
            assert len(rows)==960
            assert (folder/"rim.png").read_bytes()==(folder/"return.png").read_bytes()
            for name in dict.fromkeys(r["segment"] for r in rows):
                group = [r for r in rows if r["segment"]==name]
                assert [int(r["frame"]) for r in group]==list(range(120))
                track, photo = name+".csv", name+".png"
                assert (old/track).read_bytes()==(new/track).read_bytes()
                if name not in ("rim","return"):
                    for path in (track,photo):
                        assert (new/path).read_bytes()==(fallback/path).read_bytes(), path
                if name!="return":
                    prefix = "old-" if folder==old else ""
                    shutil.copyfile(folder/photo,out/(prefix+photo))
                    if folder==new:
                        shutil.copyfile(folder/track,out/track)
                times = [[float(r[k]) for r in group] for k in metrics]
                writer.writerow([version,name,group[0]["level"],len(group)]+
                                [f"{percentile(a,q):.3f}" for a in times for q in (50,95,99)] +
                                [max(int(r["metal_bytes"]) for r in group),sum(x>50 for x in times[-1])])
    shutil.copyfile(fallback/"rim.png",out/"base-rim.png")


if __name__=="__main__":
    root,out=map(Path,sys.argv[1:])
    out.mkdir(parents=True,exist_ok=True)
    ground(out,root/"baseline-ground/runs",root/"final/runs",root/"fallback/runs")
    report(out,root/"before/runs",root/"final/runs","bench",("M1.4","M1.5"))
    windows(out,root/"native","2026121801",["steppe","route"])
