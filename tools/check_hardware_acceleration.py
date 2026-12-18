"""Verifies toggling hardware acceleration on and off in chrome://settings/system.

Tests the real settings toggle, the Relaunch button, GPU state in chrome://gpu
and WebGL, that a normal close after relaunch doesn't loop, and that closing
manually without clicking Relaunch still saves the setting for the next start.

usage: python tools/check_hardware_acceleration.py [CRUST_EXE]
"""

import argparse
import base64
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
from pathlib import Path

import psutil

REPO = Path(__file__).resolve().parent.parent
DEFAULT_EXE = REPO / "target/bundle/release/crust.exe"


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class CdpSocket:
    """Minimal RFC 6455 client for local Chrome DevTools Protocol sockets."""

    def __init__(self, ws_url, timeout=15):
        parsed = urllib.parse.urlparse(ws_url)
        host = parsed.hostname or "127.0.0.1"
        port = parsed.port or 80
        path = parsed.path or "/"
        if parsed.query:
            path = f"{path}?{parsed.query}"
        self.sock = socket.create_connection((host, port), timeout=timeout)
        self.sock.settimeout(timeout)
        key = base64.b64encode(os.urandom(16)).decode("ascii")
        handshake = (
            f"GET {path} HTTP/1.1\r\n"
            f"Host: {host}:{port}\r\n"
            f"Upgrade: websocket\r\n"
            f"Connection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\n"
            f"Sec-WebSocket-Version: 13\r\n\r\n"
        )
        self.sock.sendall(handshake.encode("ascii"))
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
                # Pong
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

    def js(self, expr):
        result = self.call(
            "Runtime.evaluate",
            expression=expr,
            awaitPromise=True,
            returnByValue=True,
        )
        if "exceptionDetails" in result:
            raise RuntimeError(f"JS exception: {result['exceptionDetails']}")
        return result.get("result", {}).get("value")

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


def profile_procs(profile):
    needle = str(profile).lower().replace("/", "\\")
    found = []
    for proc in psutil.process_iter(["name", "cmdline", "pid"]):
        if proc.info["name"] == "crust.exe":
            cmd = " ".join(proc.info["cmdline"] or []).lower().replace("/", "\\")
            if needle in cmd:
                found.append(proc)
    return found


def browser_pids(profile):
    """Main browser process PIDs for this profile (no `--type=` child flag)."""
    needle = str(profile).lower().replace("/", "\\")
    found = []
    for proc in psutil.process_iter(["name", "cmdline", "pid"]):
        if proc.info["name"] == "crust.exe":
            args = proc.info["cmdline"] or []
            joined = " ".join(args).lower().replace("/", "\\")
            if needle in joined and not any(a.startswith("--type=") for a in args):
                found.append(proc.pid)
    return sorted(found)


def stop_profile(profile):
    for _ in range(20):
        procs = profile_procs(profile)
        if not procs:
            return
        for proc in procs:
            try:
                proc.terminate()
            except psutil.Error:
                pass
        time.sleep(0.3)


def wait_cdp(port, timeout=25):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=2) as resp:
                targets = json.load(resp)
            if any(t.get("type") == "page" for t in targets):
                return targets
        except Exception:
            pass
        time.sleep(0.3)
    raise RuntimeError(f"Crust DevTools did not come up on port {port}")


def open_tab(port, url, settle=2.0):
    req = urllib.request.Request(f"http://127.0.0.1:{port}/json/new?{url}", method="PUT")
    with urllib.request.urlopen(req, timeout=10) as resp:
        target = json.load(resp)
    time.sleep(settle)
    return CdpSocket(target["webSocketDebuggerUrl"])


def inspect_state(port):
    ws_sys = open_tab(port, "chrome://settings/system")
    try:
        settings = ws_sys.js(
            """(async () => {
                const pref = await new Promise(r =>
                    chrome.settingsPrivate.getPref('hardware_acceleration_mode.enabled', r)
                );
                function findToggle(el) {
                    if (!el) return null;
                    if (el.tagName && el.tagName.toLowerCase() === 'settings-toggle-button'
                        && el.pref && el.pref.key === 'hardware_acceleration_mode.enabled') {
                        return el;
                    }
                    if (el.shadowRoot) {
                        for (const c of el.shadowRoot.children) {
                            const r = findToggle(c);
                            if (r) return r;
                        }
                    }
                    for (const c of (el.children || [])) {
                        const r = findToggle(c);
                        if (r) return r;
                    }
                    return null;
                }
                const toggle = findToggle(document.querySelector('settings-ui'));
                return {
                    prefValue: pref && pref.value,
                    toggleFound: !!toggle,
                    toggleChecked: toggle ? !!toggle.checked : null,
                    toggleLabel: toggle ? toggle.label : null,
                };
            })()"""
        )
    finally:
        ws_sys.close()

    ws_gpu = open_tab(port, "chrome://gpu/")
    try:
        gpu_lines = ws_gpu.js(
            """(() => {
                function text(el) {
                    if (!el) return '';
                    let s = '';
                    if (el.shadowRoot) s += text(el.shadowRoot);
                    for (const c of el.childNodes) {
                        if (c.nodeType === 3) s += c.textContent;
                        else if (c.nodeType === 1) s += text(c) + '\\n';
                    }
                    return s;
                }
                return text(document.body).split('\\n').map(s => s.trim()).filter(Boolean);
            })()"""
        )
    finally:
        ws_gpu.close()

    features = {}
    keys = {"Canvas:", "Compositing:", "Rasterization:", "Video Decode:", "WebGL:", "WebGL2:"}
    for i, line in enumerate(gpu_lines):
        if line in keys and i + 1 < len(gpu_lines):
            features[line.rstrip(":")] = gpu_lines[i + 1]

    ws_gl = open_tab(port, "about:blank", settle=1.0)
    try:
        webgl = ws_gl.js(
            """(() => {
                const c = document.createElement('canvas');
                const g = c.getContext('webgl2') || c.getContext('webgl');
                const ext = g && g.getExtension('WEBGL_debug_renderer_info');
                return g && ext ? g.getParameter(ext.UNMASKED_RENDERER_WEBGL) : null;
            })()"""
        )
    finally:
        ws_gl.close()

    return settings, features, webgl


