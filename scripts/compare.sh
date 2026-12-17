#!/bin/bash
# Export paired M1.0 captures from the same release build, in a fresh directory.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
out="${1:-runs/m10/compare}"
mkdir -p "$out"
swiftc -O -module-cache-path "$root/runs/swift-cache" scripts/encode.swift -o "$out/encode"
cd "$out"
for body in earth dry-test; do
    "$root/target/release/apsinaut" --offline --body "$body" --frames compare |
        ./encode "$body.mp4" 960
done
python3 - <<'PY'
import csv
from pathlib import Path
def read(body):
    with Path(f'runs/{body}-compare-frames.csv').open() as f:
        return [(row['seconds'], row['agl_m'], row['yaw_rad'], row['pitch_rad']) for row in csv.DictReader(f)]
a, b = read('earth'), read('dry-test')
assert a == b and len(a) == 960
height = [float(row[1]) for row in a]
assert min(height) == 1.7 and height[0] == height[-1] == 400000
print("960 matched frames, 400 km -> 1.7 m -> 400 km AGL")
PY
