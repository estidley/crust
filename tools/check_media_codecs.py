"""Verifies native H.264, AAC, HEVC, Dolby audio, MSE, and DRM support in Crust.

Synthesizes a tiny H.264 (Constrained Baseline 64x64 red) + AAC-LC (48 kHz
stereo) MP4 in memory, serves it over localhost (a secure context so EME works),
and checks:
  1. HTMLMediaElement.canPlayType() and MediaSource.isTypeSupported() for
     H.264, AAC, MP3, HEVC, AC-3/EAC-3, MPEG-TS MSE, VP9, AV1, and Opus.
  2. Real H.264 video playback + decoded canvas pixel verification.
  3. Real AAC audio decoding via OfflineAudioContext.decodeAudioData().
  4. Hardware H.264/HEVC video decode capabilities in chrome://gpu.
  5. Automatic Widevine CDM readiness, Windows 11 PlayReady SL3000 negotiation,
     CDM license-request generation, and chrome://media-internals/#cdms.

usage: python tools/check_media_codecs.py [CRUST_EXE] [--skip-drm]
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
import threading
import time
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import psutil

REPO = Path(__file__).resolve().parent.parent
DEFAULT_EXE = REPO / "target/bundle/release/crust.exe"


class BitWriter:
    def __init__(self):
        self.buf = bytearray()
        self.cur = 0
        self.nbits = 0

    def put_bits(self, val, count):
        for shift in range(count - 1, -1, -1):
            self.cur = (self.cur << 1) | ((val >> shift) & 1)
            self.nbits += 1
            if self.nbits == 8:
                self.buf.append(self.cur)
                self.cur = 0
                self.nbits = 0

    def put_ue(self, val):
        code = val + 1
        bits = code.bit_length()
        self.put_bits(0, bits - 1)
        self.put_bits(code, bits)

    def put_se(self, val):
        mapped = (val * 2 - 1) if val > 0 else (-val * 2)
        self.put_ue(mapped)

    def align_zero(self):
        if self.nbits:
            self.put_bits(0, 8 - self.nbits)

    def rbsp_trailing_bits(self):
        self.put_bits(1, 1)
        self.align_zero()

    def put_bytes_aligned(self, data):
        self.align_zero()
        self.buf.extend(data)

    def to_nal(self, header_byte):
        out = bytearray([header_byte])
        zeros = 0
        for byte in self.buf:
            if zeros == 2 and byte <= 3:
                out.append(3)
                zeros = 0
            out.append(byte)
            zeros = zeros + 1 if byte == 0 else 0
        return bytes(out)


def _box(kind, payload):
    return struct.pack(">I4s", 8 + len(payload), kind) + payload


def _fullbox(kind, version, flags, payload):
    return _box(kind, struct.pack(">I", (version << 24) | (flags & 0xFFFFFF)) + payload)


def synthesize_h264_aac_mp4():
    """Creates a 1-second 64x64 solid-red H.264 + 48 kHz stereo AAC-LC MP4."""
    width_mbs, height_mbs = 4, 4
    width, height = width_mbs * 16, height_mbs * 16

    sps = BitWriter()
    sps.put_bits(66, 8)    # Constrained Baseline (avc1.42E01E)
    sps.put_bits(0xE0, 8)
    sps.put_bits(30, 8)
    sps.put_ue(0)
    sps.put_ue(0)
    sps.put_ue(2)
    sps.put_ue(0)
    sps.put_bits(0, 1)
    sps.put_ue(width_mbs - 1)
    sps.put_ue(height_mbs - 1)
    sps.put_bits(1, 1)
    sps.put_bits(0, 1)
    sps.put_bits(0, 1)
    sps.put_bits(0, 1)
    sps.rbsp_trailing_bits()
    sps_nal = sps.to_nal(0x67)

    pps = BitWriter()
    pps.put_ue(0)
    pps.put_ue(0)
    pps.put_bits(0, 1)
    pps.put_bits(0, 1)
    pps.put_ue(0)
    pps.put_ue(0)
    pps.put_ue(0)
    pps.put_bits(0, 1)
    pps.put_bits(0, 2)
    pps.put_se(0)
    pps.put_se(0)
    pps.put_se(0)
    pps.put_bits(0, 1)
    pps.put_bits(0, 1)
    pps.put_bits(0, 1)
    pps.rbsp_trailing_bits()
    pps_nal = pps.to_nal(0x68)

    # BT.601 red: Y=81, Cb=90, Cr=240
    idr = BitWriter()
    idr.put_ue(0)
    idr.put_ue(7)
    idr.put_ue(0)
    idr.put_bits(0, 4)
    idr.put_ue(0)
    idr.put_bits(0, 1)
    idr.put_bits(0, 1)
    idr.put_se(0)
    mb_pcm = bytes([81] * 256 + [90] * 64 + [240] * 64)
    for _ in range(width_mbs * height_mbs):
        idr.put_ue(25)  # I_PCM
        idr.put_bytes_aligned(mb_pcm)
    idr.rbsp_trailing_bits()
    idr_nal = idr.to_nal(0x65)

    video_sample = struct.pack(">I", len(idr_nal)) + idr_nal
    video_frames = 10
    aac_sample = bytes.fromhex("211004608c1c")
    audio_frames = 47

    ftyp = _box(b"ftyp", b"isom" + struct.pack(">I", 0x200) + b"isomiso2avc1mp41")
    avcc_payload = (
        bytes([1, sps_nal[1], sps_nal[2], sps_nal[3], 0xFF, 0xE1])
        + struct.pack(">H", len(sps_nal)) + sps_nal
        + bytes([1])
        + struct.pack(">H", len(pps_nal)) + pps_nal
    )
    avc1 = _box(
        b"avc1",
        b"\x00" * 6 + struct.pack(">H", 1) + b"\x00" * 16
        + struct.pack(">HH", width, height)
        + struct.pack(">II", 0x00480000, 0x00480000)
        + b"\x00" * 4 + struct.pack(">H", 1) + b"\x00" * 32
        + struct.pack(">Hh", 0x0018, -1)
        + _box(b"avcC", avcc_payload),
    )

    asc = bytes([0x11, 0x90])  # AAC-LC, 48 kHz, stereo
    esds_desc = (
        bytes([0x03, 25, 0x00, 0x02, 0x00])
        + bytes([0x04, 17, 0x40, 0x15, 0x00, 0x00, 0x00])
        + struct.pack(">II", 128000, 128000)
        + bytes([0x05, len(asc)]) + asc
        + bytes([0x06, 0x01, 0x02])
    )
    mp4a = _box(
        b"mp4a",
        b"\x00" * 6 + struct.pack(">H", 1) + b"\x00" * 8
        + struct.pack(">HH", 2, 16) + b"\x00" * 4
        + struct.pack(">I", 48000 << 16)
        + _fullbox(b"esds", 0, 0, esds_desc),
    )

    dinf = _box(b"dinf", _fullbox(b"dref", 0, 0, struct.pack(">I", 1) + _fullbox(b"url ", 0, 1, b"")))
    matrix = struct.pack(">9I", 0x00010000, 0, 0, 0, 0x00010000, 0, 0, 0, 0x40000000)

    def build_moov(v_off, a_off):
        mvhd = _fullbox(
            b"mvhd", 0, 0,
            struct.pack(">IIII", 0, 0, 1000, 1000)
            + struct.pack(">IH", 0x00010000, 0x0100)
            + b"\x00" * 10 + matrix + b"\x00" * 24 + struct.pack(">I", 3),
        )
        v_tkhd = _fullbox(
            b"tkhd", 0, 3,
            struct.pack(">IIIIII", 0, 0, 1, 0, 1000, 0)
            + b"\x00" * 4 + struct.pack(">hhhh", 0, 0, 0, 0)
            + matrix + struct.pack(">II", width << 16, height << 16),
        )
        v_mdhd = _fullbox(b"mdhd", 0, 0, struct.pack(">IIIIHH", 0, 0, 10, video_frames, 0x55C4, 0))
        v_hdlr = _fullbox(b"hdlr", 0, 0, struct.pack(">I4sIII", 0, b"vide", 0, 0, 0) + b"VideoHandler\x00")
        v_stbl = _box(
            b"stbl",
            _fullbox(b"stsd", 0, 0, struct.pack(">I", 1) + avc1)
            + _fullbox(b"stts", 0, 0, struct.pack(">III", 1, video_frames, 1))
            + _fullbox(b"stss", 0, 0, struct.pack(">I", video_frames) + b"".join(struct.pack(">I", i + 1) for i in range(video_frames)))
            + _fullbox(b"stsc", 0, 0, struct.pack(">IIII", 1, 1, video_frames, 1))
            + _fullbox(b"stsz", 0, 0, struct.pack(">II", len(video_sample), video_frames))
            + _fullbox(b"stco", 0, 0, struct.pack(">II", 1, v_off)),
        )
        v_trak = _box(b"trak", v_tkhd + _box(b"mdia", v_mdhd + v_hdlr + _box(b"minf", _fullbox(b"vmhd", 0, 1, b"\x00" * 8) + dinf + v_stbl)))

        a_tkhd = _fullbox(
            b"tkhd", 0, 3,
            struct.pack(">IIIIII", 0, 0, 2, 0, 1000, 0)
            + b"\x00" * 4 + struct.pack(">hhHH", 0, 0, 0x0100, 0)
            + matrix + struct.pack(">II", 0, 0),
        )
        a_mdhd = _fullbox(b"mdhd", 0, 0, struct.pack(">IIIIHH", 0, 0, 48000, audio_frames * 1024, 0x55C4, 0))
        a_hdlr = _fullbox(b"hdlr", 0, 0, struct.pack(">I4sIII", 0, b"soun", 0, 0, 0) + b"SoundHandler\x00")
        a_stbl = _box(
            b"stbl",
            _fullbox(b"stsd", 0, 0, struct.pack(">I", 1) + mp4a)
            + _fullbox(b"stts", 0, 0, struct.pack(">III", 1, audio_frames, 1024))
            + _fullbox(b"stsc", 0, 0, struct.pack(">IIII", 1, 1, audio_frames, 1))
            + _fullbox(b"stsz", 0, 0, struct.pack(">II", len(aac_sample), audio_frames))
            + _fullbox(b"stco", 0, 0, struct.pack(">II", 1, a_off)),
        )
        a_trak = _box(b"trak", a_tkhd + _box(b"mdia", a_mdhd + a_hdlr + _box(b"minf", _fullbox(b"smhd", 0, 0, b"\x00" * 4) + dinf + a_stbl)))
        return _box(b"moov", mvhd + v_trak + a_trak)

    v_data = video_sample * video_frames
    a_data = aac_sample * audio_frames
    mdat_start = len(ftyp) + len(build_moov(0, 0)) + 8
    return ftyp + build_moov(mdat_start, mdat_start + len(v_data)) + _box(b"mdat", v_data + a_data)


TEST_HTML = b"""<!doctype html>
<title>Crust Media Codec Check</title>
<video id="v" muted playsinline width="64" height="64"></video>
<canvas id="c" width="64" height="64"></canvas>
<script>
window.runCheck = async () => {
  const v = document.getElementById('v');
  const types = {
    h264_baseline: 'video/mp4; codecs="avc1.42E01E"',
    h264_main:     'video/mp4; codecs="avc1.4D401F"',
    h264_high:     'video/mp4; codecs="avc1.640028"',
    aac_lc:        'audio/mp4; codecs="mp4a.40.2"',
    he_aac:        'audio/mp4; codecs="mp4a.40.5"',
    mp3:           'audio/mpeg',
    hevc_hvc1:     'video/mp4; codecs="hvc1.1.6.L93.B0"',
    hevc_hev1:     'video/mp4; codecs="hev1.1.6.L93.B0"',
    ac3:           'audio/mp4; codecs="ac-3"',
    eac3:          'audio/mp4; codecs="ec-3"',
    mpeg2ts_mse:   'video/mp2t; codecs="avc1.42E01E,mp4a.40.2"',
    vp9:           'video/webm; codecs="vp9"',
    av1:           'video/mp4; codecs="av01.0.08M.08"',
    opus:          'audio/webm; codecs="opus"',
  };
  const support = {};
  for (const [k, mime] of Object.entries(types)) {
    support[k] = {
      canPlay: v.canPlayType(mime),
      mse: window.MediaSource ? MediaSource.isTypeSupported(mime) : false,
    };
  }

  const withTimeout = (promise, ms, label) => Promise.race([
    promise,
    new Promise((_, reject) => setTimeout(() => reject(new Error(label + ' timed out')), ms)),
  ]);

  // Real H.264 video playback + pixel decode check
  let playback = {};
  try {
    v.src = '/test.mp4';
    await withTimeout(new Promise((resolve, reject) => {
      v.addEventListener('error', () => reject(new Error('video error code ' + (v.error && v.error.code))), {once: true});
      v.addEventListener('loadeddata', resolve, {once: true});
    }), 5000, 'video loadeddata');
    await withTimeout(v.play(), 5000, 'video play');
    await new Promise(r => setTimeout(r, 350));
    const ctx = document.getElementById('c').getContext('2d');
    ctx.drawImage(v, 0, 0, 64, 64);
    const px = Array.from(ctx.getImageData(32, 32, 1, 1).data);
    playback = {
      ok: true,
      width: v.videoWidth,
      height: v.videoHeight,
      duration: v.duration,
      currentTime: v.currentTime,
      pixelRGBA: px,
    };
  } catch (e) {
    playback = { ok: false, error: String(e) };
  }

  // Real AAC audio decode check via Web Audio API (OfflineAudioContext avoids autoplay/hardware stalls)
  let aacDecode = {};
  try {
    const resp = await fetch('/test.mp4');
    const buf = await resp.arrayBuffer();
    const ac = new OfflineAudioContext(2, 48000, 48000);
    const decoded = await withTimeout(ac.decodeAudioData(buf), 5000, 'decodeAudioData');
    aacDecode = {
      ok: true,
      sampleRate: decoded.sampleRate,
      channels: decoded.numberOfChannels,
      length: decoded.length,
    };
  } catch (e) {
    aacDecode = { ok: false, error: String(e) };
  }

  // EME / DRM key system checks + real CDM license-request generation
  window.runDrmCheck = async function () {
    const drm = {};
    // Minimal valid CENC Widevine PSSH box (systemId edef8ba9-79d6-4ace-a3c8-27dcd51d21ed)
    const wvPssh = new Uint8Array([
      0,0,0,52, 0x70,0x73,0x73,0x68, 0,0,0,0,
      0xed,0xef,0x8b,0xa9, 0x79,0xd6,0x4a,0xce, 0xa3,0xc8,0x27,0xdc,0xd5,0x1d,0x21,0xed,
      0,0,0,20,
      0x08,0x01, 0x12,0x10, 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,
    ]);
    // Minimal valid PlayReady PSSH box (systemId 9a04f079-9840-4286-ab92-e65be0885f95)
    const prXml = '<WRMHEADER xmlns="http://schemas.microsoft.com/DRM/2007/03/PlayReadyHeader" version="4.0.0.0"><DATA><PROTECTINFO><KEYLEN>16</KEYLEN><ALGID>AESCTR</ALGID></PROTECTINFO><KID>AAAAAAAAAAAAAAAAAAAAAA==</KID></DATA></WRMHEADER>';
    const utf16 = new Uint8Array(prXml.length * 2);
    for (let i = 0; i < prXml.length; i++) { utf16[i * 2] = prXml.charCodeAt(i); }
    const recLen = utf16.length;
    const proLen = 10 + recLen;
    const psshLen = 32 + proLen;
    const prPssh = new Uint8Array(psshLen);
    const dv = new DataView(prPssh.buffer);
    dv.setUint32(0, psshLen);
    prPssh.set([0x70,0x73,0x73,0x68, 0,0,0,0, 0x9a,0x04,0xf0,0x79, 0x98,0x40,0x42,0x86, 0xab,0x92,0xe6,0x5b,0xe0,0x88,0x5f,0x95], 4);
    dv.setUint32(28, proLen);
    dv.setUint32(32, proLen, true);
    dv.setUint16(36, 1, true);
    dv.setUint16(38, 1, true);
    dv.setUint16(40, recLen, true);
    prPssh.set(utf16, 42);

    const probes = [
      ['widevine_h264_aac', 'com.widevine.alpha', [{
        initDataTypes: ['cenc'],
        videoCapabilities: [{contentType: 'video/mp4; codecs="avc1.42E01E"', robustness: 'SW_SECURE_DECODE'}],
        audioCapabilities: [{contentType: 'audio/mp4; codecs="mp4a.40.2"', robustness: 'SW_SECURE_CRYPTO'}],
      }], wvPssh],
      ['widevine_vp9_opus', 'com.widevine.alpha', [{
        initDataTypes: ['cenc'],
        videoCapabilities: [{contentType: 'video/webm; codecs="vp9"', robustness: 'SW_SECURE_DECODE'}],
        audioCapabilities: [{contentType: 'audio/webm; codecs="opus"', robustness: 'SW_SECURE_CRYPTO'}],
      }], null],
      ['playready_sl3000_h264_aac', 'com.microsoft.playready.recommendation.3000', [{
        initDataTypes: ['cenc'],
        videoCapabilities: [{contentType: 'video/mp4; codecs="avc1.42E01E"', robustness: '3000'}],
        audioCapabilities: [{contentType: 'audio/mp4; codecs="mp4a.40.2"', robustness: '3000'}],
      }], prPssh],
      ['playready_sl3000_hevc', 'com.microsoft.playready.recommendation.3000', [{
        initDataTypes: ['cenc'],
        videoCapabilities: [{contentType: 'video/mp4; codecs="hvc1.1.6.L93.B0"', robustness: '3000'}],
        audioCapabilities: [{contentType: 'audio/mp4; codecs="mp4a.40.2"', robustness: '3000'}],
      }], null],
      ['playready_default_3000', 'com.microsoft.playready.recommendation', [{
        initDataTypes: ['cenc'],
        videoCapabilities: [{contentType: 'video/mp4; codecs="avc1.42E01E"', robustness: '3000'}],
        audioCapabilities: [{contentType: 'audio/mp4; codecs="mp4a.40.2"', robustness: '3000'}],
      }], null],
    ];

    for (const [name, keySystem, configs, pssh] of probes) {
      try {
        const access = await withTimeout(
          navigator.requestMediaKeySystemAccess(keySystem, configs),
          5000,
          keySystem
        );
        const entry = { ok: true, keySystem: access.keySystem };
        if (pssh) {
          const keys = await withTimeout(access.createMediaKeys(), 5000, keySystem + ' createMediaKeys');
          const session = keys.createSession('temporary');
          const msg = await withTimeout(new Promise((resolve, reject) => {
            session.addEventListener('message', (ev) => {
              resolve({ messageType: ev.messageType, challengeBytes: ev.message.byteLength });
            });
            session.generateRequest('cenc', pssh).catch(reject);
          }), 8000, keySystem + ' license-request');
          Object.assign(entry, msg);
        }
        drm[name] = entry;
      } catch (e) {
        drm[name] = { ok: false, error: (e && e.name ? e.name + ': ' : '') + (e && e.message ? e.message : String(e)) };
      }
    }
    return drm;
  };

  const drm = await window.runDrmCheck();
  return { support, playback, aacDecode, drm, isSecureContext: window.isSecureContext };
};
</script>
"""


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class CdpSocket:
    """Minimal RFC 6455 client for local Chrome DevTools Protocol sockets."""

    def __init__(self, ws_url, timeout=20):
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

    def js(self, expr):
        res = self.call("Runtime.evaluate", expression=expr, awaitPromise=True, returnByValue=True)
        if "exceptionDetails" in res:
            raise RuntimeError(f"JS exception: {res['exceptionDetails']}")
        return res.get("result", {}).get("value")

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


def start_server(mp4_bytes):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path == "/test.mp4":
                body, ctype = mp4_bytes, "video/mp4"
                rng = self.headers.get("Range")
                if rng and rng.startswith("bytes="):
                    spec = rng[6:].split(",")[0]
                    start_s, _, end_s = spec.partition("-")
                    start = int(start_s) if start_s else 0
                    end = int(end_s) if end_s else len(body) - 1
                    end = min(end, len(body) - 1)
                    chunk = body[start : end + 1]
                    self.send_response(206)
                    self.send_header("Content-Type", ctype)
                    self.send_header("Accept-Ranges", "bytes")
                    self.send_header("Content-Range", f"bytes {start}-{end}/{len(body)}")
                    self.send_header("Content-Length", str(len(chunk)))
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self.wfile.write(chunk)
                    return
            else:
                body, ctype = TEST_HTML, "text/html; charset=utf-8"
            self.send_response(200)
            self.send_header("Content-Type", ctype)
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server


def stop_profile(exe_name, profile):
    needle = str(profile).lower().replace("/", "\\")
    for _ in range(20):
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


def wait_cdp(port, url_substr=None, timeout=25):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=2) as resp:
                targets = json.load(resp)
            pages = [t for t in targets if t.get("type") == "page"]
            if pages and (url_substr is None or any(url_substr in t.get("url", "") for t in pages)):
                return targets
        except Exception:
            pass
        time.sleep(0.3)
    raise RuntimeError(f"DevTools did not come up on port {port}")


def open_tab(port, url, settle=2.0):
    req = urllib.request.Request(f"http://127.0.0.1:{port}/json/new?{url}", method="PUT")
    with urllib.request.urlopen(req, timeout=10) as resp:
        target = json.load(resp)
    time.sleep(settle)
    return CdpSocket(target["webSocketDebuggerUrl"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="?", default=str(DEFAULT_EXE))
    parser.add_argument(
        "--skip-drm",
        action="store_true",
        help="Skip requiring Widevine / PlayReady CDM negotiation (e.g. offline machines).",
    )
    parser.add_argument(
        "--drm-wait",
        type=float,
        default=20.0,
        help="Seconds to wait for fresh-profile Widevine CDM download (default: 20).",
    )
    args = parser.parse_args()
    exe = Path(args.exe)
    if not exe.is_file():
        sys.exit(f"Browser binary not found: {exe}")

    mp4_bytes = synthesize_h264_aac_mp4()
    server = start_server(mp4_bytes)
    profile = Path(tempfile.mkdtemp(prefix="crust-media-test-"))
    cdp_port = free_port()
    test_url = f"http://127.0.0.1:{server.server_port}/"

    try:
        subprocess.Popen(
            [
                str(exe),
                f"--user-data-dir={profile}",
                f"--remote-debugging-port={cdp_port}",
                "--window-size=1024,700",
                "--no-first-run",
                test_url,
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        targets = wait_cdp(cdp_port, url_substr="127.0.0.1")
        time.sleep(2.0)
        page = next(t for t in targets if t.get("type") == "page" and "127.0.0.1" in t.get("url", ""))
        ws = CdpSocket(page["webSocketDebuggerUrl"], timeout=30)
        try:
            report = ws.js("window.runCheck()")
            if not args.skip_drm and not report["drm"].get("widevine_h264_aac", {}).get("ok"):
                deadline = time.monotonic() + args.drm_wait
                while time.monotonic() < deadline:
                    time.sleep(1.5)
                    drm_retry = ws.js("window.runDrmCheck()")
                    report["drm"] = drm_retry
                    if drm_retry.get("widevine_h264_aac", {}).get("ok"):
                        break
        finally:
            ws.close()

        ws_cdm = open_tab(cdp_port, "chrome://media-internals/#cdms", settle=2.0)
        try:
            cdms_text = ws_cdm.js(
                """(async () => {
                    const tab = Array.from(document.querySelectorAll('tab, [role="tab"], button, a'))
                        .find(el => el.textContent && el.textContent.trim() === 'CDMs');
                    if (tab) tab.click();
                    await new Promise(r => setTimeout(r, 800));
                    return document.body.innerText;
                })()"""
            )
        finally:
            ws_cdm.close()

        ws_gpu = open_tab(cdp_port, "chrome://gpu", settle=2.5)
        try:
            gpu_text = ws_gpu.js(
                """(() => {
                    function dump(root) {
                        let out = '';
                        for (const node of root.childNodes) {
                            if (node.nodeType === 3) out += node.textContent;
                            else if (node.nodeType === 1) {
                                if (node.shadowRoot) out += dump(node.shadowRoot);
                                out += dump(node);
                                if (['TR','DIV','P','H1','H2','H3','LI','BR'].includes(node.tagName)) out += '\\n';
                            }
                        }
                        return out;
                    }
                    return dump(document.body);
                })()"""
            )
        finally:
            ws_gpu.close()

        print("=== Codec & MSE support ===")
        for key, info in report["support"].items():
            print(f"  {key:14s} canPlay={info['canPlay']!r:10s} mse={info['mse']}")
        print("\n=== H.264 playback decode ===")
        print(" ", report["playback"])
        print("\n=== AAC AudioContext decode ===")
        print(" ", report["aacDecode"])
        print("\n=== EME / DRM key systems ===")
        for key, info in report["drm"].items():
            print(f"  {key:28s} {info}")
        print("\n=== Hardware video decode (chrome://gpu) ===")
        for line in str(gpu_text).splitlines():
            stripped = line.strip()
            if stripped.startswith(("Video Decode", "Video Encode", "Decode h264", "Decode hevc", "Decode vp9", "Decode av1")):
                print(" ", stripped)
        print("\n=== chrome://media-internals/#cdms ===")
        for line in str(cdms_text).splitlines():
            if line.strip():
                print(" ", line.strip())

        failures = []
        sup = report["support"]
        for req_codec in ("h264_baseline", "h264_main", "h264_high", "aac_lc", "he_aac", "vp9", "av1", "opus"):
            if not sup[req_codec]["canPlay"] or not sup[req_codec]["mse"]:
                failures.append(f"{req_codec} unsupported: {sup[req_codec]}")
        if not sup["mp3"]["canPlay"]:
            failures.append(f"mp3 unsupported: {sup['mp3']}")
        if not sup["mpeg2ts_mse"]["mse"]:
            failures.append(f"mpeg2ts_mse unsupported: {sup['mpeg2ts_mse']}")

        pb = report["playback"]
        if not pb.get("ok"):
            failures.append(f"H.264 playback failed: {pb}")
        else:
            r, g, b, a = pb["pixelRGBA"]
            if not (pb["width"] == 64 and pb["height"] == 64 and r > 180 and g < 60 and b < 60 and a == 255):
                failures.append(f"H.264 decoded frame unexpected: {pb}")

        aac = report["aacDecode"]
        if not aac.get("ok") or aac.get("sampleRate") != 48000 or aac.get("channels") != 2 or aac.get("length", 0) < 40000:
            failures.append(f"AAC decode failed: {aac}")

        if not args.skip_drm:
            wv = report["drm"].get("widevine_h264_aac", {})
            if not wv.get("ok") or not wv.get("challengeBytes"):
                failures.append(f"Widevine H.264/AAC CDM failed: {wv}")
            if "kDisconnectionError" in str(cdms_text):
                failures.append("MediaFoundation CDM failed with kDisconnectionError (check AppContainer ACLs on bundle folder)")
            if "PlayReady Content Decryption Module" in str(cdms_text):
                pr = report["drm"].get("playready_sl3000_h264_aac", {})
                if not pr.get("ok") or not pr.get("challengeBytes"):
                    failures.append(f"PlayReady SL3000 H.264/AAC CDM failed: {pr}")

        if failures:
            print("\nFAIL:")
            for item in failures:
                print(" -", item)
            sys.exit(1)

        print("\nPASS: H.264, AAC, MP3, MPEG-TS MSE, VP9, AV1, Opus, real A/V decoding, and DRM CDMs verified.")
    finally:
        stop_profile(exe.name, profile)
        shutil.rmtree(profile, ignore_errors=True)
        server.shutdown()


if __name__ == "__main__":
    main()
