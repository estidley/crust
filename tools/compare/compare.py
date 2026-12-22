"""Opens test pages in Crust and in Google Chrome, and compares what they report.

One browser and one page at a time, each with a fresh profile and a window of
1280 by 900. README.md in this folder says how to use it.
"""

import argparse
import base64
import ctypes
import hashlib
import json
import os
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from ctypes import wintypes
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import unquote

import psutil

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
PAGES = HERE / "pages"
BROWSERS = {
    "chrome": Path(os.environ.get("ProgramFiles", "")) / "Google/Chrome/Application/chrome.exe",
    "rust": REPO / "native/target/release/crust-native.exe",
}
CHROMIUM_OPTIONS = [
    "--window-size=1280,900",
    "--no-first-run",
    "--no-default-browser-check",
    # Without these it draws less while another window covers it.
    "--disable-features=CalculateNativeWinOcclusion",
    "--disable-backgrounding-occluded-windows",
]
LONGEST_WAIT = 60
SETTLE = 3


def red_picture():
    """A red PNG, 3 pixels wide and 2 high."""

    def chunk(kind, data):
        check = struct.pack(">I", zlib.crc32(kind + data))
        return struct.pack(">I", len(data)) + kind + data + check

    header = struct.pack(">IIBBBBB", 3, 2, 8, 2, 0, 0, 0)
    rows = (b"\0" + b"\xff\0\0" * 3) * 2
    parts = chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows))
    return b"\x89PNG\r\n\x1a\n" + parts + chunk(b"IEND", b"")


PICTURE = red_picture()
ANY_SITE = {"Access-Control-Allow-Origin": "*"}
ADDED = b"window.addedBy=document.currentScript&&new URL(document.currentScript.src).pathname"
# Path: content, type and extra headers.
ANSWERS = {
    "/added.js": (ADDED, "text/javascript", {}),
    "/bytes": (bytes(range(256)), "application/octet-stream", {}),
    "/dot.png": (PICTURE, "image/png", {}),
    "/late.css": (b"#late#late{width:77px}", "text/css", {}),
    "/open.png": (PICTURE, "image/png", ANY_SITE),
    "/pic.png": (PICTURE, "image/png", {}),
    "/slow": (b"slow", "text/plain", {}),
}


class Handler(SimpleHTTPRequestHandler):
    """Serves the pages, and what they need to test requests."""

    protocol_version = "HTTP/1.1"
    extensions_map = {
        **SimpleHTTPRequestHandler.extensions_map,
        ".js": "text/javascript",
        ".wasm": "application/wasm",
    }

    def __init__(self, *args):
        super().__init__(*args, directory=str(PAGES))

    def log_message(self, *_):
        pass

    def do_GET(self):
        path, _, query = self.path.partition("?")
        if path == "/report":
            self.server.report(unquote(query))
            self.reply(b"ok")
        elif path == "/socket":
            self.echo_messages()
        elif path in ("/echo", "/cors"):
            self.echo_request()
        elif path == "/away.png":
            other = self.server.other_site + "/dot.png"
            self.reply(b"", code=302, extra={"Location": other})
        elif path == "/behave.html":
            page = (PAGES / "behave.html").read_text("utf8")
            page = page.replace("var R=", f"var OTHER='{self.server.other_site}',R=", 1)
            cookie = {"Set-Cookie": "secret=1; HttpOnly"}
            self.reply(page.encode(), "text/html", extra=cookie)
        elif path in ANSWERS:
            if path == "/slow":
                time.sleep(2)
            content, kind, extra = ANSWERS[path]
            self.reply(content, kind, extra=extra)
        else:
            super().do_GET()

    def do_POST(self):
        if self.path == "/report":
            # Too long for an address.
            self.server.report(self.rfile.read(int(self.headers["Content-Length"])).decode())
            self.reply(b"ok")
        else:
            self.echo_request()

    do_PUT = do_DELETE = do_POST

    def do_OPTIONS(self):
        allowed = {
            "Access-Control-Allow-Methods": "PUT",
            "Access-Control-Allow-Headers": "X-Token",
        }
        self.reply(b"", code=204, extra=allowed)

    def reply(self, content, kind="text/plain", code=200, extra=None):
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(content)))
        self.send_header("X-Reply", "yes")
        if self.path.startswith("/cors"):
            origin = self.headers.get("Origin", "null")
            self.send_header("Access-Control-Allow-Origin", origin)
        for name, value in (extra or {}).items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(content)

    def echo_request(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length).decode("utf8", "replace")
        if self.path == "/report":
            self.server.report(body)
            self.reply(b"ok")
            return
        headers = {name.lower(): value for name, value in self.headers.items()}
        seen = {"method": self.command, "headers": headers, "body": body}
        self.reply(json.dumps(seen).encode(), "application/json")

    def echo_messages(self):
        """A WebSocket that sends every short message back."""
        key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        accept = base64.b64encode(hashlib.sha1(key.encode()).digest()).decode()
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", accept)
        self.end_headers()
        while True:
            first, second = self.rfile.read(2)
            mask = self.rfile.read(4)
            masked = self.rfile.read(second & 127)
            data = bytes(byte ^ mask[at % 4] for at, byte in enumerate(masked))
            closes = first & 15 == 8
            answer = data if closes else b"echo " + data
            self.wfile.write(bytes([0x88 if closes else 0x81, len(answer)]) + answer)
            if closes:
                self.close_connection = True
                return


