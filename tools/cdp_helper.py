"""Shared local Chrome DevTools Protocol (CDP) helpers for Crust end-to-end tests.

Uses only the Python standard library plus `psutil`.
"""

import base64
import json
import os
import shutil
import socket
import struct
import subprocess
import tempfile
import time
import urllib.parse
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path

import psutil

REPO = Path(__file__).resolve().parent.parent
DEFAULT_EXE = REPO / "target/bundle/release/crust.exe"


class QuietHTTPServer(ThreadingHTTPServer):
    """ThreadingHTTPServer that ignores normal browser socket resets on shutdown."""

    def handle_error(self, request, client_address):
        _, exc, _ = __import__("sys").exc_info()
        if isinstance(exc, (ConnectionResetError, ConnectionAbortedError, BrokenPipeError)):
            return
        super().handle_error(request, client_address)

SHADOW_TEXT_JS = """(() => {
    function dump(root) {
        if (!root) return '';
        let out = '';
        for (const node of root.childNodes) {
            if (node.nodeType === 3) out += node.textContent;
            else if (node.nodeType === 1) {
                if (node.tagName === 'SCRIPT' || node.tagName === 'STYLE' || node.hidden) continue;
                const st = getComputedStyle(node);
                if (st && (st.display === 'none' || st.visibility === 'hidden')) continue;
                if (node.shadowRoot) out += dump(node.shadowRoot);
                out += dump(node);
                if (['TR','DIV','P','H1','H2','H3','LI','BR','SECTION','CR-LINK-ROW','SETTINGS-TOGGLE-BUTTON'].includes(node.tagName)) out += '\\n';
            }
        }
        return out;
    }
    return dump(document.body || document.documentElement);
})()"""


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class CdpSocket:
    """Minimal RFC 6455 client for local Chrome DevTools Protocol sockets."""

    def __init__(self, ws_url, timeout=25):
        parsed = urllib.parse.urlparse(ws_url)
        host = parsed.hostname or "127.0.0.1"
        port = parsed.port or 80
        path = parsed.path or "/"
        if parsed.query:
            path = f"{path}?{parsed.query}"
        self.sock = socket.create_connection((host, port), timeout=timeout)
        self.sock.settimeout(timeout)
        key = base64.b64encode(os.urandom(16)).decode("ascii")
        self.sock.sendall(
            (
                f"GET {path} HTTP/1.1\r\n"
                f"Host: {host}:{port}\r\n"
                f"Upgrade: websocket\r\n"
                f"Connection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\n"
                f"Sec-WebSocket-Version: 13\r\n\r\n"
            ).encode("ascii")
        )
        response = b""
        while b"\r\n\r\n" not in response:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise RuntimeError("WebSocket handshake closed early")
            response += chunk
        header, self.buf = response.split(b"\r\n\r\n", 1)
        if b" 101 " not in header.splitlines()[0]:
            raise RuntimeError(f"WebSocket upgrade failed: {header!r}")
        self.seq = 0

    def _read_exact(self, n):
        while len(self.buf) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise EOFError("WebSocket closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def send_text(self, text):
        data = text.encode("utf-8")
        mask = os.urandom(4)
        header = bytearray([0x81])
        length = len(data)
        if length < 126:
            header.append(0x80 | length)
        elif length < 65536:
            header.append(0x80 | 126)
            header.extend(struct.pack("!H", length))
        else:
            header.append(0x80 | 127)
            header.extend(struct.pack("!Q", length))
        header.extend(mask)
        masked = bytes(b ^ mask[i & 3] for i, b in enumerate(data))
        self.sock.sendall(bytes(header) + masked)

    def recv_text(self):
        chunks = []
        while True:
            b1, b2 = self._read_exact(2)
            fin = (b1 & 0x80) != 0
            opcode = b1 & 0x0F
            masked = (b2 & 0x80) != 0
            length = b2 & 0x7F
            if length == 126:
                length = struct.unpack("!H", self._read_exact(2))[0]
            elif length == 127:
                length = struct.unpack("!Q", self._read_exact(8))[0]
            mask = self._read_exact(4) if masked else None
            payload = self._read_exact(length)
            if mask is not None:
                payload = bytes(b ^ mask[i & 3] for i, b in enumerate(payload))
            if opcode == 0x8:
                raise EOFError("WebSocket close frame")
            if opcode == 0x9:
                self.sock.sendall(bytes([0x8A, 0x80]) + b"\x00\x00\x00\x00")
                continue
            if opcode == 0xA:
                continue
            chunks.append(payload)
            if fin:
                return b"".join(chunks).decode("utf-8")

    def call(self, method, **params):
        self.seq += 1
        req_id = self.seq
        self.send_text(json.dumps({"id": req_id, "method": method, "params": params}))
        while True:
            msg = json.loads(self.recv_text())
            if msg.get("id") == req_id:
                if "error" in msg:
                    raise RuntimeError(f"CDP {method} failed: {msg['error']}")
                return msg.get("result", {})

    def js(self, expr, await_promise=True):
        res = self.call(
            "Runtime.evaluate",
            expression=expr,
            awaitPromise=await_promise,
            returnByValue=True,
        )
        if "exceptionDetails" in res:
            raise RuntimeError(f"JS exception: {res['exceptionDetails']}")
        return res.get("result", {}).get("value")

    def shadow_text(self):
        return self.js(SHADOW_TEXT_JS, await_promise=False) or ""

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


def list_targets(port):
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=3) as resp:
        return json.load(resp)


