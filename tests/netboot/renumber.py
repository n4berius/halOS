#!/usr/bin/env python3
"""Copies an image in an OCI folder under another version number. The layers are only linked.
Usage: renumber.py <folder> <tag> <version> <new folder>"""
import hashlib
import json
import os
import shutil
import sys
from pathlib import Path

source, tag, version, target = Path(sys.argv[1]), sys.argv[2], sys.argv[3], Path(sys.argv[4])
shutil.rmtree(target, ignore_errors=True)
shutil.copytree(source, target, copy_function=os.link)
blobs = target / "blobs/sha256"


def change(entry, edit):
    data = json.loads((blobs / entry["digest"].removeprefix("sha256:")).read_text())
    edit(data)
    raw = json.dumps(data, separators=(",", ":")).encode()
    name = hashlib.sha256(raw).hexdigest()
    (blobs / name).write_bytes(raw)
    entry.update(digest=f"sha256:{name}", size=len(raw))


def number(config):
    config["config"]["Labels"]["org.opencontainers.image.version"] = version


def manifest(m):
    change(m["config"], number)
    if "org.opencontainers.image.version" in m.get("annotations", {}):
        m["annotations"]["org.opencontainers.image.version"] = version


index = json.loads((target / "index.json").read_text())
entry = next(e for e in index["manifests"] if e.get("annotations", {}).get("org.opencontainers.image.ref.name") == tag)
change(entry, manifest)
index["manifests"] = [entry]
(target / "index.json").unlink()
(target / "index.json").write_text(json.dumps(index))
