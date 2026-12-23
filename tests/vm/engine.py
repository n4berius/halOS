"""Writes a tiny test engine: a small web server that repeats its settings, with a tiny model.

It goes through everything Halogen does except the GPU: the container download, the model
download with its hashes, settings, the API port. Usage: engine.py <file>
"""
import hashlib, json, sys, urllib.request

REPO = "hf-internal-testing/tiny-random-gpt2"


def get(url):
    return urllib.request.urlopen(url, timeout=60).read()


revision = json.loads(get(f"https://huggingface.co/api/models/{REPO}"))["sha"]
base = f"https://huggingface.co/{REPO}/resolve/{revision}"
files = [{"path": p, "sha256": hashlib.sha256(get(f"{base}/{p}")).hexdigest()} for p in ("config.json", "vocab.json")]
engine = {
    "id": "whoami", "name": "Test engine", "about": "Repeats what it is given.", "version": "1.11.0",
    "image": "docker.io/traefik/whoami@sha256:200689790a0a0ea48ca45992e0450bc26ccab5307375b41c84dfc4f2475937ab",
    "port": 8080, "health": {"path": "/health", "timeout_s": 60}, "api_key_env": "TEST_KEY",
    "command": ["--port", "8080"], "writable": ["/tmp"], "model_required": True,
    "settings": [{"env": "WHOAMI_NAME", "label": "Name", "help": "Shown in answers.", "type": "choice",
                  "choices": ["one", "two"]}],
    "models": [{"id": "tiny", "name": "Tiny", "about": "", "min_memory_gib": 1, "download_gib": 1, "repo": REPO,
                "revision": revision, "env": {"TEST_MODEL": "{dir}/config.json"}, "files": files}],
}
with open(sys.argv[1], "w") as f:
    json.dump(engine, f, indent=2)
