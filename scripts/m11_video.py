"""Stream two synchronised 1600x1000 30 fps captures, no temporary raw movie."""
import csv
from contextlib import ExitStack
from pathlib import Path
import subprocess
import sys

import numpy as np

SEGMENTS = dict(A1=240, A2=240, up=300, down=150, O1=90, scan=600)


def poses(track):
    # M1.4 updates the Earth snapshot ID. All camera columns must match.
    return track.replace(b",earth,2026121801\n", b",earth,20261218\n")


def compare(old, new, encoder, out, mode="movie", segments=SEGMENTS):
    out.mkdir(parents=True)
    dirs = [out/"before", out/"after"]
    for folder in dirs:
        folder.mkdir()
    selection = ["--segments", ",".join(segments)] if mode == "movie" and segments != SEGMENTS else []
    with ExitStack() as stack:
        runs = [stack.enter_context(subprocess.Popen(
            [binary.resolve(), "--offline", "--review", mode, *selection], cwd=folder,
            stdout=subprocess.PIPE)) for folder, binary in zip(dirs, [old, new])]
        writer = stack.enter_context(subprocess.Popen(
            [encoder.resolve(), out/"comparison.mp4", str(sum(segments.values())), "--paired"],
            stdin=subprocess.PIPE))
        log = csv.writer(stack.enter_context((out/"motion.csv").open("w")))
        log.writerow(["segment", "frame", "mean_old", "mean_new", "delta_old", "delta_new"])
        pair = np.empty((1000,3200,4),np.uint8)
        for name, count in segments.items():
            prev = None
            for i in range(count):
                for dst, process in zip(np.hsplit(pair,2), runs):
                    data = process.stdout.read(dst.size)
                    if len(data) != dst.size:
                        raise RuntimeError(f"short frame {name} {i}")
                    dst[:] = np.frombuffer(data,np.uint8).reshape(dst.shape)
                writer.stdin.write(pair.data)
                # Sparse luma proxy for abrupt changes, plus full frame CRCs
                # in the two movie.csv files (before encoding).
                frame = pair[::4,::4,1].reshape(250,2,400).astype(np.int16)
                if prev is None:
                    prev = frame
                log.writerow([name,i,*frame.mean((0,2)),*np.abs(frame-prev).mean((0,2))])
                prev = frame
            tracks = [(d/"runs"/f"{name}.csv").read_bytes() for d in dirs]
            if poses(tracks[0]) != poses(tracks[1]):
                raise RuntimeError(f"poses differ in {name}")
            print(f"{name} {count} paired poses", flush=True)
        writer.stdin.close()
        if any(p.wait() for p in [*runs,writer]):
            raise RuntimeError("capture or encoder failed")


if __name__ == "__main__":
    if sys.argv[1] == "--crossings":
        compare(*map(Path, sys.argv[2:]), segments=dict(up=300, down=150))
    elif sys.argv[1]=="--ground":
        segments = dict.fromkeys("rim steppe sahara fuji forest ice coast return".split(),120)
        compare(*map(Path, sys.argv[2:]), mode="ground-movie", segments=segments)
    else:
        compare(*map(Path, sys.argv[1:]))