def toggle_setting_in_ui(port, click_relaunch):
    ws = open_tab(port, "chrome://settings/system")
    try:
        result = ws.js(
            f"""(async () => {{
                function findToggle(el) {{
                    if (!el) return null;
                    if (el.tagName && el.tagName.toLowerCase() === 'settings-toggle-button'
                        && el.pref && el.pref.key === 'hardware_acceleration_mode.enabled') {{
                        return el;
                    }}
                    if (el.shadowRoot) {{
                        for (const c of el.shadowRoot.children) {{
                            const r = findToggle(c);
                            if (r) return r;
                        }}
                    }}
                    for (const c of (el.children || [])) {{
                        const r = findToggle(c);
                        if (r) return r;
                    }}
                    return null;
                }}
                function findRelaunch(el) {{
                    if (!el) return null;
                    if (el.tagName && el.tagName.toLowerCase() === 'cr-button'
                        && el.textContent.trim() === 'Relaunch' && el.offsetParent) {{
                        return el;
                    }}
                    if (el.shadowRoot) {{
                        for (const c of el.shadowRoot.children) {{
                            const r = findRelaunch(c);
                            if (r) return r;
                        }}
                    }}
                    for (const c of (el.children || [])) {{
                        const r = findRelaunch(c);
                        if (r) return r;
                    }}
                    return null;
                }}
                const root = document.querySelector('settings-ui');
                const toggle = findToggle(root);
                if (!toggle) throw new Error('hardware acceleration toggle not found');
                const control = toggle.shadowRoot && toggle.shadowRoot.querySelector('cr-toggle');
                if (!control) throw new Error('cr-toggle inside settings-toggle-button not found');
                const before = !!toggle.checked;
                control.click();
                await new Promise(r => setTimeout(r, 600));
                const after = !!toggle.checked;
                const btn = findRelaunch(root);
                if (!btn) throw new Error('Relaunch button did not appear after toggling');
                if ({'true' if click_relaunch else 'false'}) {{
                    btn.click();
                }}
                return {{ before, after, relaunchShown: !!btn }};
            }})()"""
        )
        return result
    finally:
        ws.close()


def close_browser(port):
    ws = open_tab(port, "about:blank", settle=0.5)
    try:
        try:
            ws.call("Browser.close")
        except Exception:
            pass
    finally:
        ws.close()


def wait_for_relaunch(profile, old_pids, port, timeout=25):
    deadline = time.monotonic() + timeout
    old_set = set(old_pids)
    saw_new = None
    while time.monotonic() < deadline:
        current = browser_pids(profile)
        new_ones = [pid for pid in current if pid not in old_set]
        if new_ones and not (old_set & set(current)):
            saw_new = new_ones
            break
        time.sleep(0.25)
    if not saw_new:
        raise RuntimeError(
            f"Crust did not relaunch cleanly (old={old_pids}, current={browser_pids(profile)})"
        )
    targets = wait_cdp(port, timeout=20)
    time.sleep(1.5)
    return saw_new, targets


