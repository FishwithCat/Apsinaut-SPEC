"""Exercise the real Rust client against a loopback-only, faulting Range server."""
import argparse
import csv
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import json
import re
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "assets"
MANIFEST = json.loads((ASSETS / "aps4.json").read_text())
VERSION = MANIFEST["config"]["version"]


class Snapshot(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def handle(self):
        try:
            super().handle()
        except (BrokenPipeError,ConnectionResetError):
            pass  # client rejected the response before reading its body

    def log_message(self, *args):
        pass

    def do_GET(self):
        name = self.path.split("/")[-1]
        if self.path != f"/{VERSION}/{name}" or name not in MANIFEST["outputs"]:
            return self.send_error(404)
        m = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
        if not m:
            return self.send_error(400)
        lo, hi = map(int, m.groups())
        assert 0 <= lo <= hi and hi-lo < 32768
        src = ASSETS / name
        with src.open("rb") as f:
            f.seek(lo)
            data = f.read(hi-lo+1)
        state = self.server
        with state.lock:
            n = state.started
            state.started += 1
            fault = state.faults.pop(0) if lo and state.faults else ""
            if not lo and state.wrong_version:
                fault = "version"
            if fault:
                state.injected.append((fault, name, lo))
        if fault == "slow":
            time.sleep(.15)
        if fault == "503":
            self.send_error(503)
            return
        if fault == "truncate":
            data = data[:-1]
        if fault == "crc":
            data = bytes([data[0]^1]) + data[1:]
        if fault == "version":
            data = data[:4] + bytes(4) + data[8:]
        self.send_response(200 if fault == "full" else 206)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Content-Range", f"bytes {lo}-{hi}/{src.stat().st_size}")
        self.end_headers()
        self.wfile.write(data)
        with state.lock:
            state.done.append(n)


def signature(rows):
    return [(r["site"], r["level"], r["height_m"], r["status"], r["failed"]) for r in rows]


def verify(binary, out, server):
    origin = f"http://127.0.0.1:{server.server_port}"
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        tmp = Path(tmp)
        (tmp/"earth.aps4").symlink_to(ASSETS/"earth.aps4")
        cache = tmp/"cache"
        def run(name, *flags, local=False, store=cache):
            folder = out/name
            folder.mkdir()
            before = server.started
            args = [binary, "--verify-stream", "--stream-stats", "--assets", ASSETS if local else tmp,
                    "--remote", origin, "--cache", store, *flags]
            with (folder/"log.txt").open("w") as log:
                subprocess.run(args, cwd=folder, stdout=log, stderr=log, check=True, timeout=120)
            with (folder/"runs/stream.csv").open() as f:
                rows = list(csv.DictReader(f))
            assert len(rows) == 26 and len(set(r["face"] for r in rows)) == 6
            stats = (folder/"log.txt").read_text().splitlines()
            print(name, *[s for s in stats if s.startswith(("first root", "APS4 ", "terrain scheduled"))], flush=True)
            if local or "--offline" in flags:
                assert server.started == before
            return rows

        base = run("base", "--offline", "--no-detail", local=True)
        assert min(int(r["level"]) for r in base) == 8
        fallback = run("fallback","--offline")
        assert min(int(r["level"]) for r in fallback) == 6 and fallback[0]["level"] == "6"
        server.wrong_version = True
        assert run("version",store=tmp/"version")[0]["status"] == "Corrupt"
        server.wrong_version = False
        server.injected.clear()
        full = signature(run("local",local=True))
        assert all(level == ("20" if site=="Hawaii" else "8") and failed=="0"
                   for site,level,_,_,failed in full)
        assert signature(run("cold")) == full and server.started > 0
        n = server.started
        assert signature(run("warm")) == full and n == server.started
        assert signature(run("offline","--offline")) == full
        bad = max(cache.rglob("*.block"),key=lambda p:p.stat().st_size)
        bad.write_bytes(bytes(bad.stat().st_size))
        assert signature(run("repair")) == full and server.started == n+2
        server.done.clear()
        server.faults = ["slow","crc","truncate","503","full"]
        faulty = run("fault",store=tmp/"faults")
        assert not server.faults and any(a>b for a,b in zip(server.done,server.done[1:]))
        assert any(int(r["failed"])>0 for r in faulty[:13])
        assert signature(faulty[13:])==full[13:]
        print("injected",server.injected,flush=True)
        assert signature(run("full-disk","--cache-mib","0",store=tmp/"full")) == full
        # A regular file as a parent is unwritable even for privileged tests.
        assert signature(run("unwritable",store=tmp/"earth.aps4"/"cache")) == full


def metal(binary, out, server):
    """Use the shipping renderer with only the terrain directory installed."""
    origin = f"http://127.0.0.1:{server.server_port}"
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        tmp = Path(tmp)
        for name in ["earth.aps4", "world.aps4", "hawaii.aps"]:
            (tmp/name).symlink_to(ASSETS/name)
        for mode in ["cold", "warm"]:
            folder = out/mode
            folder.mkdir()
            args = [binary, "--verify", "--stream-stats", "--assets", tmp,
                    "--remote", origin, "--cache", tmp/"cache"]
            before = server.started
            with (folder/"log.txt").open("w") as log:
                subprocess.run(args, cwd=folder, stdout=log, stderr=log, check=True, timeout=300)
            with (folder/"runs/coverage.csv").open() as f:
                rows = list(csv.DictReader(f))
            assert len(rows) == 47 and all(int(r["uncovered"]) == 0 for r in rows)
            print(mode, len(rows), "covered frames,", server.started-before, "requests", flush=True)
        for name in ["elevation.csv", "walk.csv", "disc.csv", "G1.png", "O1.png"]:
            assert (out/"cold/runs"/name).read_bytes() == (out/"warm/runs"/name).read_bytes(), name


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out",type=Path)
    parser.add_argument("--metal", action="store_true", help="render cold and warm verification routes")
    parser.add_argument("--binary",type=Path,default=ROOT/"target/release/apsinaut")
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    with ThreadingHTTPServer(("127.0.0.1",0),Snapshot) as server:
        server.lock = threading.Lock()
        server.wrong_version = False
        server.started, server.done, server.faults, server.injected = 0, [], [], []
        thread = threading.Thread(target=server.serve_forever,daemon=True)
        thread.start()
        try:
            run = metal if args.metal else verify
            run(args.binary.resolve(), args.out, server)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
