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
        if self.path != f"/{VERSION}/{name}" or (name not in MANIFEST["outputs"] and name != "imagery.aps4"):
            return self.send_error(404)
        m = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
        if not m:
            return self.send_error(400)
        lo, hi = map(int, m.groups())
        assert 0 <= lo <= hi and hi-lo < (440000 if name == "imagery.aps4" else 32768)
        src = ASSETS / name
        with src.open("rb") as f:
            f.seek(lo)
            data = f.read(hi-lo+1)
        state = self.server
        with state.lock:
            n = state.started
            state.started += 1
            state.payload += len(data)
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
        # The mirror serves only the original snapshot. Compare equal
        # installed layers, then check the independent extension separately.
        installed=tmp/"installed"
        installed.mkdir()
        for name in MANIFEST["outputs"]:
            (installed/name).symlink_to(ASSETS/name)
        cache = tmp/"cache"
        def run(name, *flags, local=False, store=cache):
            folder = out/name
            folder.mkdir()
            before = server.started
            args = [binary, "--verify-stream", "--stream-stats", "--assets", installed if local else tmp,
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
        (installed/"packs").mkdir()
        (installed/"packs/himalaya").symlink_to(ASSETS/"packs/himalaya")
        extended = run("extended","--offline",local=True)
        assert all(r["level"]=="14" and r["failed"]=="0" for r in extended if r["site"]=="Everest")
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
        for name in ["earth.aps4", "world.aps4", "hawaii.aps", "hawaii.png", "coast.png", "basalt.png", "slopes.png"]:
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


def imagery(binary, out, server):
    """Validate decoded pixels, cut, retry, cache repair and offline policy."""
    origin = f"http://127.0.0.1:{server.server_port}"
    with tempfile.TemporaryDirectory(dir=out) as tmp, (out/"summary.csv").open("w") as f:
        tmp = Path(tmp)
        for name in ["earth.aps4","world.aps4","imagery.idx",*[f"face{i}.aps4" for i in range(6)]]:
            (tmp/name).symlink_to(ASSETS/name)
        cache = tmp/"cache"
        (tmp/"packs").mkdir()
        (tmp/"packs/himalaya").symlink_to(ASSETS/"packs/himalaya")
        report = csv.writer(f)
        report.writerow(["mode","requests","range_bytes","fuji_first_ms","fuji_full_ms",
                         "wenchang_first_ms","wenchang_full_ms","fuji_crc","wenchang_crc"])
        def run(name, *flags, local=False, store=cache):
            folder = out/name
            folder.mkdir()
            before, payload = server.started, server.payload
            args = [binary, "--review", "atlas", "--no-orbit", "--stream-stats", "--assets", ASSETS if local else tmp,
                    "--cache", store, *flags]
            with (folder/"log.txt").open("w") as log:
                subprocess.run(args,cwd=folder,stdout=log,stderr=log,check=True,timeout=150)
            with (folder/"runs/atlas.csv").open() as rows:
                rows = list(csv.DictReader(rows))
            assert len(rows)==9 and rows[3]["cover"]=="Inland" and rows[4]["cover"]=="Land"
            assert all(float(r["ground_m"]) < 0 for r in rows[3:5])
            assert all(r["base_crc"]==r["hd_crc"] for r in rows[3:])
            n = server.started-before
            if local or "--offline" in flags or "--remote" not in flags:
                assert n==0
            print(name,n,server.payload-payload,rows[0]["source"],flush=True)
            report.writerow([name,n,server.payload-payload,*[r[k] for r in rows[:2] for k in ("first_ms","full_ms")],
                             *[r["hd_crc"] for r in rows[:2]]])
            f.flush()
            return rows

        def signature(rows):
            return [(r["cut_crc"],r["mesh_crc"],r["base_crc"],r["hd_crc"]) for r in rows]

        remote = ["--remote",origin]
        full = run("installed",*remote,local=True)
        assert all(r["ready"]==r["wanted"]=="85" and r["base_crc"]!=r["hd_crc"] for r in full[:3])
        assert signature(full)[0]==signature(full)[2]
        base = run("empty","--offline",*remote)
        assert all(r["hd_crc"]==r["base_crc"] for r in base)
        assert [s[:3] for s in signature(base)]==[s[:3] for s in signature(full)]
        assert signature(run("cold",*remote))==signature(full)
        assert server.started==171
        assert signature(run("warm",*remote))==signature(full) and server.started==171
        assert signature(run("offline",*remote,"--offline"))==signature(full)
        assert signature(run("default"))==signature(full)
        bad=max(cache.rglob("*.block"),key=lambda p:p.stat().st_size)
        bad.write_bytes(bytes(bad.stat().st_size))
        assert signature(run("repair",*remote))==signature(full) and server.started==173
        # Reject the first root three times. Wenchang and the subsequent
        # revisit to Fuji use the recovered provider in the same process.
        server.faults=["full","truncate","crc","503"]
        fault=run("fault",*remote,store=tmp/"fault")
        assert not server.faults and fault[0]["failed"]=="1"
        assert signature(fault)[0]==signature(base)[0]
        assert signature(fault)[1:]==signature(full)[1:]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out",type=Path)
    parser.add_argument("--imagery",action="store_true",help="compare installed and streamed colour pages on Metal")
    parser.add_argument("--metal", action="store_true", help="render cold and warm verification routes")
    parser.add_argument("--binary",type=Path,default=ROOT/"target/release/apsinaut")
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    with ThreadingHTTPServer(("127.0.0.1",0),Snapshot) as server:
        server.lock = threading.Lock()
        server.wrong_version = False
        server.started, server.done, server.faults, server.injected = 0, [], [], []
        server.payload = 0
        thread = threading.Thread(target=server.serve_forever,daemon=True)
        thread.start()
        try:
            run = imagery if args.imagery else metal if args.metal else verify
            run(args.binary.resolve(), args.out, server)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
