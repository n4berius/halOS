#!/usr/bin/env python3
"""Looks for a newer Halogen, and puts it into engines/halogen.json.

Usage: scripts/engine-news.py <notes.md>     what is new, for the person who approves it
It changes the version, the image, the links and the list of NPU models, and nothing else. It stops
if the licence or the way the container starts is another one: then somebody has to look first.
Needs GH_TOKEN and gh, and Docker for the list of NPU models.
"""
import base64
import json
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

FILE = Path("engines/halogen.json")
REPO = "peonist-ai/halogen-flash-server"
KINDS = ("application/vnd.oci.image.index.v1+json", "application/vnd.docker.distribution.manifest.list.v2+json",
         "application/vnd.oci.image.manifest.v1+json", "application/vnd.docker.distribution.manifest.v2+json")
# What halOS relies on when it starts the container.
START = ("Entrypoint", "Cmd", "User", "WorkingDir", "Volumes", "ExposedPorts")


def number(version):
    return tuple(int(n) for n in version.split("."))


def registry():
    with urllib.request.urlopen(f"https://ghcr.io/token?scope=repository:{REPO}:pull") as r:
        token = json.load(r)["token"]

    def get(path):
        # Not a header for all requests: the files are at another address, which must not get the token.
        asked = urllib.request.Request(f"https://ghcr.io/v2/{REPO}/{path}", headers={"Accept": ", ".join(KINDS)})
        asked.add_unredirected_header("Authorization", f"Bearer {token}")
        with urllib.request.urlopen(asked) as r:
            return r.headers.get("Docker-Content-Digest"), json.load(r)
    return get


def newest(get):
    tags = get("tags/list?n=10000")[1]["tags"]
    return max((t for t in tags if re.fullmatch(r"\d+\.\d+\.\d+", t)), key=number)


def start(get, name):
    manifest = get(f"manifests/{name}")[1]
    if "manifests" in manifest:
        ours = [m for m in manifest["manifests"] if m.get("platform", {}).get("architecture") == "amd64"]
        manifest = get(f"manifests/{ours[0]['digest']}")[1]
    config = get(f"blobs/{manifest['config']['digest']}")[1].get("config", {})
    return {k: config.get(k) or None for k in START}


def github(path):
    return json.loads(subprocess.run(["gh", "api", f"repos/{REPO}/{path}"], capture_output=True, check=True).stdout)


def text(file, commit):
    return base64.b64decode(github(f"contents/{file}?ref={commit}")["content"]).decode()


def changes(log, old, new):
    """The parts of the changelog after the old version, up to the new one."""
    parts = re.split(r"^## (\d+\.\d+\.\d+).*$", log, flags=re.M)
    return "\n".join(f"### {v}\n\n{t.strip()}\n" for v, t in zip(parts[1::2], parts[2::2], strict=True)
                     if number(old) < number(v) <= number(new))


def main(notes):
    engine = json.loads(FILE.read_text())
    old, was = engine["version"], engine["image"].split("@")[1]
    get = registry()
    new = newest(get)
    if number(new) <= number(old):
        print(f"Halogen {old} is the newest.")
        return
    digest = get(f"manifests/{new}")[0]
    if not re.fullmatch("sha256:[0-9a-f]{64}", digest or ""):
        sys.exit(f"The registry gives no digest for {new}.")
    before = re.search("/blob/([0-9a-f]{40})/", engine["licence_url"])[1]
    commit = github(f"commits/v{new}")["sha"]

    if text("LICENSE.md", before) != text("LICENSE.md", commit):
        sys.exit(f"Halogen {new} has another licence than {old}. Read it before halOS offers this version.")
    if (a := start(get, was)) != (b := start(get, digest)):
        sys.exit(f"Halogen {new} starts in another way than {old}. Check that halOS can still run it.\n{a}\n{b}")

    engine["version"], engine["image"] = new, f"ghcr.io/{REPO}@{digest}"
    for link in ("licence_url", "docs_url", "notes_url"):
        engine[link] = engine[link].replace(before, commit)
    FILE.write_text(json.dumps(engine, indent=2, ensure_ascii=False) + "\n")

    models = subprocess.run(["docker", "run", "--rm", "--network=none", "--entrypoint", "cat", engine["image"],
                             "/opt/halogen/npu/models.txt"], capture_output=True, check=True).stdout
    Path("/tmp/models.txt").write_bytes(models)
    subprocess.run([sys.executable, Path(__file__).with_name("halogen-npu.py"), "/tmp/models.txt"], check=True)

    Path(notes).write_text(f"## New since Halogen {old}\n\nThe licence and the way it starts are the same.\n\n"
                           + changes(text("CHANGELOG.md", commit), old, new))
    print(f"Halogen {new} is newer than {old}.")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