class Server(ThreadingHTTPServer):
    # Chrome opens many connections at once, and the usual line of 5 turns some away.
    request_queue_size = 128

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.site = f"http://127.0.0.1:{self.server_port}"
        # The same server, but another site as far as a browser knows.
        self.other_site = f"http://localhost:{self.server_port}"
        self.reports = []

    def report(self, text):
        self.reports.append((time.perf_counter(), text))

    def handle_error(self, *_):
        """Browsers drop connections when they close. That's fine."""


def find_window(pids):
    """The first visible window with a title that one of the processes has."""
    user32 = ctypes.windll.user32
    found = []

    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def look(window, _):
        pid = wintypes.DWORD()
        user32.GetWindowThreadProcessId(wintypes.HWND(window), ctypes.byref(pid))
        titled = user32.GetWindowTextLengthW(wintypes.HWND(window)) > 0
        if pid.value in pids and titled and user32.IsWindowVisible(wintypes.HWND(window)):
            found.append(window)
        return True

    user32.EnumWindows(look, 0)
    return found[0] if found else None


def family(process):
    """The process and everything it started."""
    try:
        parent = psutil.Process(process.pid)
        return [parent, *parent.children(recursive=True)]
    except psutil.Error:
        return []


def own_memory(processes):
    """The memory that only these processes use, in MB."""
    total = 0
    for process in processes:
        try:
            total += process.memory_full_info().uss
        except psutil.Error:
            pass
    return round(total / 2**20)


def stop(processes):
    for process in reversed(processes):
        try:
            process.terminate()
        except psutil.Error:
            pass
    psutil.wait_procs(processes, timeout=5)


def run(server, name, program, page):
    """Opens one page in one browser, and says how that went."""
    server.reports.clear()
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as profile:
        options = CHROMIUM_OPTIONS if name == "chrome" else []
        command = [program, f"--user-data-dir={profile}", *options]
        started = time.perf_counter()
        process = subprocess.Popen(
            [*command, f"{server.site}/{page}.html"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        window = opened = None
        while time.perf_counter() - started < LONGEST_WAIT and process.poll() is None:
            if window is None:
                window = find_window({member.pid for member in family(process)})
                if window is not None:
                    opened = round((time.perf_counter() - started) * 1000)
                    no_focus = 0x14
                    place = (None, 60, 60, 1280, 900, no_focus)
                    ctypes.windll.user32.SetWindowPos(wintypes.HWND(window), *place)
            elif server.reports:
                break
            time.sleep(0.01)
        time.sleep(SETTLE)
        members = family(process)
        memory = own_memory(members)
        stop(members)
    report = server.reports[0][1] if server.reports else None
    return {"window_ms": opened, "memory_mb": memory, "report": read_report(report)}


def read_report(text):
    """Turns the forms that pages report in into names and answers."""
    if text is None:
        return {}
    try:
        report = json.loads(text)
    except ValueError:
        return {"result": text.strip()}
    if isinstance(report.get("R"), list):
        return dict(line.split("=", 1) for line in report["R"] if "=" in line)
    return report


def show(page, results):
    for name, result in results.items():
        print(f"{page} in {name}: window {result['window_ms']} ms, {result['memory_mb']} MB")
        if not result["report"]:
            print("  The page sent no report.")
        elif page == "speed":
            parts = ", ".join(f"{part} {ms}" for part, ms in result["report"].items())
            print(f"  {sum(result['report'].values()):.0f} ms: {parts}")
        elif len(results) == 1:
            for check, answer in result["report"].items():
                print(f"  {check}: {json.dumps(answer)[:200]}")
    if len(results) < 2 or page == "speed":
        return
    ours, theirs = (results[name]["report"] for name in ("rust", "chrome"))
    if page == "surface":
        show_missing(ours, theirs)
        return
    checks = list({**theirs, **ours})
    different = [check for check in checks if ours.get(check) != theirs.get(check)]
    print(f"  {len(checks) - len(different)} of {len(checks)} answers are the same")
    for check in different:
        print(f"  {check}")
        print(f"    rust    {json.dumps(ours.get(check))[:300]}")
        print(f"    chrome  {json.dumps(theirs.get(check))[:300]}")


def show_missing(ours, theirs):
    """Lists the members that Chrome's objects have and Crust's don't."""
    lacks = {thing: sorted(set(names) - set(ours.get(thing, []))) for thing, names in theirs.items()}
    known = sum(map(len, theirs.values()))
    missing = sum(map(len, lacks.values()))
    print(f"  {known - missing} of {known} names are there ({(known - missing) / known:.1%})")
    for thing, names in lacks.items():
        if names:
            print(f"  {thing}: {'all of ' if thing not in ours else ''}{' '.join(names)}")


def main():
    pages = sorted(path.stem for path in PAGES.glob("*.html"))
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("pages", nargs="+", choices=pages, metavar="page", help=", ".join(pages))
    parser.add_argument("--only", choices=BROWSERS, help="run just one of the two")
    for name, program in BROWSERS.items():
        parser.add_argument(f"--{name}", type=Path, default=program, help=f"default: {program}")
    chosen = parser.parse_args()
    programs = {name: getattr(chosen, name) for name in BROWSERS if chosen.only in (None, name)}
    for name, program in programs.items():
        if not program.is_file():
            sys.exit(f"There is no {program}. Get it, or say where it is with --{name}.")
    server = Server()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    for page in chosen.pages:
        results = {}
        for name, program in programs.items():
            results[name] = run(server, name, program, page)
            time.sleep(1)
        show(page, results)


if __name__ == "__main__":
    if os.name != "nt":
        sys.exit("Crust runs on Windows only for now.")
    main()