def wait_cdp(port, url_substr=None, timeout=25):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            targets = list_targets(port)
            pages = [t for t in targets if t.get("type") == "page"]
            if pages and (url_substr is None or any(url_substr in t.get("url", "") for t in pages)):
                return targets
        except Exception:
            pass
        time.sleep(0.25)
    raise RuntimeError(f"DevTools did not come up on port {port}")


def open_tab(port, url, settle=1.5):
    encoded = urllib.parse.quote(url, safe=":/?#[]@!$&'()*+,;=-._~%")
    req = urllib.request.Request(f"http://127.0.0.1:{port}/json/new?{encoded}", method="PUT")
    with urllib.request.urlopen(req, timeout=10) as resp:
        target = json.load(resp)
    time.sleep(settle)
    return CdpSocket(target["webSocketDebuggerUrl"]), target["id"]


def close_tab(port, target_id):
    try:
        urllib.request.urlopen(f"http://127.0.0.1:{port}/json/close/{target_id}", timeout=5).read()
    except Exception:
        pass


def stop_profile(exe_name, profile, timeout=15):
    needle = str(profile).lower().replace("/", "\\")
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        found = []
        for proc in psutil.process_iter(["name", "cmdline"]):
            if (proc.info["name"] or "").lower() == exe_name.lower():
                cmd = " ".join(proc.info["cmdline"] or []).lower().replace("/", "\\")
                if needle in cmd:
                    found.append(proc)
        if not found:
            return
        for proc in found:
            try:
                proc.terminate()
            except psutil.Error:
                pass
        time.sleep(0.3)
    for proc in psutil.process_iter(["name", "cmdline"]):
        if (proc.info["name"] or "").lower() == exe_name.lower():
            cmd = " ".join(proc.info["cmdline"] or []).lower().replace("/", "\\")
            if needle in cmd:
                try:
                    proc.kill()
                except psutil.Error:
                    pass


def launch_crust(exe, profile, url, extra_args=None, cdp_port=None):
    port = cdp_port or free_port()
    cmd = [
        str(exe),
        f"--user-data-dir={profile}",
        f"--remote-debugging-port={port}",
        "--window-size=1280,840",
        "--no-first-run",
        "--no-default-browser-check",
    ]
    if extra_args:
        cmd.extend(extra_args)
    if url:
        cmd.append(url)
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return proc, port


def make_temp_profile(prefix="crust-test-"):
    return Path(tempfile.mkdtemp(prefix=prefix))


def cleanup_profile(profile):
    shutil.rmtree(profile, ignore_errors=True)
