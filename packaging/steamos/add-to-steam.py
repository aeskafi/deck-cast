#!/usr/bin/env python3
"""
Safely adds DeckCast as a Non-Steam Game shortcut in SteamOS Gaming Mode
by appending an entry to ~/.local/share/Steam/userdata/<id>/config/shortcuts.vdf.
Creates a timestamped backup before writing; 100% user-space under /home/deck/.
"""
import glob
import os
import shutil
import struct
import sys
import time
import zlib


def make_appid(exe: str, appname: str) -> int:
    crc = zlib.crc32((exe + appname).encode("utf-8")) & 0xFFFFFFFF
    return (crc | 0x80000000) & 0xFFFFFFFF


def encode_string(key: str, val: str) -> bytes:
    return b"\x01" + key.encode("utf-8") + b"\x00" + val.encode("utf-8") + b"\x00"


def encode_u32(key: str, val: int) -> bytes:
    return b"\x02" + key.encode("utf-8") + b"\x00" + struct.pack("<I", val & 0xFFFFFFFF)


def build_shortcut_entry(index: int, exe_path: str, icon_path: str) -> bytes:
    app_name = "DeckCast"
    quoted_exe = f'"{exe_path}"'
    start_dir = f'"{os.path.dirname(exe_path)}"'
    appid = make_appid(quoted_exe, app_name)

    body = b""
    body += encode_u32("appid", appid)
    body += encode_string("AppName", app_name)
    body += encode_string("Exe", quoted_exe)
    body += encode_string("StartDir", start_dir)
    body += encode_string("icon", icon_path if os.path.exists(icon_path) else "")
    body += encode_string("ShortcutPath", "")
    body += encode_string("LaunchOptions", "--mode host")
    body += encode_u32("IsHidden", 0)
    body += encode_u32("AllowDesktopConfig", 1)
    body += encode_u32("AllowOverlay", 1)
    body += encode_u32("OpenVR", 0)
    body += encode_u32("Devkit", 0)
    body += encode_string("DevkitGameID", "")
    body += encode_u32("LastPlayTime", 0)
    body += b"\x00tags\x00\x08"  # empty tags sub-object
    body += b"\x08"  # end entry
    return b"\x00" + str(index).encode("utf-8") + b"\x00" + body


def main() -> int:
    if len(sys.argv) < 2:
        print("Usage: add-to-steam.py <path-to-DeckCast.AppImage> [icon.svg]")
        return 1

    exe_path = os.path.abspath(sys.argv[1])
    icon_path = os.path.abspath(sys.argv[2]) if len(sys.argv) >= 3 else ""

    userdata_dirs = glob.glob(os.path.expanduser("~/.local/share/Steam/userdata/*"))
    userdata_dirs = [d for d in userdata_dirs if os.path.basename(d).isdigit() and os.path.basename(d) != "0"]
    if not userdata_dirs:
        print("No Steam userdata directory found under ~/.local/share/Steam/userdata/.")
        print("You can add DeckCast manually in Desktop Mode: Steam -> Games -> Add a Non-Steam Game -> Browse -> DeckCast.AppImage")
        return 0

    for udir in userdata_dirs:
        cfg_dir = os.path.join(udir, "config")
        os.makedirs(cfg_dir, exist_ok=True)
        vdf_path = os.path.join(cfg_dir, "shortcuts.vdf")

        if os.path.exists(vdf_path):
            with open(vdf_path, "rb") as f:
                raw = f.read()
            if b"DeckCast" in raw:
                print(f"DeckCast already registered in {vdf_path}")
                continue
            backup = f"{vdf_path}.bak.{int(time.time())}"
            shutil.copy2(vdf_path, backup)
            # Binary VDF ends with two 0x08 terminators (end of shortcuts map + end of root)
            if raw.endswith(b"\x08\x08"):
                # Count rough existing entries by occurrences of AppName
                next_idx = raw.count(b"\x01AppName\x00") + raw.count(b"\x01appname\x00")
                updated = raw[:-2] + build_shortcut_entry(next_idx, exe_path, icon_path) + b"\x08\x08"
            else:
                print(f"Skipping {vdf_path}: unexpected VDF tail format; add manually via Steam UI.")
                continue
        else:
            updated = b"\x00shortcuts\x00" + build_shortcut_entry(0, exe_path, icon_path) + b"\x08\x08"

        with open(vdf_path, "wb") as f:
            f.write(updated)
        print(f"Added DeckCast to {vdf_path}")

    return 0


if __name__ == "__main__":
    sys.exit(main())
