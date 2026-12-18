"""Compares Crust against installed Chrome, Edge, and Opera following the rules
in docs/DESIGN.md#rules-for-speed-claims.

Measures one browser at a time, with fresh profiles and a 1280x900 window,
over multiple rounds:
  - Window start time (ms) and first-page-ready time (ms)
  - Script benchmark (`speed.html`, ms)
  - Frame rate (FPS) on a local 2D canvas animation workload
  - Memory (private working set, MB) and idle CPU (%) across test sites

usage:
  python tools/compare/compare_browsers.py [--crust PATH] [--rounds 5] [--memory-rounds 3]
"""

import argparse
import ctypes
import json
import os
import platform
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from ctypes import wintypes
from datetime import date
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import unquote

import psutil

from compare import CHROMIUM_OPTIONS, REPO, Server, family, find_window, own_memory, stop

RESULTS = REPO / "docs/browser_comparison.json"

BROWSER_CANDIDATES = {
    "crust": [REPO / "target/bundle/release/crust.exe"],
    "chrome": [
        Path(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        Path(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
    ],
    "edge": [
        Path(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
        Path(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
    ],
    "opera": [
        Path(r"C:\Program Files\Opera\opera.exe"),
        Path(os.environ.get("LOCALAPPDATA", "")) / r"Programs\Opera\opera.exe",
    ],
}

EXTRA_FLAGS = {
    "crust": CHROMIUM_OPTIONS + ["--no-first-run", "--no-default-browser-check"],
    "chrome": CHROMIUM_OPTIONS + ["--no-first-run", "--no-default-browser-check"],
    "edge": CHROMIUM_OPTIONS + ["--no-first-run", "--no-default-browser-check", "--disable-fre"],
    "opera": CHROMIUM_OPTIONS + ["--no-first-run", "--no-default-browser-check"],
}

SITES = {
    "example.com": "https://example.com",
    "Hacker News": "https://news.ycombinator.com",
    "The Rust book": "https://doc.rust-lang.org/book/",
    "A GitHub page": "https://github.com/DioxusLabs/blitz",
    "A page with workers": "worker",
}

FPS_HTML = b"""<!doctype html>
<meta charset="utf-8"><title>Crust FPS Bench</title>
<canvas id="c" width="900" height="600"></canvas>
<script>
const ctx = document.getElementById('c').getContext('2d');
let frames = 0;
let start = 0;
function step(t) {
  if (!start) start = t;
  frames++;
  ctx.fillStyle = '#181412';
  ctx.fillRect(0, 0, 900, 600);
  for (let i = 0; i < 200; i++) {
    const a = t * 0.002 + i * 0.15;
    ctx.fillStyle = i % 2 ? '#D87839' : '#FFD58B';
    ctx.fillRect(450 + Math.cos(a) * (40 + i * 1.4), 300 + Math.sin(a * 1.3) * (30 + i), 12, 12);
  }
  const elapsed = t - start;
  if (elapsed >= 2000) {
    const fps = (frames * 1000) / elapsed;
    fetch('/fps-report?' + encodeURIComponent(fps.toFixed(1)));
  } else {
    requestAnimationFrame(step);
  }
}
requestAnimationFrame(step);
</script>
"""

LONGEST_WAIT = 45
LOADING_SETTLE = 10


def start_fps_server():
    reports = []

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_GET(self):
            path, _, query = self.path.partition("?")
            if path == "/fps-report":
                reports.append(float(unquote(query)))
                body, ctype = b"ok", "text/plain"
            else:
                body, ctype = FPS_HTML, "text/html; charset=utf-8"
            self.send_response(200)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

    class Quiet(ThreadingHTTPServer):
        def handle_error(self, request, client_address):
            pass

    srv = Quiet(("127.0.0.1", 0), Handler)
    srv.reports = reports
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


def profile_family(exe_name, profile_dir):
    """Finds all processes belonging to this browser run (handles Edge/Opera launcher handoff)."""
    needle = str(profile_dir).lower().replace("/", "\\")
    out = []
    for proc in psutil.process_iter(["pid", "name", "cmdline"]):
        try:
            if (proc.info["name"] or "").lower() != exe_name.lower():
                continue
            cmd = " ".join(proc.info["cmdline"] or []).lower().replace("/", "\\")
            if needle in cmd:
                out.append(proc)
        except psutil.Error:
            pass
    return out


def open_browser(name, program, url):
    profile = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
    cmd = [str(program), f"--user-data-dir={profile.name}", *EXTRA_FLAGS[name], url]
    started = time.perf_counter()
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    exe_name = program.name
    while True:
        pids = {proc.pid}
        window = find_window(pids)
        if window is None and proc.poll() is not None:
            # Edge/Opera launchers exit 0 after handing off to a new browser PID with the same --user-data-dir.
            members = profile_family(exe_name, profile.name)
            pids = {p.pid for p in members}
            if pids:
                window = find_window(pids)
        if window is not None:
            break
        if time.perf_counter() - started > LONGEST_WAIT:
            close_browser(exe_name, profile, proc)
            raise RuntimeError(f"{name} did not open a window for {url}")
        time.sleep(0.005)
    opened_ms = (time.perf_counter() - started) * 1000.0
    ctypes.windll.user32.SetWindowPos(wintypes.HWND(window), None, 60, 60, 1280, 900, 0x14)
    return profile, proc, started, opened_ms


def close_browser(exe_name, profile, proc):
    members = {p.pid: p for p in family(proc)}
    for p in profile_family(exe_name, profile.name):
        members[p.pid] = p
    stop(list(members.values()))
    # Wait up to 4s for all processes holding the profile to exit before cleanup
    deadline = time.monotonic() + 4.0
    while time.monotonic() < deadline and profile_family(exe_name, profile.name):
        time.sleep(0.15)
    profile.cleanup()
    time.sleep(0.8)


def measure_speed(server, name, program):
    server.reports.clear()
    url = f"{server.site}/speed.html"
    profile, proc, started, opened = open_browser(name, program, url)
    try:
        while not server.reports:
            if time.perf_counter() - started > LONGEST_WAIT:
                raise RuntimeError(f"speed.html timed out in {name}")
            time.sleep(0.005)
        at, text = server.reports[0]
        parts = json.loads(text)
        return {
            "Window opens": round(opened),
            "First page is done": round((at - started) * 1000),
            "Script test": round(sum(parts.values()), 1),
        }
    finally:
        close_browser(program.name, profile, proc)


def measure_fps(fps_server, name, program):
    fps_server.reports.clear()
    url = f"http://127.0.0.1:{fps_server.server_port}/fps"
    profile, proc, started, _ = open_browser(name, program, url)
    try:
        while not fps_server.reports:
            if time.perf_counter() - started > LONGEST_WAIT:
                raise RuntimeError(f"FPS test timed out in {name}")
            time.sleep(0.02)
        return fps_server.reports[0]
    finally:
        close_browser(program.name, profile, proc)


def measure_memory_and_cpu(server, name, program, address):
    server.reports.clear()
    url = address if "://" in address else f"{server.site}/{address}.html"
    profile, proc, started, _ = open_browser(name, program, url)
    try:
        if "://" in address:
            time.sleep(LOADING_SETTLE)
        else:
            while not server.reports:
                if time.perf_counter() - started > LONGEST_WAIT:
                    raise RuntimeError(f"{address} timed out in {name}")
                time.sleep(0.01)
            time.sleep(3.0)
        members = profile_family(program.name, profile.name) or family(proc)
        # Prime per-process CPU timers, wait 3s while idle, sample idle CPU % and private memory.
        for p in members:
            try:
                p.cpu_percent(interval=None)
            except psutil.Error:
                pass
        time.sleep(3.0)
        members = profile_family(program.name, profile.name) or family(proc)
        cpu_total = 0.0
        for p in members:
            try:
                cpu_total += p.cpu_percent(interval=None)
            except psutil.Error:
                pass
        cores = os.cpu_count() or 1
        idle_cpu_pct = round(cpu_total / cores, 2)
        mem_mb = own_memory(members) if members else 0
        return mem_mb, idle_cpu_pct
    finally:
        close_browser(program.name, profile, proc)


def detect_browsers(args):
    found = {}
    missing = []
    for name, candidates in BROWSER_CANDIDATES.items():
        override = getattr(args, name, None)
        if override:
            path = Path(override)
            if path.is_file():
                found[name] = path
            else:
                sys.exit(f"--{name} path not found: {path}")
        else:
            hit = next((p for p in candidates if p.is_file()), None)
            if hit:
                found[name] = hit
            else:
                missing.append(name)
    return found, missing


def median_entry(samples, digits=0):
    med = statistics.median(samples)
    return {"middle": round(med, digits) if digits else round(med), "samples": samples}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=5, help="speed/FPS rounds per browser (default: 5)")
    parser.add_argument("--memory-rounds", type=int, default=3, help="memory/idle-CPU rounds per site (default: 3)")
    for name in BROWSER_CANDIDATES:
        parser.add_argument(f"--{name}", type=Path, default=None, help=f"Path to {name} executable")
    args = parser.parse_args()

    browsers, missing = detect_browsers(args)
    if "crust" not in browsers:
        sys.exit("Crust executable not found; pass --crust PATH.")
    print("Browsers found:", {k: str(v) for k, v in browsers.items()})
    if missing:
        print("Browsers not installed (skipped):", missing)

    server = Server()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    fps_server = start_fps_server()

    try:
        # Warm-up run per browser (excluded from numbers per DESIGN.md rules)
        for name, exe in browsers.items():
            print(f"Warming up {name}...", flush=True)
            measure_speed(server, name, exe)

        speed_runs = {name: [] for name in browsers}
        fps_runs = {name: [] for name in browsers}
        for r in range(args.rounds):
            print(f"Speed & FPS round {r + 1}/{args.rounds}...", flush=True)
            for name, exe in browsers.items():
                speed_runs[name].append(measure_speed(server, name, exe))
                fps_runs[name].append(measure_fps(fps_server, name, exe))

        mem_runs = {site: {name: [] for name in browsers} for site in SITES}
        cpu_runs = {site: {name: [] for name in browsers} for site in SITES}
        for site, addr in SITES.items():
            for r in range(args.memory_rounds):
                print(f"Memory & idle CPU ({site}) round {r + 1}/{args.memory_rounds}...", flush=True)
                for name, exe in browsers.items():
                    mem, cpu = measure_memory_and_cpu(server, name, exe, addr)
                    mem_runs[site][name].append(mem)
                    cpu_runs[site][name].append(cpu)

        results = {
            "date": date.today().isoformat(),
            "system": f"Windows {platform.version()}",
            "browsers": list(browsers.keys()),
            "not_installed": missing,
            "milliseconds": {
                metric: {
                    name: median_entry([s[metric] for s in speed_runs[name]])
                    for name in browsers
                }
                for metric in ("Window opens", "First page is done", "Script test")
            },
            "fps": {name: median_entry(fps_runs[name], digits=1) for name in browsers},
            "megabytes": {
                site: {name: median_entry(mem_runs[site][name]) for name in browsers}
                for site in SITES
            },
            "idle_cpu_percent": {
                site: {name: median_entry(cpu_runs[site][name], digits=2) for name in browsers}
                for site in SITES
            },
        }
        RESULTS.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8", newline="\n")

        print(f"\nSaved {RESULTS}")
        header = "| Metric | " + " | ".join(browsers.keys()) + " |"
        sep = "|---|" + "|".join(["---"] * len(browsers)) + "|"
        print(header)
        print(sep)
        for metric in ("Window opens", "First page is done", "Script test"):
            vals = " | ".join(f"{results['milliseconds'][metric][b]['middle']} ms" for b in browsers)
            print(f"| {metric} | {vals} |")
        vals = " | ".join(f"{results['fps'][b]['middle']} fps" for b in browsers)
        print(f"| Animation frame rate | {vals} |")
        for site in SITES:
            vals = " | ".join(
                f"{results['megabytes'][site][b]['middle']} MB ({results['idle_cpu_percent'][site][b]['middle']}% CPU)"
                for b in browsers
            )
            print(f"| {site} | {vals} |")
    finally:
        server.shutdown()
        fps_server.shutdown()


if __name__ == "__main__":
    if os.name != "nt":
        sys.exit("Crust runs on Windows only for now.")
    main()
