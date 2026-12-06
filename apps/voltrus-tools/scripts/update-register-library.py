#!/usr/bin/env python3
"""Refresh the register library snapshot bundled with Voltrus Tools from voltrus.id.

Usage: scripts/update-register-library.py [site]   (default https://voltrus.id)
Writes crates/vt-app-core/data/register-library.json: the index and every map it lists.
"""
import json
import pathlib
import sys
import urllib.request

site = (sys.argv[1] if len(sys.argv) > 1 else "https://voltrus.id").rstrip("/")
out = pathlib.Path(__file__).resolve().parent.parent / "crates/vt-app-core/data/register-library.json"


def get(path):
    request = urllib.request.Request(site + path, headers={"User-Agent": "VoltrusTools-snapshot"})
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


index = get("/registers/library.json")
if index.get("format") != "voltrus-register-library":
    sys.exit("not a register library index")
maps = {device["id"]: get(device["map"]) for device in index["devices"]}
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(json.dumps({"index": index, "maps": maps}, separators=(",", ":"), ensure_ascii=False) + "\n")
print(f"{len(maps)} maps, {out.stat().st_size // 1024} KiB -> {out}")