def wait_for_exit(profile, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if not profile_procs(profile):
            return True
        time.sleep(0.25)
    return False


def assert_eq(actual, expected, label):
    if actual != expected:
        raise AssertionError(f"{label}: expected {expected!r}, got {actual!r}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", default=str(DEFAULT_EXE))
    args = parser.parse_args()
    exe = Path(args.exe)
    if not exe.is_file():
        sys.exit(f"Crust binary not found: {exe}")

    profile = Path(tempfile.mkdtemp(prefix="crust-hwaccel-test-"))
    port = free_port()

    def launch(extra_urls=()):
        cmd = [
            str(exe),
            f"--user-data-dir={profile}",
            f"--remote-debugging-port={port}",
            "--window-size=1024,700",
            *extra_urls,
        ]
        return subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    try:
        # 1. Fresh launch: hardware acceleration is ON by default.
        launch(["about:blank"])
        wait_cdp(port)
        time.sleep(1.5)
        pids1 = browser_pids(profile)
        settings1, gpu1, gl1 = inspect_state(port)
        print("1. Initial:", settings1, gpu1, gl1)
        assert_eq(settings1["toggleFound"], True, "initial toggleFound")
        assert_eq(settings1["prefValue"], True, "initial prefValue")
        assert_eq(settings1["toggleChecked"], True, "initial toggleChecked")
        has_hw_gpu = any("Hardware accelerated" in v for v in gpu1.values())
        if not has_hw_gpu:
            raise AssertionError(f"Expected hardware acceleration enabled initially: {gpu1}")

        # 2. Toggle OFF in chrome://settings/system and click Relaunch.
        toggle1 = toggle_setting_in_ui(port, click_relaunch=True)
        print("2. Toggled OFF + Relaunch:", toggle1)
        assert_eq(toggle1["before"], True, "toggle OFF before")
        assert_eq(toggle1["after"], False, "toggle OFF after")
        assert_eq(toggle1["relaunchShown"], True, "relaunch button shown")

        pids2, targets2 = wait_for_relaunch(profile, pids1, port)
        print("   Relaunched PIDs:", pids1, "->", pids2, "tabs:", [t["url"] for t in targets2 if t["type"] == "page"])
        if any(t.get("url") == "about:blank" for t in targets2 if t["type"] == "page"):
            raise AssertionError(f"Stale startup URL reopened on relaunch: {targets2}")

        settings2, gpu2, gl2 = inspect_state(port)
        print("   After OFF relaunch:", settings2, gpu2, gl2)
        assert_eq(settings2["prefValue"], False, "OFF prefValue")
        assert_eq(settings2["toggleChecked"], False, "OFF toggleChecked")
        for key in ("Canvas", "Compositing", "Rasterization", "Video Decode", "WebGL"):
            if key in gpu2 and "Software only" not in gpu2[key]:
                raise AssertionError(f"Expected {key} to be Software only when OFF, got {gpu2[key]!r}")

        # 3. Toggle ON in chrome://settings/system and click Relaunch.
        toggle2 = toggle_setting_in_ui(port, click_relaunch=True)
        print("3. Toggled ON + Relaunch:", toggle2)
        assert_eq(toggle2["before"], False, "toggle ON before")
        assert_eq(toggle2["after"], True, "toggle ON after")

        pids3, _ = wait_for_relaunch(profile, pids2, port)
        print("   Relaunched PIDs:", pids2, "->", pids3)
        settings3, gpu3, gl3 = inspect_state(port)
        print("   After ON relaunch:", settings3, gpu3, gl3)
        assert_eq(settings3["prefValue"], True, "ON prefValue")
        assert_eq(settings3["toggleChecked"], True, "ON toggleChecked")
        if not any("Hardware accelerated" in v for v in gpu3.values()):
            raise AssertionError(f"Expected hardware acceleration back ON: {gpu3}")

        # 4. Normal close after relaunch must stay closed (no relaunch loop).
        close_browser(port)
        if not wait_for_exit(profile):
            raise AssertionError("Crust did not exit cleanly after normal close")
        time.sleep(3.0)
        if profile_procs(profile):
            raise AssertionError(f"Crust unexpectedly relaunched after normal close: {profile_procs(profile)}")
        print("4. Normal close after relaunch stayed closed.")

        # 5. Toggle OFF, close manually without clicking Relaunch, then launch again.
        launch(["about:blank"])
        wait_cdp(port)
        time.sleep(1.5)
        toggle3 = toggle_setting_in_ui(port, click_relaunch=False)
        assert_eq(toggle3["after"], False, "manual close toggle OFF")
        close_browser(port)
        if not wait_for_exit(profile):
            raise AssertionError("Crust did not exit cleanly after manual close")
        time.sleep(2.0)
        if profile_procs(profile):
            raise AssertionError("Crust relaunched even though Relaunch was not clicked")

        launch(["about:blank"])
        wait_cdp(port)
        time.sleep(1.5)
        settings4, gpu4, gl4 = inspect_state(port)
        print("5. After manual close & reopen:", settings4, gpu4, gl4)
        assert_eq(settings4["prefValue"], False, "persisted OFF prefValue")
        assert_eq(settings4["toggleChecked"], False, "persisted OFF toggleChecked")
        for key in ("Canvas", "Compositing", "Rasterization", "Video Decode", "WebGL"):
            if key in gpu4 and "Software only" not in gpu4[key]:
                raise AssertionError(f"Expected {key} to stay Software only, got {gpu4[key]!r}")
        close_browser(port)
        wait_for_exit(profile)

        print("PASS: hardware acceleration on/off and Relaunch verified.")
    finally:
        stop_profile(profile)
        shutil.rmtree(profile, ignore_errors=True)


if __name__ == "__main__":
    main()
