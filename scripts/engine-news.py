#!/usr/bin/env python3
"""Looks for newer versions of the engines, and puts them into their files in engines/.

Usage: scripts/engine-news.py <notes.md>     what is new, for the person who approves it
It changes the version, the image, the links and the list of NPU models, and nothing else. It stops
an engine whose licence or way of starting is another one: then somebody has to look first. The other
engines are still looked at.
Needs GH_TOKEN and gh, and Docker for the list of NPU models.
"""
import base64
import json
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

# Where each engine comes from: GitHub and ghcr.io have it under this name. A tag of the image is
# the version after this prefix.
ENGINES = {
    "halogen": {"repo": "peonist-ai/halogen-flash-server", "tag": ""},
    "llama": {"repo": "ggml-org/llama.cpp", "tag": "server-vulkan-v"},
}
KINDS = ("application/vnd.oci.image.index.v1+json", "application/vnd.docker.distribution.manifest.list.v2+json",
         "application/vnd.oci.image.manifest.v1+json", "application/vnd.docker.distribution.manifest.v2+json")
# What halOS relies on when it starts the container.
START = ("Entrypoint", "Cmd", "User", "WorkingDir", "Volumes", "ExposedPorts")


def number(version):
    return tuple(int(n) for n in version.split("."))


def registry(repo):
    with urllib.request.urlopen(f"https://ghcr.io/token?scope=repository:{repo}:pull") as r:
        token = json.load(r)["token"]

    def get(path, more=False):
        # Not a header for all requests: the files are at another address, which must not get the token.
        asked = urllib.request.Request(f"https://ghcr.io/v2/{repo}/{path}", headers={"Accept": ", ".join(KINDS)})
        asked.add_unredirected_header("Authorization", f"Bearer {token}")
        with urllib.request.urlopen(asked) as r:
            found = r.headers.get("Docker-Content-Digest"), json.load(r)
            # Long lists come in pages.
            rest = re.match(rf'</v2/{repo}/([^>]+)>; rel="next"', r.headers.get("Link") or "")
            return (*found, rest and rest[1]) if more else found
    return get


def newest(get, prefix):
    tags, page = [], "tags/list?n=1000"
    while page:
        _, found, page = get(page, more=True)
        tags += found["tags"]
    pattern = re.escape(prefix) + r"(\d+\.\d+\.\d+)"
    return max((m[1] for t in tags if (m := re.fullmatch(pattern, t))), key=number)


def start(get, name):
    manifest = get(f"manifests/{name}")[1]
    if "manifests" in manifest:
        ours = [m for m in manifest["manifests"] if m.get("platform", {}).get("architecture") == "amd64"]
        manifest = get(f"manifests/{ours[0]['digest']}")[1]
    config = get(f"blobs/{manifest['config']['digest']}")[1].get("config", {})
    return starting(config)


def starting(config):
    """What an image says about how its container starts."""
    found = {k: config.get(k) or None for k in START}
    # "/" is where a container works when its image names no folder, so naming it changes nothing.
    if found["WorkingDir"] == "/":
        found["WorkingDir"] = None
    return found


def github(repo, path):
    return json.loads(subprocess.run(["gh", "api", f"repos/{repo}/{path}"], capture_output=True, check=True).stdout)


def text(repo, file, commit):
    return base64.b64decode(github(repo, f"contents/{file}?ref={commit}")["content"]).decode()


def changes(log, old, new):
    """The parts of the changelog after the old version, up to the new one."""
    parts = re.split(r"^## (\d+\.\d+\.\d+).*$", log, flags=re.M)
    return "\n".join(f"### {v}\n\n{t.strip()}\n" for v, t in zip(parts[1::2], parts[2::2], strict=True)
                     if number(old) < number(v) <= number(new))


class Look(Exception):
    """Somebody has to look before this version can be offered."""


