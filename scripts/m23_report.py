"""Check fixed M2.2 tracks, then report M2.3 frame budgets and rotation."""
import csv
import math
from pathlib import Path
import sys

from m21_report import FRAMES, read, summary


def report(root, out):
    out.mkdir(parents=True, exist_ok=True)
    before, after = (root / name / "runs" for name in ("before", "final"))
    FRAMES.update(day=360, spin=360)
    rows = []
    for version, folder in [("M2.2", before), ("M2.3", after)]:
        for metrics in summary(folder, "bench", {}):
            rows.append(dict(version=version, **metrics))
            if folder == before:
                filename = metrics["segment"] + ".csv"
                old = read(before / filename)
                new = read(after / filename)
                for a, b in zip(old, new, strict=True):
                    if a != {field: b[field] for field in a} or b["lighting"] != "manual":
                        raise ValueError(f"changed track at {filename} {a['seconds']}")
    with (out / "bench.csv").open("w") as stream:
        writer = csv.DictWriter(stream, rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)

    images = list(before.glob("*.png"))
    if len(images) != 14 or len(read(before / "movie.csv")) != 330:
        raise ValueError("incomplete M2.2 comparison")
    for image in images:
        if image.read_bytes() != (after / image.name).read_bytes():
            raise ValueError(f"changed image {image.name}")
    if read(before / "movie.csv") != read(after / "movie.csv"):
        raise ValueError("changed A1/O1 frame CRCs")

    if (after / "day-0.png").read_bytes() != (after / "spin-0.png").read_bytes():
        raise ValueError("different initial views")
    with (out / "rotation.csv").open("w") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["seconds", "utc_seconds_from_epoch", "subsolar_lon_deg",
                         "subsolar_lat_deg", "body_lon_deg", "space_lon_deg",
                         "body_sun_alt_deg", "space_sun_alt_deg"])
        for a, b in zip(read(after / "day.csv"), read(after / "spin.csv"), strict=True):
            for field in ("sim_seconds", "seed", "sun_x", "sun_y", "sun_z",
                          "latitude_rad", "height_m", "hfov_deg", "pitch_rad", "ev"):
                if a[field] != b[field]:
                    raise ValueError(f"mismatched {field} at {a['seconds']}")
            x, y, z = (float(a["sun_" + axis]) for axis in "xyz")
            lat = float(a["latitude_rad"])
            body, space = (float(r["longitude_rad"]) for r in (a, b))
            t = float(a["seconds"])
            delta = space - body + math.radians(15 * 24.065709824279) * t / 12
            if abs(math.remainder(delta, math.tau)) > 1e-10:
                raise ValueError(f"space camera drift at {t}")
            if t.is_integer():
                def altitude(lon):
                    return math.asin(math.cos(lat) * (x*math.cos(lon) + y*math.sin(lon))
                                     + math.sin(lat)*z)
                angles = (math.atan2(y, x), math.asin(z), body, space, altitude(body), altitude(space))
                writer.writerow([t, a["sim_seconds"], *(round(math.degrees(v), 6) for v in angles)])


if __name__ == "__main__":
    report(Path(sys.argv[1]), Path(sys.argv[2]))
