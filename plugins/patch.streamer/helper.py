"""Patch Streamer helper: saved secrets, a level meter, and STREAM's look
(the installed Omarchy themes, a theme's pictures, the theme Patch windows
wear on STREAM).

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
SECRET_FIELDS = ("rtmpKey", "twitchKey", "srtPassphrase", "icecastPassword")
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


# ---- STREAM's look -----------------------------------------------------

HOME = Path.home()
CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or HOME / ".config")
STOCK_THEMES = Path(os.environ.get("OMARCHY_PATH") or "/usr/share/omarchy") / "themes"
OWN_THEMES = CONFIG / "omarchy/themes"
STREAM_THEME = CONFIG / "omarchy-patch/stream-theme.toml"
THEME_NAME = re.compile(r"^[A-Za-z0-9_][A-Za-z0-9_.-]{0,63}$")
PICTURE = {".png", ".jpg", ".jpeg", ".webp"}
MAX_PICTURES = 500


def theme_names():
    names = set()
    for root in (OWN_THEMES, STOCK_THEMES):
        try:
            for d in root.iterdir():
                if THEME_NAME.match(d.name) and (d / "colors.toml").is_file():
                    names.add(d.name)
        except OSError:
            pass
    return sorted(names)


def current_theme():
    try:
        name = (Path(os.environ.get("XDG_STATE_HOME") or HOME / ".local/state")
                / "omarchy/current/theme.name").read_text().strip()
    except OSError:
        return ""
    return name if THEME_NAME.match(name) else ""


def themes():
    """The installed themes, the desktop's, and the one chosen for STREAM."""
    chosen = ""
    try:
        m = re.search(r'^theme\s*=\s*"([^"]*)"', STREAM_THEME.read_text(), re.M)
        chosen = m.group(1) if m and THEME_NAME.match(m.group(1)) else ""
    except OSError:
        pass
    print(json.dumps({"themes": theme_names(), "desktop": current_theme(), "stream": chosen}))


def theme_pictures(name):
    if not THEME_NAME.match(name):
        return []
    dirs = [OWN_THEMES / name / "backgrounds", STOCK_THEMES / name / "backgrounds",
            CONFIG / "omarchy/backgrounds" / name]
    return [p for d in dirs for p in folder_pictures(d)]


def folder_pictures(folder):
    try:
        found = sorted(p for p in Path(folder).iterdir()
                       if p.suffix.lower() in PICTURE and p.is_file())
    except OSError:
        return []
    return [str(p) for p in found[:MAX_PICTURES]]


def pictures(kind, value):
    """Pictures for STREAM's background: a theme's, a folder's, or one file."""
    if kind == "theme":
        out = theme_pictures(value or current_theme())
    elif kind == "path":
        path = Path(os.path.expanduser(value))
        if path.is_dir():
            out = folder_pictures(path)
        elif path.is_file() and path.suffix.lower() in PICTURE:
            out = [str(path)]
        else:
            out = []
    else:
        raise ValueError("pictures: theme <name>|path <file-or-folder>")
    print(json.dumps(out))


def stream_theme(name):
    """Choose the theme Patch windows wear on STREAM ("" = the desktop's)."""
    if name and name not in theme_names():
        raise ValueError(f"no installed theme called {name}")
    STREAM_THEME.parent.mkdir(parents=True, exist_ok=True)
    tmp = STREAM_THEME.with_name(STREAM_THEME.name + ".tmp")
    tmp.write_text(f'theme = "{name}"\n' if name else "")
    os.replace(tmp, STREAM_THEME)


if __name__ == "__main__":
    try:
        mode, *rest = sys.argv[1:]
        if mode == "secrets-load":
            secrets_load()
        elif mode == "secrets-save":
            secrets_save()
        elif mode == "meter" and len(rest) == 1:
            meter(rest[0])
        elif mode == "themes":
            themes()
        elif mode == "pictures" and len(rest) == 2:
            pictures(*rest)
        elif mode == "stream-theme" and len(rest) == 1:
            stream_theme(rest[0])
        else:
            raise ValueError("usage: helper.py secrets-load|secrets-save|meter <source>|themes"
                             "|pictures theme|path <value>|stream-theme <name>")
    except (OSError, ValueError) as error:
        sys.exit(str(error))
