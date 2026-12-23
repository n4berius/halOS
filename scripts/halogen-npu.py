#!/usr/bin/env python3
"""Puts the NPU models of a Halogen container into engines/halogen.json.

Usage: scripts/halogen-npu.py <models.txt from the container, see .github/workflows/halogen-record.yml>
Names and descriptions of models already in the file are kept; new ones get plain ones.
"""
import json, sys

FILE = "engines/halogen.json"
ABOUT = {
    "decision": "Answers questions that have a fixed set of options.",
    "embedding": "Turns text into numbers for search.",
    "score": "Sorts search results by how well they fit.",
    "classify": "Says whether a text is safe.",
    "generate": "Summaries and other short jobs.",
    "image": "Makes pictures from a description.",
    "transcribe": "Turns speech into text.",
    "guard": "Watches replies for unsafe text while they are written.",
    "speak": "Reads text aloud.",
}

engine = json.load(open(FILE))
old = {m["id"]: m for m in engine.get("npu", {}).get("models", [])}
models, sizes = {}, {}
for line in open(sys.argv[1]):
    part = line.split()
    if part[:1] == ["model"]:
        key = dict(p.split("=", 1) for p in part[2:])
        if "repo" not in key or "revision" not in key:
            continue
        needs = [key[k] for k in ("devices", "vis", "aud") if key.get(k, part[1]) != part[1]]
        models[part[1]] = {
            "id": part[1], "name": old.get(part[1], {}).get("name", key["source"].split("/")[1].split("@")[0]),
            "about": old.get(part[1], {}).get("about", ABOUT.get(key["task"], key["task"])),
            "min_memory_gib": 1, "download_gib": 0, "repo": key["repo"], "revision": key["revision"],
            **({"needs": needs} if needs else {}), "files": [],
        }
    elif part[:1] == ["file"] and part[1] in models:
        models[part[1]]["files"].append({"path": part[2], "sha256": part[4]})
        sizes[part[1]] = sizes.get(part[1], 0) + int(part[3])
# Some are only the NPU's programs, for weights the user brings. Those can't be offered to download.
models = {i: m for i, m in models.items() if any(f["path"].endswith(".hnpw") for f in m["files"])}
for i, m in models.items():
    m["download_gib"] = max(1, round(sizes[i] / 2**30))
engine["npu"] = {
    "about": "Runs small helper models on the NPU while the main model runs on the GPU.",
    "devices": ["/dev/accel/accel0"],
    "models_env": "HALOGEN_NPU_MODELS",
    "suggested": ["decider-0.8b", "qwen3-embedding-0.6b", "qwen3-reranker-0.6b", "qwen3guard-gen-0.6b", "qwen3.5-2b"],
    "hold_fabric_clock": True,
    "models": list(models.values()),
}
with open(FILE, "w") as f:
    json.dump(engine, f, indent=2, ensure_ascii=False)
    f.write("\n")
for m in models.values():
    print(m["id"], m["name"], m["download_gib"], "GiB", len(m["files"]), "files", m.get("needs", ""))
