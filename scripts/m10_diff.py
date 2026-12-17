"""Compare MVP0 and M1.0 --verify output directories (including runs/)."""
import csv
import hashlib
from pathlib import Path
import sys

import numpy as np
from PIL import Image


def load(directory, name):
    with Image.open(directory / "runs" / (name + ".png")) as image:
        assert image.size == (1600, 1000)
        return np.asarray(image.convert("RGB"))


def poses(directory):
    with (directory / "runs" / "presets.csv").open() as f:
        return {row["name"]: row for row in csv.DictReader(f)}


def main(before, after):
    old, new = poses(before), poses(after)
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["view", "changed_pixels", "rgb_mae", "peak", "before_rgb_sha256", "after_rgb_sha256"])
    for view in ("G1", "G2", "O1", "O2", "10km", "30km"):
        assert all(new[view][k] == value for k, value in old[view].items()), view
        a, b = load(before, view), load(after, view)
        diff = np.abs(a.astype(np.int16) - b)
        writer.writerow([view, np.any(diff, axis=2).sum(), f"{diff.mean():.9f}", diff.max(),
                         hashlib.sha256(a).hexdigest(), hashlib.sha256(b).hexdigest()])


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
