"""Reconstruct shared mesh grid crossings from recorded WGS84 poses."""
from pathlib import Path
import csv
import gzip
import math
from soak_report import percentile


def origin(p, ground, policy):
    lat, lon, h = (float(p[k]) for k in ("latitude_rad", "longitude_rad", "height_m"))
    if policy == "ellipsoid":
        exponent = max(4, math.floor(math.log2(max(h, 1)))-5)
    else:
        exponent = min(12, max(4, math.floor(math.log2(max(h-ground, 1)))+2))
    cell = 2**exponent
    a = 6378137.
    b = a*(1-1/298.257223563)
    s, c = math.sin(lat), math.cos(lat)
    d = math.hypot(a*c, b*s)
    xyz = ((a*a/d+h)*c*math.cos(lon), (a*a/d+h)*c*math.sin(lon), (b*b/d+h)*s)
    return tuple(math.copysign(math.floor(abs(v)/cell+.5)*cell, v) for v in xyz)


def summarize(prefix, policy):
    groups = {True: [], False: []}
    with gzip.open(prefix+".csv.gz", "rt") as samples, gzip.open(prefix+"-track.csv.gz", "rt") as track:
        last = None
        for r, p in zip(csv.DictReader(samples), csv.DictReader(track), strict=True):
            assert abs(float(r["seconds"])-float(p["seconds"])) < 1e-6
            cur = origin(p, float(r["ground_m"]), policy)
            if 2000 <= float(r["height_m"]) <= 4000:
                groups[last != cur].append(r)
            last = cur
    for changed, group in groups.items():
        cpu = [float(r["cpu_ms"]) for r in group]
        frame = [float(r["frame_ms"]) for r in group]
        print(policy, "new" if changed else "same", len(group), sum(x > 16.7 for x in frame),
              round(percentile(cpu, 95), 3), round(percentile(frame, 95), 3), sep=",")


if __name__ == "__main__":
    folder = Path(__file__).resolve().parents[1]/"docs/m06"
    print("policy,origin,cloud_frames,over_16.7ms,cpu_p95_ms,frame_p95_ms")
    summarize(str(folder/"altitude"), "ellipsoid")
    summarize(str(folder/"soak"), "agl")
