"""Validate the recorded poses, clocks and weather checks for M2.6."""
from pathlib import Path
import sys

from m21_report import FRAMES, read, summary
from m25_report import save
from soak_report import percentile


FRAMES.update(weather=240, sea=240)
FRAMES.update({"wind-"+k: FRAMES[k] for k in ("up", "down", "hover", "turn")})


def window(root, name):
    trace = (root/(name+".log")).read_text().splitlines()
    stages = {line.split(",")[1]: float(line.split(",")[0]) for line in trace
              if line[:1].isdigit() and "," in line}
    rows = read(root/(name+"-native.csv"))
    times = [float(r["seconds"]) for r in rows]
    assert times[0] == 0 and times[-1] >= (FRAMES[name]-1)/30
    for r in rows:
        t = float(r["seconds"])
        rate = {"weather":60, "sea":1, "scan":0}[name]
        assert abs(float(r["sim_seconds"])-rate*min(t, FRAMES[name]/30)) < 1e-6
    dt = [(b-a)*1000 for a,b in zip(times, times[1:])]
    return dict(scene=name, input_ms=stages["input_ready"], present_ms=stages["first_present"],
                intervals=len(dt), **{f"p{q}_ms":round(percentile(dt,q),3) for q in (50,95,99)},
                max_ms=round(max(dt),3), over_50=sum(d>50 for d in dt))


def report(root, out):
    out.mkdir(parents=True, exist_ok=True)
    tracks = {}
    for metric, versions in [("bench", ["before","candidate"]), ("errors", ["candidate","history"])]:
        rows = []
        for version in versions:
            data = list(summary(root/version/"runs", metric, tracks))
            assert len(data) == {"bench":{"before":7,"candidate":11},
                                 "errors":{"candidate":8,"history":4}}[metric][version]
            rows.extend(dict(version=version, **r) for r in data)
        save(out/(metric+".csv"), rows)

    for path, start in (("up",22),("down",94),("hover",25),("turn",25)):
        fixed, moving = [read(root/"candidate/runs"/(prefix+path+".csv")) for prefix in ("", "wind-")]
        for a,b in zip(fixed, moving, strict=True):
            assert all(a[k]==b[k] for k in a if k not in ("paused","sim_seconds"))
            assert float(b["sim_seconds"])==start+float(b["seconds"]) and b["paused"]=="0"
    for folder, names in (("before",["O1","scan","coast"]), ("final",["O1","scan","coast","weather","sea"]),
                          ("frozen",["weather","sea"])):
        for name in names:
            assert tracks[name] == (root/folder/"runs"/(name+".csv")).read_bytes()
    moving, frozen = [read(root/version/"runs/movie.csv") for version in ("demo","frozen")]
    assert len(moving)==len(frozen)==480
    for name in ("weather", "sea"):
        for rows in (moving, frozen):
            crc = [r["crc32"] for r in rows if r["segment"]==name]
            assert len(crc)==240
            # Ignore initial page arrivals, stop before lateral motion.
            assert len(set(crc[60:120])) == (60 if rows is moving else 1)
    checks = []
    for version in ("final", "history-check", "base-weather", "fixed", "legacy", "clouds-off", "water-off", "both-off"):
        cases = read(root/version/"runs/weather-check.csv")
        assert len(cases) == 6
        for row in cases:
            assert row["start_crc"] == row["paused_crc"] == row["restored_crc"]
            assert float(row["edge_opacity_mae"]) < .001
            if version in ("fixed", "legacy", "both-off"):
                assert row["start_crc"] == row["advanced_crc"]
            checks.append(dict(version=version, **row))
    save(out/"checks.csv", checks)
    save(out/"windows.csv", [window(root/"final", name) for name in ("weather","sea","scan")])
    save(out/"advection.csv", read(root/"final/runs/advection.csv"))


if __name__ == "__main__":
    report(Path(sys.argv[1]), Path(sys.argv[2]))