def architectures(source):
    """The types of GGUF model that llama.cpp loads, from its src/llama-arch.cpp."""
    table = re.search(r"LLM_ARCH_NAMES = \{(.*?)\n\};", source, re.S)
    names = re.findall(r'\{\s*LLM_ARCH_\w+,\s*"([^"]+)"', table[1] if table else "")
    # "clip" is a stand-in for the files that read images, which aren't models by themselves.
    return sorted(set(names) - {"clip", "(unknown)"})


def look(name):
    """Puts a newer version into the engine's file, and returns what to say about it."""
    file = Path(f"engines/{name}.json")
    engine = json.loads(file.read_text())
    title, repo, prefix = engine["name"], ENGINES[name]["repo"], ENGINES[name]["tag"]
    old, was = engine["version"], engine["image"].split("@")[1]
    get = registry(repo)
    new = newest(get, prefix)
    if number(new) <= number(old):
        print(f"{title} {old} is the newest.")
        return None
    digest = get(f"manifests/{prefix}{new}")[0]
    if not re.fullmatch("sha256:[0-9a-f]{64}", digest or ""):
        raise Look(f"The registry gives no digest for {title} {new}.")
    # What the links name: a commit, or the version's own tag.
    before = re.search("/blob/([^/]+)/", engine["licence_url"])[1]
    commit = github(repo, f"commits/v{new}")["sha"]
    after = commit if re.fullmatch("[0-9a-f]{40}", before) else f"v{new}"

    licence = "LICENSE.md" if engine["licence_url"].endswith(".md") else "LICENSE"
    then, now = text(repo, licence, before), text(repo, licence, commit)
    # A new year in the copyright line is no new licence.
    if re.sub(r"\d{4}", "", then) != re.sub(r"\d{4}", "", now):
        raise Look(f"{title} {new} has another licence than {old}. Read it before halOS offers this version.")
    if (a := start(get, was)) != (b := start(get, digest)):
        raise Look(f"{title} {new} starts in another way than {old}. Check that halOS can still run it.\n{a}\n{b}")

    if engine.get("gguf"):
        # Said anew for each version, so that halOS can tell which models it can't load yet.
        types = architectures(text(repo, "src/llama-arch.cpp", commit))
        if not {"llama", "qwen2"} <= set(types):
            raise Look(f"The model types of {title} {new} can't be read from its source. Check scripts/engine-news.py.")
        engine["gguf"]["architectures"] = types
    engine["version"], engine["image"] = new, f"ghcr.io/{repo}@{digest}"
    for link in ("licence_url", "docs_url", "notes_url"):
        engine[link] = engine[link].replace(before, after)
    file.write_text(json.dumps(engine, indent=2, ensure_ascii=False) + "\n")

    if engine.get("npu"):
        models = subprocess.run(["docker", "run", "--rm", "--network=none", "--entrypoint", "cat", engine["image"],
                                 "/opt/halogen/npu/models.txt"], capture_output=True, check=True).stdout
        Path("/tmp/models.txt").write_bytes(models)
        subprocess.run([sys.executable, Path(__file__).with_name("halogen-npu.py"), "/tmp/models.txt"], check=True)

    print(f"{title} {new} is newer than {old}.")
    if "CHANGELOG" in engine["notes_url"]:
        what = changes(text(repo, "CHANGELOG.md", commit), old, new)
    else:
        what = f"[What changed]({engine['notes_url']})"
    return f"## New since {title} {old}\n\nThe licence and the way it starts are the same.\n\n{what}\n"


def main(notes):
    said, problems = [], []
    for name in ENGINES:
        try:
            said.append(look(name))
        except Look as e:
            problems.append(str(e))
    said = [s for s in said if s]
    Path(notes).write_text("\n".join(said + [f"**Not offered:** {p}" for p in problems]))
    for p in problems:
        print(f"::warning::{p}")
    # With nothing else to offer, fail, so that somebody hears of it.
    if problems and not said:
        sys.exit("\n".join(problems))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
