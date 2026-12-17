#!/bin/bash
# Run from the project root with the Release binary built and Swift installed.
set -euo pipefail
mkdir -p runs
swiftc -O -module-cache-path "$PWD/runs/swift-cache" scripts/encode.swift -o runs/encode
record_movie() {
    target/release/apsinaut --frames "$1" | runs/encode "runs/$1.mp4" "$2"
}
record_movie sunset 360
record_movie scan 600
record_movie flight 3600
