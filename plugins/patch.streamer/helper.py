"""Patch Streamer helper: saved secrets and a level meter.

Runs only while the popup needs it; every mode is a short-lived process the
widget starts and stops. User input never reaches a shell.
"""

import json
import os
from pathlib import Path
import re
import signal
import struct
import subprocess
import sys

STATE = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state") / "patch-streamer"
SECRETS = STATE / "secrets.json"
LEGACY_KEY = STATE / "rtmp-key"
SECRET_FIELDS = ("rtmpKey", "srtPassphrase", "icecastPassword")
MAX_SECRET = 1024


def write_private(path, data):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    try:
        os.write(fd, data.encode("utf-8"))
    finally:
        os.close(fd)
    os.chmod(tmp, 0o600)
    os.replace(tmp, path)


def read_private(path):
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    except OSError:
        return None
    with os.fdopen(fd) as f:
        return f.read(64 * 1024)


def secrets_load():
    data = {}
    raw = read_private(SECRETS)
    if raw:
        try:
            data = json.loads(raw)
        except ValueError:
            data = {}
    if not isinstance(data, dict):
        data = {}
    if not data.get("rtmpKey"):
        legacy = (read_private(LEGACY_KEY) or "").strip()
        if legacy:
            data["rtmpKey"] = legacy
    out = {k: str(data.get(k, ""))[:MAX_SECRET] for k in SECRET_FIELDS}
    print(json.dumps(out))


def secrets_save():
    incoming = json.loads(os.environ.get("PATCH_STREAMER_SECRETS", "{}"))
    out = {k: str(incoming.get(k, ""))[:MAX_SECRET] for k in SECRET_FIELDS}
    write_private(SECRETS, json.dumps(out))
    if LEGACY_KEY.exists():
        LEGACY_KEY.unlink()


# ---- level meter -------------------------------------------------------

DEVICE_NAME = re.compile(r"^[A-Za-z0-9_.:-]{1,200}$")


def meter(source):
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    if not source.startswith("device:") or not DEVICE_NAME.match(source[7:]):
        print("none", flush=True)
        return
    rate, block = 8000, 800  # ten readings a second
    proc = subprocess.Popen(
        ["parec", "--device", source[7:], "--raw", "--format=s16le", "--channels=1",
         f"--rate={rate}", "--latency-msec=100", "--client-name=Patch Streamer meter"],
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        while chunk := proc.stdout.read(block * 2):
            n = len(chunk) // 2
            peak = max((abs(v) for v in struct.unpack(f"<{n}h", chunk[:n * 2])), default=0)
            print(f"{peak / 32768:.4f}", flush=True)
    finally:
        proc.kill()


if __name__ == "__main__":
    try:
        mode, *rest = sys.argv[1:]
        if mode == "secrets-load":
            secrets_load()
        elif mode == "secrets-save":
            secrets_save()
        elif mode == "meter" and len(rest) == 1:
            meter(rest[0])
        else:
            raise ValueError("usage: helper.py secrets-load|secrets-save|meter <source>")
    except (OSError, ValueError) as error:
        sys.exit(str(error))
