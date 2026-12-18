"""Read uncompressed --review movie --segments all RGBA on stdin.

Measure the original M2.1 failures and scan the whole crossing for local
one-frame excursions. --forward also streams unchanged frames to the encoder.
"""
import argparse
import csv
from collections import deque
from pathlib import Path
import sys
import zlib

import numpy as np
from PIL import Image

from m21_report import FRAMES

# Centres in the original 1600 x 1000 output. No renderer depends on these.
PROBES = {"up": (1300, 708), "down": (316, 272)}


def probe(y, x0, y0):
    patch = y[y0-16:y0+16, x0-16:x0+16]
    means = np.lib.stride_tricks.sliding_window_view(patch, (8, 8)).mean(axis=(2, 3))
    return round(float(means[12, 12]), 2), round(float(means.max()), 2)


def neighbourhood(y):
    # All 8x8 blocks on a four-pixel grid. Retain centres with a complete
    # ±12 px search area. Separable extrema avoid a 7x7 temporary per block.
    q = y.astype(np.float32).reshape(250, 4, 400, 4).mean(axis=(1, 3))
    m = (q[:-1, :-1] + q[1:, :-1] + q[:-1, 1:] + q[1:, 1:]) * .25

    def extrema(op):
        rows = op.reduce([m[i:i+len(m)-6] for i in range(7)])
        return op.reduce([rows[:, i:i+rows.shape[1]-6] for i in range(7)])

    return m[3:-3, 3:-3], extrema(np.minimum), extrema(np.maximum)


def excursion(prev, current, following):
    # A bright (dark) block must exceed every nearby block in BOTH neighbours.
    # A translating edge or a monotone fade alone should not trigger a peak.
    bright = current[0] - np.maximum(prev[2], following[2])
    dark = np.minimum(prev[1], following[1]) - current[0]
    return np.maximum(0., np.maximum(bright, dark))


def frames(reader, forward):
    for name, count in FRAMES.items():
        for i in range(count):
            raw = reader.read(1600 * 1000 * 4)
            if len(raw) != 1600 * 1000 * 4:
                raise ValueError(f"short input at {name} {i}")
            if forward:
                sys.stdout.buffer.write(raw)
            if name in PROBES:
                y = np.asarray(Image.frombytes("RGBA", (1600, 1000), raw).convert("L"))
                yield y, f"{zlib.crc32(raw):08x}"
    if reader.read(1):
        raise ValueError("unexpected extra frames")


def measure(crossings, out):
    out.mkdir(exist_ok=True, parents=True)
    worst = {}
    with (out/"flicker.csv").open("w") as f, (out/"excursions.csv").open("w") as e:
        points = csv.writer(f, lineterminator="\n")
        peaks = csv.writer(e, lineterminator="\n")
        points.writerow(["segment", "frame", "movie_time_s", "x", "y", "mean_luma8",
                         "max_mean_luma8_12px", "crc32"])
        peaks.writerow(["segment", "frame", "peak_luma", "x", "y", "blocks_over_10"])
        offset = 0
        for name, count in FRAMES.items():
            if name not in PROBES:
                offset += count
                continue
            window = deque(maxlen=3)
            worst[name] = 0.
            for i in range(count):
                y, crc = next(crossings)
                xy = PROBES[name]
                points.writerow([name, i, round((offset+i)/30, 4), *xy, *probe(y, *xy), crc])
                window.append(neighbourhood(y))
                if i >= 2:
                    d = excursion(*window)
                    row, col = np.unravel_index(d.argmax(), d.shape)
                    worst[name] = max(worst[name], float(d[row, col]))
                    peaks.writerow([name, i-1, float(d[row, col]), 16+4*col, 16+4*row,
                                    np.count_nonzero(d > 10)])
            offset += count
        # Also drain and forward the non-crossing segments after descent.
        if next(crossings, None) is not None:
            raise ValueError("extra crossing frames")
    return worst


def scan(reader, out, forward=False):
    return measure(frames(reader, forward), out)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--forward", action="store_true")
    parser.add_argument("--check", action="store_true",
                        help="fail if any local one-frame peak exceeds 10 luma levels")
    args = parser.parse_args()
    peaks = scan(sys.stdin.buffer, args.output, args.forward)
    print("Peak local excursion", peaks, file=sys.stderr)
    if args.check and max(peaks.values()) > 10:
        sys.exit("possible local flicker, inspect excursions.csv")
