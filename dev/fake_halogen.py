#!/usr/bin/env python3
"""A stand-in for the Halogen engine (halogen-flash-server), without a GPU.

It reads the HALOGEN_* settings from its environment and the models folder as the container would
see it, refuses what the real start script (deploy/entrypoint.sh) refuses, with its words and exit
codes, then answers the engine's API with made-up text. dev/podman starts it; by hand:

  FAKE_MOUNTS='{"/models": "/tmp/models"}' HALOGEN_CHECKPOINT=/models/qwen38-27b-ht4.hgn dev/fake_halogen.py

Its own settings, passed on by dev/podman from the environment podman was called in:
  FAKE_LOAD_S=6         seconds until the model counts as loaded; /health answers 503 until then
  FAKE_LOAD_REFUSE=1    don't listen while loading, as the real image does (its API starts after the
                        engine is up, so clients see a refused connection and no 503)
  FAKE_TPS=N            tokens a second while writing (default: about the model's published speed)
  FAKE_WORSE=FILE       while this file exists, write at a quarter of the speed and answer wrongly
  FAKE_MEM_GIB=128      the machine's memory (default: HALOS_FAKE_HARDWARE, else 128)
  FAKE_CRASH_S=N[:how]  stop N seconds after start; how is an exit code or "oom" (default 1)
Set by dev/podman: FAKE_MOUNTS (JSON, container path to host path), FAKE_LISTEN ("ip:port,..."),
FAKE_IMAGE_TAG (the version it says it is).
"""
import struct
import base64
import hashlib
import json
import math
import os
import random
import re
import select
import signal
import socket
import sys
import threading
import time
import uuid
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ENV = os.environ
GIB = 1 << 30
START = time.time()
MOUNTS = json.loads(ENV.get("FAKE_MOUNTS") or "{}")
TAG = ENV.get("FAKE_IMAGE_TAG") or "0.24.1"
VERSION = m.group(0) if (m := re.match(r"\d+\.\d+\.\d+", TAG)) else "0.24.1"


def say(*lines, err=False):
    f = sys.stderr if err else sys.stdout
    f.write("\n".join(lines) + "\n")
    f.flush()


def die(code, *lines):
    say(*lines, err=True)
    sys.exit(code)


def host(path):
    """The host path behind a container path: the longest mount that holds it."""
    path = os.path.normpath(path)
    for dst in sorted(MOUNTS, key=len, reverse=True):
        d = os.path.normpath(dst)
        if path == d or path.startswith(d.rstrip("/") + "/"):
            return os.path.normpath(MOUNTS[dst] + "/" + path[len(d):])
    return "/nonexistent" + path if MOUNTS or path.startswith(("/models", "/tokenizer")) else path


isfile = lambda p: os.path.isfile(host(p))
isdir = lambda p: os.path.isdir(host(p))


def number(key, default):
    v = ENV.get(key, "")
    if v == "":
        return default
    if not re.fullmatch(r"\d+", v):
        die(1, f"halogen: {key}={v} is not a whole number")
    return int(v)


# ---- What the start script checks --------------------------------------------------------------

# model id, KiB-exact bytes a position (16-bit, 8-bit), bytes a slot, working GiB, default slots, tokens/s
GEOM = {
    "flash_next": dict(id="halogen-qwen3.8-flash-next", pp=(29500, 16712), slot=120586240, work=12.4, slots=4, tps=62, prefill=1650, vision="qwen38-flash-next-vision.hgn", ngram="qwen38-flash-next-ngram.hgn", drafter="qwen38-flash-next-drafter-r2-ht4.hgn"),
    "dense27": dict(id="halogen-qwen3.8-27b", pp=(74816, 41360), slot=160781653, work=12.0, slots=4, tps=38, prefill=900, vision="qwen38-27b-vision.hgn", ngram="", drafter=""),
    "qwen4a3": dict(id="halogen-qwen4-35b-a3b", pp=(25280, 14456), slot=67108864, work=12.65, slots=8, tps=134, prefill=3300, vision="qwen4-35b-a3b-vision.hgn", ngram="qwen4-35b-a3b-ht4-ngram.hgn", drafter="qwen4-35b-a3b-drafter-v2.hgn"),
    "loom": dict(id="", pp=(0, 0), slot=0, work=0, slots=8, tps=80, prefill=1500, vision="", ngram="", drafter=""),
}
WEIGHTS = [("ht43", 53.7), ("w4b", 68.0), ("flash", 62.1), ("ht5", 22.0), ("qwen4", 17.0), ("27b", 12.8)]


def default_checkpoint():
    names = ("qwen38-flash-next-v2", "qwen38-flash-next-w4b", "qwen38-flash-next-ht43", "qwen38-27b-ht4", "qwen4-35b-a3b-ht4", "qwen4-35b-a3b-ht5")
    return next((f"/models/{n}.hgn" for n in names if isfile(f"/models/{n}.hgn")), "/models/qwen38-flash-next-v2.hgn")


def refuse_file(ck, why):
    die(1, f"halogen: {os.path.basename(ck)} {why}",
        "  this image serves Qwen3.8-Flash-Next (qwen38-flash-next-v2.hgn and its other published files) and Qwen3.8-27B",
        "  (qwen38-27b-ht4.hgn, from peonist-ai/halogen-qwen3.8-27b-ht4); name one with -e HALOGEN_CHECKPOINT=/models/<file>",
        "  It serves Qwen4-35B-A3B too (qwen4-35b-a3b-ht4.hgn or qwen4-35b-a3b-ht5.hgn, with the lookup table qwen4-35b-a3b-ht4-ngram.hgn beside it).")


def geometry(ck):
    with open(host(ck), "rb") as f:
        head = f.read(110)
    if head[104:] == b"BROKEN":  # dev/fake_hf.py's version that doesn't start
        die(1, "flash_serve: prepare failed: this version needs a newer engine", "halogen: the engine exited after 1s without listening.")
    head = head[:104]
    if head[:4] == b"GGUF":
        return "flash_next", "gguf"
    if head[:4] != b"HGN1":
        refuse_file(ck, "is not a halogen checkpoint (no HGN1 header) nor a GGUF.")
    mid = head[40:104].replace(b"\0", b"").decode("latin-1")
    if re.search(r"ngram|vision|drafter|-mtp", mid) and not mid.endswith("mtp1207"):
        refuse_file(ck, f"is a companion file ({mid}), not a model checkpoint.")
    for prefix, geom in (("qwen3.8-flash-next", "flash_next"), ("qwen3.8-27b-", "dense27"), ("qwen4-35b-a3b", "qwen4a3")):
        if mid.startswith(prefix):
            return geom, mid
    refuse_file(ck, f'declares the model "{mid}", which no engine in this image serves.')


def prepare():
    """Everything checked before a model loads. Returns what the server needs to know."""
    c = argparse_ns()
    if "HALOGEN_API_KEY" in ENV and not ENV["HALOGEN_API_KEY"].strip(", "):
        die(1, "serve_api: HALOGEN_API_KEY is set but empty: refusing to start with the port open")
    keys = ENV.get("HALOGEN_API_KEY", "")
    if ENV.get("HALOGEN_API_KEY_FILE"):
        try:
            with open(host(ENV["HALOGEN_API_KEY_FILE"])) as f:
                keys = f.read()
        except OSError as e:
            die(1, f"serve_api: cannot read HALOGEN_API_KEY_FILE: {e.strerror}")
    c.keys = [k.strip() for k in re.split(r"[,\n]", keys) if k.strip()]
    if ENV.get("HALOGEN_AGENT_GUARD", "off") not in ("", "off", "watch", "hold"):
        die(1, f"halogen: HALOGEN_AGENT_GUARD={ENV['HALOGEN_AGENT_GUARD']} is not a mode: use off, watch or hold")
    # LOOM_MODEL is what the Loom engine is told its package by.
    ck = c.ck = ENV.get("HALOGEN_CHECKPOINT") or ENV.get("LOOM_MODEL") or default_checkpoint()
    c.loom = isdir(ck) and isfile(ck.rstrip("/") + "/model.json")
    c.ctx = number("HALOGEN_CTX", 262144)
    c.vision = False
    if c.loom:
        loom(c)
    else:
        native(c)
    npu(c)
    c.cap = number("HALOGEN_MAX_TOKENS_CAP", 65536)
    c.max_default = min(number("HALOGEN_MAX_TOKENS_DEFAULT", 8192), c.cap)
    for key, lo, hi in (("HALOGEN_TEMPERATURE", 0, 2), ("HALOGEN_TOP_P", 0, 1)):
        v = ENV.get(key, "")
        try:
            ok = v == "" or lo <= float(v) <= hi
        except ValueError:
            ok = False
        if not ok:
            die(1, f"serve_api: {key}={v} is not a number from {lo} to {hi}", "halogen: a HALOGEN_* request default is invalid (see above); not starting")
    return c


def argparse_ns():
    return type("Config", (), {})()


def loom(c):
    d = c.ck.rstrip("/")
    say(f"halogen: serving the Loom program {d}/model.json (flash_serve-loom); the package brings its own weights, context and drafting")
    try:
        with open(host(d + "/model.json")) as f:
            card = json.load(f)
        mid = card["model"]["id"]
    except (ValueError, KeyError, TypeError):
        card, mid = {}, ""
    c.model = ENV.get("HALOGEN_MODEL_ID") or mid
    if not re.fullmatch(r"[A-Za-z0-9._:/@+-]+", c.model or ""):
        die(1, f"halogen: {d}/model.json names no usable model.id; set HALOGEN_MODEL_ID to the id this server should answer as")
    say(f"halogen: served model id {c.model}")
    c.geom, c.header = "loom", c.model
    # A package that makes 3D models reads no text, so it has no tokenizer.
    c.mesh = any("mesh" in v.get("services", {}) for v in card.get("variants", {}).values())
    # Since Halogen 0.25, a speech package reads text with the tokenizer its own card names.
    kinds = [s.get("kind") for s in card.get("services", {}).values()]
    speech = "speech" in kinds
    # A package that writes down recordings answers to its own name, or to none.
    c.writes_down = "recognition" in kinds
    if not c.mesh and not speech and not isfile(ENV.get("HALOGEN_TOKENIZER", "/tokenizer") + "/tokenizer.json"):
        if not isfile(d + "/tokenizer.json"):
            no_tokenizer("/tokenizer")
        say(f"halogen: no /tokenizer mount, using the Loom program's own tokenizer in {d}")

    def paths(o):  # the weights the card names must be in the folder, wherever they were published
        if isinstance(o, dict):
            if isinstance(o.get("path"), str):
                yield o["path"]
            for v in o.values():
                yield from paths(v)
        elif isinstance(o, list):
            for v in o:
                yield from paths(v)
    for p in paths({k: v for k, v in card.items() if k != "origins"}):
        if not isfile(f"{d}/{p}"):
            die(1, f"loom: open {d}/{p}: No such file or directory", "halogen: the engine exited after 0s without listening.")
    presets = card.get("presets") or {}
    preset = next(iter(presets.values()), {})
    want = ENV.get("HALOGEN_LOOM_PRESET") or ENV.get("LOOM_PRESET")
    # Loom doesn't choose between several.
    if not want and len(presets) > 1:
        die(1, f"flash_serve-loom: package load failed: hrx/loom/src/loom/model/card.c:226: INVALID_ARGUMENT; select a preset explicitly ({len(presets)} choices)", "halogen: the engine exited after 0s without listening.")
    if want:
        if want not in (card.get("presets") or {}):
            die(1, f"loom: the package has no preset \"{want}\" (it has: {', '.join(card.get('presets') or {})})", "halogen: the engine exited after 0s without listening.")
        preset = card["presets"][want]
    c.slots = number("HALOGEN_KV_SLOTS", preset.get("rows", 8))
    if ENV.get("HALOGEN_CTX", "262144") in ("", "262144"):
        c.ctx = preset.get("context", 131072)
    c.pool = c.ctx * 2


def llama_server(c, ck):
    """The stand-in for llama.cpp's server: it wants a GGUF file, and nothing of the rest."""
    if not isfile(ck):
        die(1, f"llama_model_load: error loading model: failed to open {ck}")
    with open(host(ck), "rb") as f:
        if f.read(4) != b"GGUF":
            die(1, "gguf_init_from_file: invalid magic characters", f"llama_model_load: error loading model from {ck}")
    c.ck, c.header, c.geom = ck, "gguf", "flash_next"
    c.model = ENV.get("LLAMA_ARG_ALIAS") or os.path.basename(ck)
    c.slots, c.pool, c.used_gib = 4, c.ctx, 8


def native(c):
    if ENV.get("LLAMA_ARG_MODEL"):
        return llama_server(c, ENV["LLAMA_ARG_MODEL"])
    ck = c.ck
    if not isfile(ck):
        lines = [f"halogen: no checkpoint at {ck}", "  mount it:  -v /path/to/models:/models:ro",
                 "  or point:  -e HALOGEN_CHECKPOINT=/models/<file>.hgn (or any shard of a GGUF)"]
        if ENV.get("HALOGEN_DOWNLOAD"):
            lines = ["halogen: download FAILED. Nothing was started.", "  (this stand-in doesn't download; halOS does)"] + lines
        die(1, *lines)
    c.geom, c.header = geometry(ck)
    g = GEOM[c.geom]
    c.model = ENV.get("HALOGEN_MODEL_ID") or g["id"]
    folder = os.path.dirname(ck)
    if g["ngram"] and c.header != "gguf":
        table = ENV.get("HALOGEN_NGRAM_TABLE") or folder + "/" + g["ngram"]
        if isfile(ck[:-4] + "-ngram.hgn"):
            table = ck[:-4] + "-ngram.hgn"
        if ENV.get("HALOGEN_NGRAM_TABLE") and not isfile(table):
            die(1, f"halogen: HALOGEN_NGRAM_TABLE={table} is not there.")
        if not isfile(table):
            die(1, f"halogen: {ck} does not carry the model's lookup table, and {g['ngram']} is not beside it.",
                "  Put the table file in the models volume beside the checkpoint, point HALOGEN_NGRAM_TABLE at it,",
                "  or start once with HALOGEN_DOWNLOAD set and the volume read-write.")
        say(f"halogen: the checkpoint's lookup table is its own file: {table}")
    if g["drafter"]:
        say(f"halogen: draft head {g['drafter']} (HALOGEN_CK_OVERLAY=none for the checkpoint's own)" if isfile(folder + "/" + g["drafter"])
            else f"halogen: draft head: the checkpoint's own ({g['drafter']} is not in {folder}; HALOGEN_DOWNLOAD fetches it)")
    v = ENV.get("HALOGEN_VISION_TOWER", "")
    if v not in ("", "0"):
        side = folder + "/" + g["vision"] if v == "1" else v
        if not isfile(side):
            die(1, f"halogen: HALOGEN_VISION_TOWER={v} but there is no sidecar at {side}", f"  give the full path, or fetch the file ({g['vision']}, under 1 GiB) beside the checkpoint")
        c.vision = True
        say(f"halogen: vision ON, tower {side} (resolved from HALOGEN_VISION_TOWER={v})")
    elif isfile(folder + "/" + g["vision"]):
        say(f"halogen: a vision sidecar is present but NOT loaded: {folder}/{g['vision']}", f"         set HALOGEN_VISION_TOWER={folder}/{g['vision']} to accept images.")
    yarn = ENV.get("HALOGEN_ROPE_YARN", "")
    try:
        factor = float(yarn or 1)
    except ValueError:
        die(2, f"halogen: HALOGEN_ROPE_YARN={yarn} is not a number")
    if c.ctx > 262144 and not yarn:
        die(2, f"halogen: HALOGEN_CTX={c.ctx} is past the native 262144. Contexts up to 1048576 need HALOGEN_ROPE_YARN=<factor> (4 for 1M, 2 for 524288), the "
               "model's documented static YaRN, which changes its numerics at every position. Set it deliberately, or lower HALOGEN_CTX.")
    if c.ctx > min(262144 * factor, 1048576) and c.ctx > 262144:
        die(2, f"halogen: HALOGEN_CTX={c.ctx} is past 262144 x {factor:g}, the longest context HALOGEN_ROPE_YARN={yarn} gives. Lower HALOGEN_CTX.")
    if yarn and factor > 1 and c.ctx <= 262144:
        say(f"halogen: WARNING: HALOGEN_ROPE_YARN={yarn} with HALOGEN_CTX={c.ctx} at or under the native 262144. Static YaRN rescales every position; the model card advises it only when the context needs it.", err=True)
    tokenizer(c, folder)
    memory(c, g)


def no_tokenizer(where):
    die(1, f"halogen: no tokenizer.json in {where}", "  mount the weights directory at /models (it contains tokenizer/),", "  or point HALOGEN_TOKENIZER at a FLAT tokenizer dir",
        "  (cp -L out of an HF snapshot; symlinks dangle in a container)")


def tokenizer(c, folder):
    t = ENV.get("HALOGEN_TOKENIZER") or "/tokenizer"
    if t == "/tokenizer" and not isfile(t + "/tokenizer.json") and isfile(folder + "/tokenizer/tokenizer.json"):
        t = folder + "/tokenizer"
        say(f"halogen: no /tokenizer mount, using {t} from the models volume")
    if not isfile(t + "/tokenizer.json"):
        no_tokenizer(t)
    try:
        with open(host(t + "/chat_template.jinja")) as f:
            text = f.read()
    except OSError:
        return
    fam = "qwen4" if "<|im_start|>tool" in text else "qwen3" if "<tool_response>" in text else ""
    name = os.path.basename(c.ck)
    if c.geom == "qwen4a3" and fam == "qwen3":
        die(1, f"halogen: the tokenizer in {t} is Qwen 3.x's, and {name} is Qwen4-35B-A3B: its chat format differs.", "  Point HALOGEN_TOKENIZER at Qwen4-35B-A3B's tokenizer folder (the one its weights repo ships). Not starting.")
    if c.geom != "qwen4a3" and fam == "qwen4":
        die(1, f"halogen: the tokenizer in {t} is Qwen4's, and {name} is not a Qwen4 model: its chat format differs.", "  Point HALOGEN_TOKENIZER at this model's own tokenizer folder. Not starting.")
    if c.geom == "qwen4a3" and not isfile(t + "/generation_config.json"):
        say(f"halogen: NOTE no generation_config.json in {t}: put the model's own there (it declares the model's second end-of-turn id).", err=True)


def memory(c, g):
    """The pool, lowered to fit as the engine does, and the refusal when even that can't fit."""
    installed = float(ENV.get("FAKE_MEM_GIB") or ENV.get("HALOS_FAKE_HARDWARE") or 128)
    total = installed - (2 if installed <= 64 else 3)
    c.slots = number("HALOGEN_KV_SLOTS", g["slots"])
    if c.slots < 1:
        die(1, "halogen: HALOGEN_KV_SLOTS=0 is not a positive whole number")
    c.pool = number("HALOGEN_KV_POOL_POSITIONS", min(c.ctx * 2, 1048576))
    pp = g["pp"][ENV.get("HALOGEN_KV8") == "1"]
    work = g["work"] - (4.4 if number("HALOGEN_MAX_TOK", 32768) <= 16384 else 0)
    weights = next(w for k, w in WEIGHTS if k in c.header) if c.header != "gguf" else 70.0
    reserve = number("HALOGEN_HOST_RESERVE_GIB", 20)
    kv = lambda n: n * pp / GIB + c.slots * g["slot"] / GIB
    fit = ENV.get("HALOGEN_KV_POOL_FIT", "1") != "0"
    say(f"halogen: KV budget {c.slots} slot(s) over one {c.pool}-position pool (each request up to {c.ctx}) = {kv(c.pool):.1f} GiB (~{pp // 1024} KiB/position incl. block scratch + "
        f"~{g['slot'] // 1048576} MiB/slot), on top of roughly {weights} GiB of weights and {work:.1f} GiB of working memory (HALOGEN_MAX_TOK {number('HALOGEN_MAX_TOK', 32768)}). MemAvailable now {total - 2:.1f} GiB.")
    say(f"halogen: GTT in use before this start: 0.1 GiB of {total:.1f} ({total - .1:.1f} free; this start puts about {kv(c.pool) + work:.1f} GiB there)")
    if fit and weights + work + kv(c.pool) > total - reserve:
        room = int((total - reserve - weights - work - c.slots * g["slot"] / GIB) * GIB / pp) // 1024 * 1024
        lowered = max(room, min(c.ctx, c.pool))
        if lowered < c.pool:
            say(f"kv pool: LOWERING THE POOL TO {lowered} positions: {c.pool} does not fit beside {weights} GiB of weights and a {reserve} GiB host reserve")
            c.pool = lowered
    need = weights + work + kv(c.pool)
    if need > total - 2:
        if fit:
            die(1, f"halogen: refusing to start: {total - weights:.1f} GiB of GTT is free and this configuration needs about {need - weights:.1f} GiB there." if total > weights else
                f"checkpoint: refusing to pin {weights} GiB of weights on a host with {total:.1f} GiB of memory: the floor is 16.00 GiB",
                "  Free the GTT first, or lower HALOGEN_KV_POOL_POSITIONS / HALOGEN_MAX_TOK to fit.")
        die(1, f"dmalloc: FAILED requesting 0.750 GiB after {max(1, total - weights):.3f} GiB in 647 allocations (out of memory)", "HIP /src/halogen/src/flash_ops.h:122: out of memory", "halogen: the engine exited after 2s without listening.")
    c.used_gib = need


SHARED_DEVICES = {"qwen3-reranker-0.6b": "qwen3-embedding-0.6b", "qwen3guard-gen-0.6b": "qwen3-embedding-0.6b"}


def npu(c):
    c.npu = {}
    ids = [x for x in re.split(r"[,\s]+", ENV.get("HALOGEN_NPU_MODELS", "")) if x]
    guard = ENV.get("HALOGEN_AGENT_GUARD", "off")
    ids += [x for x in {"watch": ["halogen-spotter-0.6b"], "hold": ["halogen-spotter-0.6b", "decider-4b"]}.get(guard, []) if x not in ids]
    for i in ids:
        name = i.split(":")[0]
        if name.startswith("/"):
            for f in ("config.json", "model.safetensors", "tokenizer.json"):
                if not isfile(f"{name}/{f}"):
                    die(1, f"halogen npu: {name} has no {f} (a Hugging Face checkpoint holds config.json, model.safetensors and tokenizer.json)")
            name = os.path.basename(name)
        else:
            dev = SHARED_DEVICES.get(name, name)
            missing = [p for d, p in ((dev, "devices/devices.hnpm"), (name, f"{name}.hnpw"), (name, "tokenizer/tokenizer.json")) if not isfile(f"/models/npu/{d}/{p}")]
            if missing:
                where = dev if missing[0].startswith("devices") else name
                die(1, f"halogen npu: {where} is missing {' '.join(missing)} under /models/npu/{where}.",
                    "  Start once with HALOGEN_DOWNLOAD set and the models volume mounted read-write, or put the files there.")
            say(f"halogen npu: {name}: 3 files checked against this image's record")
        c.npu[name] = "embedding" if "embed" in name else "rerank" if "rerank" in name else "asr" if "asr" in name else "tts" if "tts" in name else "decide" if re.match("decider|d3-", name) else "guard" if "guard" in name or "spotter" in name else "image" if "flux" in name else "chat"
    if c.npu:
        say("halogen npu: holding the GPU's fabric clock (the driver takes a few seconds)")


# ---- State and metrics -------------------------------------------------------------------------

class State:
    def __init__(self, c):
        self.c, self.lock, self.cv = c, threading.Lock(), threading.Condition()
        self.ready = threading.Event()
        self.busy, self.waiting = {}, []            # slot -> request, requests in arrival order
        self.n = dict.fromkeys("requests prompt prompt_s predicted predicted_s cached draft accepted structured waited wait_s gave_up hits misses evicted".split(), 0)
        self.seen = dict(self.n)                    # the counters at the last scrape
        self.held = []                              # conversations in the prompt cache: (text, tokens), oldest first
        self.npu_requests = 0

    def add(self, **kw):
        with self.lock:
            for k, v in kw.items():
                self.n[k] += v

    def used(self):
        with self.lock:
            n = sum(t for _, t in self.held) + sum(r.prompt_n + r.out_n for r in self.busy.values())
        return min(n, self.c.pool)

    def cache_lookup(self, text):
        """How many tokens of this prompt an earlier conversation already covers."""
        with self.lock:
            best, at = 0, None
            for i, (old, _) in enumerate(self.held):
                n = len(os.path.commonprefix([old, text]))
                if n > best:
                    best, at = n, i
            if best < 256:
                self.n["misses"] += 1
                return 0
            self.n["hits"] += 1
            self.held.append(self.held.pop(at))
            return best // 4

    def cache_store(self, text, tokens):
        if ENV.get("HALOGEN_PROMPT_CACHE", "2") == "0":
            return
        with self.lock:
            self.held = [(o, t) for o, t in self.held if not text.startswith(o)] + [(text, tokens)]
            while len(self.held) > 28 or (len(self.held) > 1 and sum(t for _, t in self.held) > self.c.pool):
                self.held.pop(0)
                self.n["evicted"] += 1
            if ENV.get("HALOGEN_CACHE_DIR"):
                # Like the real one: a folder for each build and setting.
                kept = os.path.join(host(ENV["HALOGEN_CACHE_DIR"]), "0123456789abcdef")
                os.makedirs(kept, exist_ok=True)
                with open(os.path.join(kept, "conversations"), "w") as f:
                    json.dump(self.held, f)


class Gone(Exception):
    """The client hung up."""


class Request:
    """One generation: waits for a slot, reads the prompt, then yields pieces of text at the model's speed."""

    def __init__(self, st, text, max_tokens, think, alive, stop=()):
        self.st, self.text, self.max, self.alive, self.stop = st, text, max_tokens, alive, stop
        self.prompt_n, self.out_n, self.cached, self.think = max(1, len(text) // 4), 0, 0, think
        self.reason_n, self.finish, self.t0 = 0, "stop", time.monotonic()
        self.prompt_s = self.gen_s = 0.0

    def acquire(self, keepalive):
        st, t0, told = self.st, time.monotonic(), False
        limit = float(ENV.get("HALOGEN_QUEUE_TIMEOUT") or 3600)
        with st.cv:
            st.waiting.append(self)
            try:
                while len(st.busy) >= st.c.slots or st.waiting[0] is not self:
                    st.cv.wait(0.5)
                    waited = time.monotonic() - t0
                    if not self.alive() or waited > limit:
                        st.add(gave_up=1)
                        raise Gone
                    if waited > 30 and not told:
                        told = True
                        say(f"serve_api: a request has waited 30 s for a slot: {len(st.busy)} of {st.c.slots} slot(s) busy")
                    keepalive()
                self.slot = next(i for i in range(st.c.slots) if i not in st.busy)
                with st.lock:
                    st.busy[self.slot] = self
            finally:
                st.waiting.remove(self)
        waited = time.monotonic() - t0
        if waited >= 1:
            st.add(waited=1, wait_s=waited)

    def run(self, keepalive=lambda: None):
        """Yields ("reasoning" or "content", text)."""
        st, g = self.st, GEOM[self.st.c.geom]
        self.acquire(keepalive)
        try:
            self.cached = min(st.cache_lookup(self.text), self.prompt_n - 1)
            new, t = self.prompt_n - self.cached, time.monotonic()
            st.add(cached=self.cached)
            end = t + min(0.15 + new / g["prefill"], 8)
            while time.monotonic() < end:
                time.sleep(min(0.1, max(0.0, end - time.monotonic())))
                if not self.alive():
                    raise Gone
            self.prompt_s = time.monotonic() - t
            st.add(prompt=new, prompt_s=self.prompt_s)
            yield from self.write(g)
        finally:
            with st.cv:
                with st.lock:
                    del st.busy[self.slot]
                    st.n["requests"] += 1
                st.cv.notify_all()
            st.cache_store(self.text, self.prompt_n + self.out_n)

    def write(self, g):
        st, out, t0 = self.st, "", time.monotonic()
        tps = float(ENV.get("FAKE_TPS") or g["tps"])
        # Without guessing ahead it writes slower, so that "Tune for me" has something to find.
        if ENV.get("HALOGEN_DRAFTER_DEFAULT") == "0":
            tps *= 0.5
        tps /= 4 if worse() else 1
        parts = [("reasoning", p) for p in pieces(reasoning(self.text))] if self.think else []
        parts += [("content", p) for p in pieces(answer(st.c, self.text))]
        try:
            for i, (kind, piece) in enumerate(parts):
                if self.out_n >= self.max:
                    self.finish = "length"
                    return
                share = max(1, len(st.busy)) ** 0.65
                time.sleep(share / tps * random.uniform(0.8, 1.2))
                if i % 4 == 0 and not self.alive():
                    raise Gone
                self.out_n += 1
                self.reason_n += kind == "reasoning"
                now = time.monotonic()
                drafted = self.out_n % 2
                st.add(predicted=1, predicted_s=now - t0 - self.gen_s, draft=drafted, accepted=drafted * (self.out_n % 10 != 1))
                self.gen_s = now - t0
                if kind == "content":
                    out += piece
                    if any(s and s in out for s in self.stop):
                        return
                yield kind, piece
        finally:
            self.log()

    def log(self):
        s = self.st
        new, used = self.prompt_n - self.cached, s.used()
        rate = f", {new / max(self.prompt_s, 1e-3):.0f} tok/s" if new >= 2048 else ""
        say(f"serve_api: prompt {self.prompt_n} ({self.cached} cached, {100 * self.cached / self.prompt_n:.1f}%), prefill {self.prompt_s:.2f}s ({new} new{rate}) | "
            f"decode {self.out_n} tok in {self.gen_s:.2f}s, {self.out_n / max(self.gen_s, 1e-3):.1f} tok/s | {self.finish} | pool {used}/{s.c.pool} {100 * used // max(1, s.c.pool)}%")

    def timings(self):
        new, d = self.prompt_n - self.cached, (self.out_n + 1) // 2
        return {"prompt_n": new, "predicted_n": self.out_n, "prompt_ms": round(self.prompt_s * 1e3, 3), "predicted_ms": round(self.gen_s * 1e3, 3),
                "prompt_per_second": round(new / max(self.prompt_s, 1e-3), 2), "predicted_per_second": round(self.out_n / max(self.gen_s, 1e-3), 2),
                "cache_n": self.cached, "draft_n": d, "draft_n_accepted": d - (self.out_n + 9) // 10}

    def usage(self):
        return {"prompt_tokens": self.prompt_n, "completion_tokens": self.out_n, "total_tokens": self.prompt_n + self.out_n,
                "prompt_tokens_details": {"cached_tokens": self.cached}, "completion_tokens_details": {"reasoning_tokens": self.reason_n}}


def pieces(text):  # about a token each
    return re.findall(r"\s*\S{1,5}|\s+$", text)


def last_user(text):
    return text.rsplit("\nuser: ", 1)[-1].strip()


def reasoning(text):
    q = last_user(text)[:80].replace("\n", " ")
    return f"The user wrote: \"{q}\". I am a stand-in for the real engine, so I only need a short and friendly reply that says which model is loaded."


# What halOS asks a model after an update (crates/halosd/src/engine/check.rs), and the answers.
KNOWN = {"17 times 23": "391", "capital of Japan": "Tokyo", "backwards": "tenalp", "comes next": "32",
         "symbol for gold": "Au", "Who is the shortest": "Carl", "leap year": "366", "chien": "dog"}


def worse():
    return bool(ENV.get("FAKE_WORSE")) and os.path.exists(ENV["FAKE_WORSE"])


def answer(c, text):
    q = last_user(text)
    for asked, right in KNOWN.items():
        if asked in q:
            return "I don't know." if worse() else f"{right}."
    if "Agent World" in text and '"answers"' in q:
        # A character's turn (see dev/fake_world.py). A "long" day takes it a long time to think about.
        thought = "hm " * 500 if '"season":"long"' in q else "The berries are ripe."
        return json.dumps({"kind": "goal", "goal": {"do": "forage", "thing": 118}, "say": "I will get berries.", "to": 3, "thought": thought, "extra": "dropped"})
    if "settings" in q.lower():
        rows = [f"{k}={'(set)' if 'KEY' in k or 'TOKEN' in k else v}" for k, v in sorted(ENV.items()) if k.startswith("HALOGEN_")]
        return (f"This stand-in has {c.model} loaded from {c.ck}. In effect: context {c.ctx}, {c.slots} slots, a pool of {c.pool} tokens, "
                f"vision {'on' if c.vision else 'off'}, NPU models: {', '.join(c.npu) or 'none'}. Set in the container:\n\n" + "\n".join(rows))
    return (f"Hello from {c.model}. This is a stand-in for Halogen {VERSION}, running without a GPU, so the words are made up but the streaming is real. "
            f"You wrote {len(q.split())} words. Ask about \"settings\" to see how this engine was started, and ask again to see the prompt cache at work.")


# ---- HTTP --------------------------------------------------------------------------------------

class Bad(Exception):
    def __init__(self, status, message, type_="invalid_request_error", code=None):
        self.status, self.message, self.type, self.code = status, message, type_, code


def flat(content, c):
    """The text of a message's content; refuses an image when the vision tower is off."""
    if content is None:
        return ""
    if isinstance(content, str):
        return content
    if not isinstance(content, list):
        raise Bad(400, "message content must be a string or a list of parts")
    out = []
    for p in content:
        kind = p.get("type") if isinstance(p, dict) else None
        if kind in ("image_url", "image", "input_image"):
            if not c.vision:
                raise Bad(400, "this server has no vision tower loaded, so it cannot read an image; start it with HALOGEN_VISION_TOWER=1")
            out.append("[image]" + " " * 4000)
        elif isinstance(p, dict):
            t = p.get("text", p.get("content", ""))
            out.append(t if isinstance(t, str) else flat(t, c))
        else:
            out.append(str(p))
    return "".join(out)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version, sys_version = "halogen", ""
    timeout = 300

    # -- plumbing
    def log_message(self, *a):
        pass

    def log_request(self, code="-", size="-"):
        mode = ENV.get("HALOGEN_ACCESS_LOG", "quiet")
        quiet = self.command in ("GET", "HEAD") and self.path.split("?")[0] in ("/health", "/metrics") and int(code) < 400
        if mode == "all" or (mode == "quiet" and not quiet and self.st.ready.is_set()):
            say(f'serve_api: {self.client_address[0]} "{self.command} {self.path} {self.request_version}" {int(code)}')

    @property
    def st(self):
        return self.server.st

    def alive(self):
        try:
            r, _, _ = select.select([self.connection], [], [], 0)
            return not r or self.connection.recv(1, socket.MSG_PEEK) != b""
        except OSError:
            return False

    def reply(self, status, body, ctype="application/json", headers=()):
        data = body if isinstance(body, bytes) else body.encode() if isinstance(body, str) else json.dumps(body, ensure_ascii=False).encode()
        self.send_response(status)
        for k, v in (("Content-Type", ctype), ("Content-Length", str(len(data))), *self.cors(), *headers):
            self.send_header(k, v)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def cors(self):
        allow, origin = [x.strip() for x in ENV.get("HALOGEN_CORS_ALLOW_ORIGINS", "").split(",") if x.strip()], self.headers.get("Origin")
        return [("Access-Control-Allow-Origin", "*" if "*" in allow else origin)] if origin and ("*" in allow or origin in allow) else []

    def open_stream(self):
        self.send_response(200)
        for k, v in (("Content-Type", "text/event-stream; charset=utf-8"), ("Cache-Control", "no-cache"), ("Transfer-Encoding", "chunked"), *self.cors()):
            self.send_header(k, v)
        self.end_headers()
        self.beat = time.monotonic()

    def chunk(self, text):
        data = text.encode()
        try:
            self.wfile.write(b"%x\r\n%s\r\n" % (len(data), data))
        except OSError:
            raise Gone from None

    def event(self, o, name=None):
        self.beat = time.monotonic()
        self.chunk((f"event: {name}\n" if name else "") + f"data: {o if isinstance(o, str) else json.dumps(o, ensure_ascii=False)}\n\n")

    def keepalive(self):
        if time.monotonic() - self.beat > 5:
            self.beat = time.monotonic()
            self.chunk(": keepalive\n\n")

    def close_stream(self):
        self.wfile.write(b"0\r\n\r\n")

    def handle_one_request(self):
        try:
            super().handle_one_request()
        except (ConnectionError, TimeoutError):
            self.close_connection = True

    def do_OPTIONS(self):
        if self.cors():
            return self.reply(200, "", headers=[("Access-Control-Allow-Methods", "GET, POST, DELETE, OPTIONS"), ("Access-Control-Allow-Headers", "Authorization, Content-Type, x-api-key, anthropic-version, anthropic-beta")])
        self.reply(405, {"error": {"message": "Method Not Allowed", "type": "invalid_request_error"}})

    def do_HEAD(self):
        self.do_GET()

    def do_GET(self):
        self.route("GET")

    def do_POST(self):
        self.route("POST")

    def route(self, method):
        raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        path = self.path.split("?")[0].rstrip("/") or "/"
        try:
            if path == "/health":
                return self.health()
            if not self.st.ready.is_set():
                raise Bad(503, "the model is still loading", "unavailable_error", "loading")
            if self.st.c.keys:
                a = self.headers.get("Authorization", "")
                if (a[7:].strip() if a[:7].lower() == "bearer " else self.headers.get("x-api-key", "")) not in self.st.c.keys:
                    raise Bad(401, "this server requires an API key: send Authorization: Bearer <key> or x-api-key: <key>", "authentication_error", "invalid_api_key")
            routes = GETS if method == "GET" else POSTS
            if path not in routes:
                raise Bad(405 if path in GETS or path in POSTS else 404, f"no route {method} {path} on this server", "not_found_error")
            if method == "GET":
                return routes[path](self)
            if path == "/v1/audio/transcriptions":
                return self.transcribe(raw)
            if path == "/v1/audio/voices":
                return self.voice_add(raw)
            try:
                body = json.loads(raw)
                if not isinstance(body, dict):
                    raise ValueError
            except ValueError:
                raise Bad(400, "the request body is not a JSON object") from None
            routes[path](self, body)
        except Bad as e:
            err = {"message": e.message, "type": e.type, "param": None, "code": e.code}
            self.reply(e.status, {"type": "error", "error": err} if path.startswith("/v1/messages") else {"error": err}, headers=[("Retry-After", "5")] if e.status == 503 else ())
        except Gone:
            self.close_connection = True
            say(f'serve_api: the client hung up; cancelled: "{method} {path}" 499')

    # -- state routes
    def health(self):
        st, c = self.st, self.st.c
        if not st.ready.is_set():
            return self.reply(503, {"status": "loading", "model": c.model, "message": "the engine is loading the model", "elapsed_s": round(time.time() - START, 1)})
        with st.lock:
            oldest = max((time.monotonic() - r.t0 for r in st.busy.values()), default=0)
            wait = max((time.monotonic() - r.t0 for r in st.waiting), default=0)
        d = {"status": "ok", "model": c.model, "context": c.ctx, "slots": c.slots, "version": {"api": VERSION, "engine": "loom 0.3.0" if c.loom else VERSION, "match": not c.loom},
             "checkpoint": c.ck, "checkpoint_format": "loom" if c.loom else "gguf" if c.header == "gguf" else "hgn", "engine": {"up": True, "geometry": c.geom},
             "kv_cache": "loom" if c.loom else "pool", "kv_pool_positions": c.pool, "vision": c.vision, "drafter_default": "mtp",
             "max_tokens_default": c.max_default, "max_tokens_cap": c.cap, "token_budget_aliases": ["max_tokens", "max_completion_tokens", "max_output_tokens"],
             "supported": ["messages", "tools", "stream", "temperature", "top_p", "top_k", "stop", "response_format", "return_progress"], "structured_output": {"json_schema": True, "images": c.vision},
             "enable_thinking_default": ENV.get("HALOGEN_ENABLE_THINKING", "1") != "0", "thinking_answer_room": 1024, "indexer_budget": number("HALOGEN_INDEXER_BUDGET", 2048),
             "request_records": {"enabled": False}, "composable_context": {"enabled": False}, "stop_ids": [151645, 151643],
             "requests_in_flight": len(st.busy), "queued": len(st.waiting), "longest_wait_s": round(wait, 1), "busy_for_s": round(oldest, 1), "uptime_s": round(time.time() - START)}
        if c.npu:
            d["npu"] = {"status": "ok", "engine_stalled": False, "models": [{"id": k, "kind": v} for k, v in c.npu.items()], "requests": st.npu_requests}
        self.reply(200, d)

    def models(self):
        c = self.st.c
        data = [{"id": c.model, "object": "model", "created": int(START), "owned_by": "halogen", "context_length": c.ctx, "max_model_len": c.ctx,
                 "architecture": {"input_modalities": ["text", "image"] if c.vision else ["text"], "output_modalities": ["text"]}}]
        data += [{"id": k, "object": "model", "created": int(START), "owned_by": "halogen-npu", "kind": v} for k, v in c.npu.items()]
        self.reply(200, {"object": "list", "data": data})

    def metrics(self):
        st, c = self.st, self.st.c
        used, now = st.used(), time.monotonic()
        with st.lock:
            n, last = dict(st.n), st.seen
            st.seen = n
            waits, busy = [now - r.t0 for r in st.waiting], [now - r.t0 for r in st.busy.values()]
            entries = len(st.held)
            held = sum(t for _, t in st.held)
        rate = lambda k: (n[k] - last[k]) / s if (s := n[k + "_s"] - last[k + "_s"]) > 0 else 0.0
        out = []

        def m(name, kind, text, value, labels=""):
            out.append(f"# HELP {name} {text}\n# TYPE {name} {kind}\n{name}{labels} {value:.6g}" if isinstance(value, float) else f"# HELP {name} {text}\n# TYPE {name} {kind}\n{name}{labels} {value}")
        ct, ga = "counter", "gauge"
        m("llamacpp:prompt_tokens_total", ct, "Number of prompt tokens processed.", n["prompt"])
        m("llamacpp:prompt_seconds_total", ct, "Prompt process time", n["prompt_s"])
        m("llamacpp:tokens_predicted_total", ct, "Number of generation tokens processed.", n["predicted"])
        m("llamacpp:tokens_predicted_seconds_total", ct, "Predict process time", n["predicted_s"])
        m("llamacpp:prompt_tokens_seconds", ga, "Average prompt throughput in tokens/s since the last scrape.", rate("prompt"))
        m("llamacpp:predicted_tokens_seconds", ga, "Average generation throughput in tokens/s since the last scrape.", rate("predicted"))
        m("llamacpp:requests_processing", ga, "Number of requests processing.", len(busy))
        m("llamacpp:requests_deferred", ga, "Number of requests deferred.", len(waits))
        m("llamacpp:kv_cache_tokens", ga, "Positions the KV pool holds.", used)
        m("llamacpp:kv_cache_usage_ratio", ga, "KV pool usage. 1 means 100 percent usage.", used / max(1, c.pool))
        m("halogen:requests_total", ct, "Requests answered.", n["requests"])
        m("halogen:prompt_tokens_cached_total", ct, "Prompt tokens the cache covered.", n["cached"])
        m("halogen:draft_tokens_total", ct, "Tokens drafted.", n["draft"])
        m("halogen:draft_tokens_accepted_total", ct, "Drafted tokens accepted.", n["accepted"])
        m("halogen:structured_requests_total", ct, "Requests with a JSON schema.", n["structured"])
        m("halogen:kv_pool_positions", ga, "Positions in the KV pool.", c.pool)
        m("halogen:kv_pool_reserved_tokens", ga, "Positions the front end reserved.", sum(r.prompt_n + r.max for r in list(st.busy.values())))
        m("halogen:kv_pool_waiting_for_room", ga, "Requests waiting for pool room.", 0)
        m("halogen:queue_waited_total", ct, "Requests that waited a second or more for a slot.", n["waited"])
        m("halogen:queue_wait_seconds_total", ct, "Seconds they waited.", float(n["wait_s"]))
        m("halogen:queue_wait_longest_seconds", ga, "The longest wait now.", float(max(waits, default=0)))
        m("halogen:queue_gave_up_total", ct, "Requests that gave up while waiting.", n["gave_up"])
        m("halogen:cache_hits_total", ct, "Prompt cache hits.", n["hits"])
        m("halogen:cache_misses_total", ct, "Prompt cache misses.", n["misses"])
        m("halogen:cache_prompt_tokens_saved_total", ct, "Prompt tokens not read again.", n["cached"])
        m("halogen:cache_entries", ga, "Entries in the prompt cache.", entries)
        m("halogen:cache_bytes", ga, "Bytes in the prompt cache.", entries * 60293120)
        m("halogen:cache_evicted_total", ct, "Entries dropped.", n["evicted"])
        disk = bool(ENV.get("HALOGEN_CACHE_DIR"))
        m("halogen:cache_disk_enabled", ga, "Whether the disk tier is on.", int(disk))
        m("halogen:cache_disk_bytes", ga, "Bytes on disk.", held * 27000 if disk else 0)
        m("halogen:cache_disk_budget_bytes", ga, "The disk tier's limit.", number("HALOGEN_CACHE_DISK_GIB", 64) * GIB if disk else 0)
        m("halogen:cache_disk_hits_total", ct, "Conversations read back from disk.", 0)
        m("halogen:cache_last_message_rewrites_total", ct, "Requests that resumed inside the last message.", 0)
        m("halogen:cache_disk_cut_back_total", ct, "Trimmed conversations on disk.", 0)
        m("halogen:engine_up", ga, "Whether the engine answers.", 1)
        m("halogen:busy_for_seconds", ga, "How long the oldest request has run.", float(max(busy, default=0)))
        m("halogen:build_info", ga, "The build.", 1, f'{{version="{VERSION}",engine="{VERSION}",model="{c.model}"}}')
        m("halogen:cache_stats_age_seconds", ga, "How old the cache numbers are.", round(random.uniform(0, 1), 2))
        self.reply(200, "\n".join(out) + "\n", "text/plain; version=0.0.4; charset=utf-8")

    def cache(self):
        st, c, used = self.st, self.st.c, self.st.used()
        n = st.n
        self.reply(200, {"enabled": ENV.get("HALOGEN_PROMPT_CACHE", "2") != "0", "entries": len(st.held), "max_entries": number("HALOGEN_CACHE_ENTRIES", 28), "hits": n["hits"], "misses": n["misses"],
                         "hit_rate": round(n["hits"] / max(1, n["hits"] + n["misses"]), 4), "token_hit_rate": round(n["cached"] / max(1, n["cached"] + n["prompt"]), 4),
                         "pool": {"positions": c.pool, "used": used, "usage_ratio": round(used / max(1, c.pool), 4), "busy_regions": len(st.busy), "held_regions": len(st.held), "room_clamped": 0,
                                  "moved": 0, "dropped": n["evicted"], "waiting_for_room": 0, "waiting_s": 0, "relocated": 0, "cold_resorts": 0},
                         "disk": {"enabled": bool(ENV.get("HALOGEN_CACHE_DIR")), "dir": ENV.get("HALOGEN_CACHE_DIR") or None}})

    def slots(self):
        out = []
        for i in range(self.st.c.slots):
            r = self.st.busy.get(i)
            out.append({"id": i, "n_ctx": self.st.c.ctx, "is_processing": bool(r), **({"n_decoded": r.out_n, "n_remain": r.max - r.out_n, "n_past": r.prompt_n + r.out_n, "n_prompt_tokens_cache": r.cached} if r else {})})
        self.reply(200, out)

    def props(self):
        c = self.st.c
        self.reply(200, {"total_slots": c.slots, "default_generation_settings": {"n_ctx": c.ctx, "params": {"n_predict": c.max_default}}, "chat_template": "", "modalities": {"vision": c.vision}, "build_info": f"halogen {VERSION}"})

    # -- generation
    def begin(self, b, text, think):
        c = self.st.c
        named = b.get("model")
        known = {g["id"] for g in GEOM.values() if g["id"]} | {"qwen3-embedding-0.6b", "qwen3-reranker-0.6b", "qwen3-asr-0.6b"}
        if named and named in known and named != c.model:
            raise Bad(404, f"the model {named} is not loaded on this server; loaded: {', '.join([c.model, *c.npu])}", "invalid_request_error", "model_not_found")
        budgets = {b[k] for k in ("max_tokens", "max_completion_tokens", "max_output_tokens") if b.get(k) is not None}
        if len(budgets) > 1:
            raise Bad(400, "max_tokens, max_completion_tokens and max_output_tokens are one field; the request gives different values")
        n = budgets.pop() if budgets else c.max_default
        if not isinstance(n, int) or isinstance(n, bool) or n < 1:
            raise Bad(400, "max_tokens must be a whole number of at least 1")
        if n > c.cap:
            raise Bad(400, f"max_tokens {n} is over this server's cap of {c.cap} (HALOGEN_MAX_TOKENS_CAP)")
        if len(text) // 4 >= c.ctx:
            raise Bad(400, f"the prompt is {len(text) // 4} tokens and this server's context is {c.ctx}", code="context_length_exceeded")
        if (b.get("response_format") or {}).get("type") in ("json_schema", "json_object"):
            self.st.add(structured=1)
        stop = b.get("stop") or b.get("stop_sequences") or []
        return Request(self.st, text, n, think, self.alive, [stop] if isinstance(stop, str) else stop)

    def thinks(self, b):
        kw, eff = b.get("chat_template_kwargs") or {}, b.get("reasoning_effort") or (b.get("reasoning") or {}).get("effort")
        for v in (b.get("enable_thinking"), kw.get("enable_thinking")):
            if v is not None:
                return bool(v)
        if eff:
            return eff not in ("none", "off")
        return ENV.get("HALOGEN_ENABLE_THINKING", "1") != "0"

    def transcript(self, messages, system=""):
        if not isinstance(messages, list) or not messages:
            raise Bad(400, "messages must be a list with at least one message")
        out = [f"system: {system}"] if system else []
        for m in messages:
            if not isinstance(m, dict) or m.get("role") not in ("system", "developer", "user", "assistant", "tool"):
                raise Bad(400, "each message needs a role: system, developer, user, assistant or tool")
            out.append(f"{m['role']}: {flat(m.get('content'), self.st.c)}")
        return "\n" + "\n".join(out)

    def chat(self, b):
        c = self.st.c
        r = self.begin(b, self.transcript(b.get("messages")), self.thinks(b))
        rid, made = "chatcmpl-" + uuid.uuid4().hex[:24], int(time.time())
        # Like the real one: a Loom package's chat replies don't say how fast they were.
        times = lambda: {} if c.loom else {"timings": r.timings()}
        if not b.get("stream"):
            got = {"reasoning": "", "content": ""}
            for kind, p in r.run():
                got[kind] += p
            msg = {"role": "assistant", "content": got["content"], **({"reasoning_content": got["reasoning"]} if got["reasoning"] else {})}
            return self.reply(200, {"id": rid, "object": "chat.completion", "created": made, "model": c.model, "choices": [{"index": 0, "message": msg, "finish_reason": r.finish}], "usage": r.usage(), **times()})
        base = {"id": rid, "object": "chat.completion.chunk", "created": made, "model": c.model}
        frame = lambda delta, fin=None, **kw: self.event({**base, "choices": [{"index": 0, "delta": delta, "finish_reason": fin}], **kw})
        self.open_stream()
        frame({"role": "assistant", "content": ""})
        if b.get("return_progress"):
            for done in (0, r.prompt_n):
                self.event({**base, "choices": [], "prompt_progress": {"total": r.prompt_n, "cache": 0, "processed": done, "time_ms": 0}})
        for kind, p in r.run(self.keepalive):
            frame({"reasoning_content" if kind == "reasoning" else "content": p})
        frame({}, r.finish, **times())
        if (b.get("stream_options") or {}).get("include_usage"):
            self.event({**base, "choices": [], "usage": r.usage(), **times()})
        self.event("[DONE]")
        self.close_stream()

    def completions(self, b):
        prompt = b.get("prompt")
        if isinstance(prompt, list) and len(prompt) == 1:
            prompt = prompt[0]
        if not isinstance(prompt, str):
            raise Bad(400, "prompt must be a string")
        r = self.begin(b, prompt, False)
        base = {"id": "cmpl-" + uuid.uuid4().hex[:24], "object": "text_completion", "created": int(time.time()), "model": self.st.c.model}
        if not b.get("stream"):
            text = "".join(p for _, p in r.run())
            return self.reply(200, {**base, "choices": [{"index": 0, "text": text, "logprobs": None, "finish_reason": r.finish}], "usage": r.usage(), "timings": r.timings()})
        self.open_stream()
        for _, p in r.run(self.keepalive):
            self.event({**base, "choices": [{"index": 0, "text": p, "logprobs": None, "finish_reason": None}]})
        self.event({**base, "choices": [{"index": 0, "text": "", "logprobs": None, "finish_reason": r.finish}], "usage": r.usage(), "timings": r.timings()})
        self.event("[DONE]")
        self.close_stream()

    def anthropic_prompt(self, b):
        return self.transcript(b.get("messages"), flat(b.get("system"), self.st.c))

    def messages(self, b):
        if b.get("max_tokens") is None:
            raise Bad(400, "max_tokens: Field required")
        think = (b.get("thinking") or {}).get("type") in ("enabled", "adaptive")
        r = self.begin(b, self.anthropic_prompt(b), think)
        mid, model = "msg_" + uuid.uuid4().hex[:24], self.st.c.model
        stop = lambda: "max_tokens" if r.finish == "length" else "end_turn"
        usage = lambda: {"input_tokens": r.prompt_n - r.cached, "cache_read_input_tokens": r.cached, "cache_creation_input_tokens": 0, "output_tokens": r.out_n}
        head = {"id": mid, "type": "message", "role": "assistant", "model": model}
        kinds = {"reasoning": ("thinking", "thinking_delta", {"type": "thinking", "thinking": "", "signature": ""}), "content": ("text", "text_delta", {"type": "text", "text": ""})}
        if not b.get("stream"):
            blocks = []
            for kind, p in r.run():
                f = kinds[kind][0]
                if not blocks or blocks[-1]["type"] != f:
                    blocks.append(dict(kinds[kind][2]))
                blocks[-1][f] += p
            return self.reply(200, {**head, "content": blocks, "stop_reason": stop(), "stop_sequence": None, "usage": usage(), "timings": r.timings()})
        self.open_stream()
        ev = lambda name, **kw: self.event({"type": name, **kw}, name)
        ev("message_start", message={**head, "content": [], "stop_reason": None, "stop_sequence": None, "usage": {**usage(), "output_tokens": 0}})
        i, now = -1, None
        for kind, p in r.run(self.keepalive):
            if kind != now:
                if now:
                    ev("content_block_stop", index=i)
                i, now = i + 1, kind
                ev("content_block_start", index=i, content_block=kinds[kind][2])
            ev("content_block_delta", index=i, delta={"type": kinds[kind][1], kinds[kind][0]: p})
        if now:
            ev("content_block_stop", index=i)
        ev("message_delta", delta={"stop_reason": stop(), "stop_sequence": None}, usage=usage())
        ev("message_stop")
        self.close_stream()

    def count_tokens(self, b):
        self.reply(200, {"input_tokens": max(1, len(self.anthropic_prompt(b)) // 4)})

    def responses_api(self, b):
        if b.get("previous_response_id") and not b.get("input"):
            raise Bad(400, "this server keeps no responses: previous_response_id needs the history in input")
        inp = b.get("input")
        items = [{"role": "user", "content": inp}] if isinstance(inp, str) else [x if x.get("role") else {"role": "tool", "content": str(x.get("output", x.get("arguments", "")))} for x in inp or [] if isinstance(x, dict)]
        r = self.begin(b, self.transcript(items, flat(b.get("instructions"), self.st.c)), self.thinks(b))
        rid, iid, model, made = "resp_" + uuid.uuid4().hex[:24], "msg_" + uuid.uuid4().hex[:24], self.st.c.model, int(time.time())

        def whole(status, output, done=False):
            u = {"input_tokens": r.prompt_n, "input_tokens_details": {"cached_tokens": r.cached}, "output_tokens": r.out_n, "output_tokens_details": {"reasoning_tokens": r.reason_n}, "total_tokens": r.prompt_n + r.out_n}
            return {"id": rid, "object": "response", "created_at": made, "status": status, "model": model, "output": output, "error": None, "incomplete_details": {"reason": "max_output_tokens"} if status == "incomplete" else None,
                    "instructions": b.get("instructions"), "parallel_tool_calls": True, "tool_choice": "auto", "tools": [], "usage": u if done else None, **({"timings": r.timings()} if done else {})}
        got = {"reasoning": "", "content": ""}
        part = lambda: {"type": "output_text", "text": got["content"], "annotations": []}
        item = lambda status: {"id": iid, "type": "message", "role": "assistant", "status": status, "content": [part()] if status != "in_progress" else []}
        rsn = lambda: {"id": "rs_" + iid[4:], "type": "reasoning", "summary": [{"type": "summary_text", "text": got["reasoning"]}]}
        final = lambda: whole("incomplete" if r.finish == "length" else "completed", ([rsn()] if got["reasoning"] else []) + [item("completed")], True)
        if not b.get("stream"):
            for kind, p in r.run():
                got[kind] += p
            return self.reply(200, final())
        self.open_stream()
        seq = iter(range(1 << 30))
        ev = lambda name, **kw: self.event({"type": name, "sequence_number": next(seq), **kw}, name)
        ev("response.created", response=whole("in_progress", []))
        ev("response.in_progress", response=whole("in_progress", []))
        idx, opened, thinking = 0, False, False
        for kind, p in r.run(self.keepalive):
            if kind == "reasoning":
                if not thinking:
                    thinking = True
                    ev("response.output_item.added", output_index=0, item=rsn())
                    ev("response.reasoning_summary_part.added", item_id=rsn()["id"], output_index=0, summary_index=0, part={"type": "summary_text", "text": ""})
                got[kind] += p
                ev("response.reasoning_summary_text.delta", item_id=rsn()["id"], output_index=0, summary_index=0, delta=p)
                continue
            if not opened:
                if thinking:
                    self.end_reasoning(ev, rsn())
                    idx, thinking = 1, False
                opened = True
                ev("response.output_item.added", output_index=idx, item=item("in_progress"))
                ev("response.content_part.added", item_id=iid, output_index=idx, content_index=0, part=part())
            got[kind] += p
            ev("response.output_text.delta", item_id=iid, output_index=idx, content_index=0, delta=p)
        if thinking:
            self.end_reasoning(ev, rsn())
        if opened:
            ev("response.output_text.done", item_id=iid, output_index=idx, content_index=0, text=got["content"])
            ev("response.content_part.done", item_id=iid, output_index=idx, content_index=0, part=part())
            ev("response.output_item.done", output_index=idx, item=item("completed"))
        f = final()
        ev("response." + f["status"], response=f)
        self.close_stream()

    def end_reasoning(self, ev, rs):
        text = rs["summary"][0]["text"]
        ev("response.reasoning_summary_text.done", item_id=rs["id"], output_index=0, summary_index=0, text=text)
        ev("response.reasoning_summary_part.done", item_id=rs["id"], output_index=0, summary_index=0, part=rs["summary"][0])
        ev("response.output_item.done", output_index=0, item=rs)

    def tokenize(self, b):
        self.reply(200, {"tokens": [int(hashlib.md5(p.encode()).hexdigest()[:4], 16) for p in pieces(str(b.get("content", "")))]})

    # -- NPU
    def npu_model(self, named, kind, any_name=False):
        c = self.st.c
        have = [k for k, v in c.npu.items() if v == kind]
        if not c.npu:
            raise Bad(404, "no NPU models on this server: name them in HALOGEN_NPU_MODELS")
        if named in have or (any_name and have and named not in c.npu):
            self.st.npu_requests += 1
            return named if named in have else have[0]
        raise Bad(404 if named not in c.npu else 400, f"{named} does not answer on this route; loaded for it: {', '.join(have) or 'none'}", code="model_not_found")

    def embeddings(self, b):
        name = self.npu_model(b.get("model"), "embedding")
        inp = b.get("input")
        inp = [inp] if isinstance(inp, (str, dict)) else inp
        if not isinstance(inp, list) or not inp or not all(isinstance(x, (str, dict)) for x in inp):
            raise Bad(400, "input must be text or a list of texts; token ids are not taken")
        dims = b.get("dimensions") or 1024
        if not isinstance(dims, int) or not 32 <= dims <= 1024:
            raise Bad(400, "dimensions must be from 32 to 1024")
        data = []
        for i, x in enumerate(inp):
            x = x if isinstance(x, str) else json.dumps(x)
            v = [0.0] * dims  # a bag of hashed words, so texts that share words come out similar
            for w in re.findall(r"\w+", x.lower()) or [x]:
                rnd = random.Random(w)
                v = [a + rnd.gauss(0, 1) for a in v]
            norm = math.sqrt(sum(a * a for a in v)) or 1
            v = [a / norm for a in v]
            if b.get("encoding_format") == "base64":
                import array
                v = base64.b64encode(array.array("f", v).tobytes()).decode()
            data.append({"object": "embedding", "index": i, "embedding": v})
        n = sum(max(1, len(str(x)) // 4) for x in inp)
        time.sleep(0.03 * len(inp))
        self.reply(200, {"object": "list", "model": name, "data": data, "usage": {"prompt_tokens": n, "total_tokens": n}})

    def rerank(self, b):
        name = self.npu_model(b.get("model"), "rerank")
        docs = [d.get("text", "") if isinstance(d, dict) else str(d) for d in b.get("documents") or []]
        if not docs or not isinstance(b.get("query"), str):
            raise Bad(400, "rerank needs a query and a list of documents")
        q = set(re.findall(r"\w+", b["query"].lower()))
        res = [{"index": i, "relevance_score": round(len(q & set(re.findall(r"\w+", d.lower()))) / max(1, len(q)) * 0.98 + 0.01, 4), **({"document": {"text": d}} if b.get("return_documents") else {})} for i, d in enumerate(docs)]
        res.sort(key=lambda x: -x["relevance_score"])
        self.reply(200, {"model": name, "results": res[:b.get("top_n") or len(res)], "usage": {"total_tokens": sum(len(d) // 4 for d in docs)}})

    def mesh(self, b):
        if not getattr(self.st.c, "mesh", False):
            raise Bad(400, "this model makes no 3D models")
        pictures = b.get("images") or [b.get("image")]
        for p in pictures:
            try:
                ok = base64.b64decode(p, validate=True).startswith(b"\x89PNG")
            except (TypeError, ValueError):
                ok = False
            if not ok:
                raise Bad(400, "image must be a PNG, base64 encoded")
        if "images" in b and b.get("camera_rig") != f"orbit{len(pictures)}":
            raise Bad(400, "images need camera_rig orbit4, orbit6 or orbit8")
        if b.get("resolution", 512) not in (512, 1024):
            raise Bad(400, "resolution must be 512 or 1024")
        time.sleep(float(ENV.get("FAKE_MESH_S") or 0.5))
        self.reply(200, cube_glb(), "model/gltf-binary")

    def images(self, b):
        self.npu_model(b.get("model"), "image", any_name=True)
        if not isinstance(b.get("prompt"), str) or not b["prompt"]:
            raise Bad(400, "prompt is required")
        dot = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
        self.reply(200, {"created": int(time.time()), "data": [{"b64_json": dot}] * int(b.get("n") or 1)})

    def speech(self, body):
        """A package that makes audio, or a voice on the NPU. A tone as long as was asked for."""
        if not isinstance(body.get("input"), str) or not body["input"]:
            raise Bad(400, "input is required")
        if "options" in body:  # the real one would hand it to the package, which doesn't know it
            raise Bad(400, "unknown field: options")
        # A voice halOS lent for this one request has a name of 32 letters.
        voice = body.get("voice")
        if isinstance(voice, str) and re.fullmatch("[0-9a-f]{32}", voice) and voice not in VOICES:
            raise Bad(400, "voice is not registered; upload a recording first")
        LENT.append({"voice": "lent" if voice in VOICES else voice, "instructions": body.get("instructions")})
        seconds = min(float(body.get("seconds") or 8), 30)
        rate = 8000
        tone = b"".join(struct.pack("<h", int(6000 * math.sin(i * (2 + i // rate % 5) * 0.11))) for i in range(int(rate * seconds)))
        head = b"RIFF" + struct.pack("<I", 36 + len(tone)) + b"WAVEfmt " + struct.pack("<IHHIIHH", 16, 1, 1, rate, rate * 2, 2, 16) + b"data" + struct.pack("<I", len(tone))
        time.sleep(float(ENV.get("FAKE_AUDIO_S", "1")))
        self.reply(200, head + tone, "audio/wav")

    def voice_add(self, raw):
        """A recording to copy a voice from, as a voice package takes it."""
        named = re.search(rb'name="id"\r\n\r\n([^\r\n]+)', raw)
        sound = raw.partition(b"Content-Type: audio/wav\r\n\r\n")[2]
        if not named or not sound.startswith(b"RIFF"):
            raise Bad(400, "id and a non-empty file are required")
        VOICES[named.group(1).decode()] = len(sound)
        self.reply(200, {"id": named.group(1).decode()})

    def voice_remove(self, body):
        if VOICES.pop(body.get("id"), None) is None:
            raise Bad(400, "voice is not registered")
        self.reply(200, {"id": body["id"], "removed": True})

    def transcribe(self, raw):
        named = re.search(rb'name="model"\r\n(?:[^\r\n]+\r\n)*\r\n([^\r\n]*)', raw)
        named = named.group(1).decode() if named else None
        if getattr(self.st.c, "writes_down", False):
            if named not in (None, self.st.c.model):
                raise Bad(404, f"model {named} is not served here", "not_found_error")
        else:
            self.npu_model(named, "asr", any_name=True)
        if b"RIFF" not in raw[:4096]:
            raise Bad(400, "file must be a WAV file, PCM or float")
        text = f"This is a made-up transcript of a recording of {len(raw)} bytes."
        plain = re.search(rb'name="response_format"\r\n\r\ntext', raw)
        self.reply(200, text + "\n" if plain else {"text": text}, "text/plain; charset=utf-8" if plain else "application/json")


VOICES, LENT = {}, []
GETS = {"/v1/models": Handler.models, "/metrics": Handler.metrics, "/cache": Handler.cache, "/slots": Handler.slots, "/props": Handler.props,
        "/halogen/handles": lambda h: h.reply(200, {"handles": []}),
        # Only the stand-in has this, for the tests: what it holds, and what it was asked to speak with.
        "/v1/stand-in/voices": lambda h: h.reply(200, {"held": len(VOICES), "asked": LENT[-8:]})}
def cube_glb():
    """A small real .glb: a cube with its picture inside the file, as the engine's are."""
    faces = [((0, 0, 1), (1, 0, 0), (0, 1, 0)), ((0, 0, -1), (-1, 0, 0), (0, 1, 0)), ((1, 0, 0), (0, 0, -1), (0, 1, 0)),
             ((-1, 0, 0), (0, 0, 1), (0, 1, 0)), ((0, 1, 0), (1, 0, 0), (0, 0, -1)), ((0, -1, 0), (1, 0, 0), (0, 0, 1))]
    pos, nor, uv, ind = [], [], [], []
    for i, (n, u, v) in enumerate(faces):
        for s, t in ((-1, -1), (1, -1), (1, 1), (-1, 1)):
            pos += [(n[k] + s * u[k] + t * v[k]) / 2 for k in range(3)]
            nor += n
            uv += [(s + 1) / 2, (1 - t) / 2]
        ind += [4 * i + k for k in (0, 1, 2, 0, 2, 3)]

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    pixels = b"".join(b"\0" + b"".join(bytes((220, 90, 40) if (x // 4 + y // 4) % 2 else (240, 220, 180)) for x in range(16)) for y in range(16))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 16, 16, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b"")
    parts = [struct.pack(f"<{len(pos)}f", *pos), struct.pack(f"<{len(nor)}f", *nor), struct.pack(f"<{len(uv)}f", *uv), struct.pack(f"<{len(ind)}H", *ind), png]
    views, blob = [], b""
    for p in parts:
        views.append({"buffer": 0, "byteOffset": len(blob), "byteLength": len(p)})
        blob += p + b"\0" * (-len(p) % 4)
    doc = {"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
           "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}, "indices": 3, "material": 0}]}],
           "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0, "roughnessFactor": 0.8}}],
           "textures": [{"source": 0}], "images": [{"bufferView": 4, "mimeType": "image/png"}], "buffers": [{"byteLength": len(blob)}], "bufferViews": views,
           "accessors": [{"bufferView": 0, "componentType": 5126, "count": 24, "type": "VEC3", "min": [-0.5] * 3, "max": [0.5] * 3},
                         {"bufferView": 1, "componentType": 5126, "count": 24, "type": "VEC3"}, {"bufferView": 2, "componentType": 5126, "count": 24, "type": "VEC2"},
                         {"bufferView": 3, "componentType": 5123, "count": 36, "type": "SCALAR"}]}
    text = json.dumps(doc).encode()
    text += b" " * (-len(text) % 4)
    body = struct.pack("<I", len(text)) + b"JSON" + text + struct.pack("<I", len(blob)) + b"BIN\0" + blob
    return b"glTF" + struct.pack("<II", 2, 12 + len(body)) + body


POSTS = {"/v1/chat/completions": Handler.chat, "/v1/completions": Handler.completions, "/v1/messages": Handler.messages, "/v1/messages/count_tokens": Handler.count_tokens, "/v1/responses": Handler.responses_api,
         "/v1/embeddings": Handler.embeddings, "/v1/rerank": Handler.rerank, "/v1/audio/transcriptions": Handler.transcribe, "/v1/audio/speech": Handler.speech, "/v1/audio/voices": Handler.voice_add, "/v1/audio/voices/remove": Handler.voice_remove, "/v1/images/generations": Handler.images, "/v1/3d/generations": Handler.mesh, "/tokenize": Handler.tokenize}


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 128

    def __init__(self, addr, st):
        self.st = st
        self.address_family = socket.AF_INET6 if ":" in addr[0] else socket.AF_INET
        super().__init__(addr, Handler)


def load(c, seconds):
    steps = [("compiling the Loom program", 1.0)] if c.loom else [("pinning weights", .45), ("preparing the weights layer by layer", .75), ("reserving working memory", .85), ("reserving the KV pool", 1.0)]
    done = 0.0
    for name, end in steps:
        say(f"startup: {name} ({time.time() - START:.1f}s)")
        time.sleep(max(0, (end - done) * seconds))
        done = end
    if not c.loom:
        say(f"kv pool: {c.pool} positions, {c.slots} slot(s), device memory {c.used_gib:.1f} GiB")
    if c.npu:
        say(f"halogen npu: serving {', '.join(c.npu)}")
    say(f"startup: ready ({time.time() - START:.1f}s)", f"halogen: engine listening after {round(time.time() - START)}s", f"halogen: engine watchdog on, {ENV.get('HALOGEN_ENGINE_WATCHDOG_S') or 180}s of silence takes the container down")


def main():
    if len(sys.argv) > 1 and sys.argv[1] in ("-h", "--help"):
        return print(__doc__)

    def stop(*_):
        say("halogen: stop requested; shutting down", err=True)
        os._exit(0)  # as the real image: a stop that was asked for is a clean exit
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    say(f"halogen: version {VERSION} (stand-in, no GPU)")
    c = prepare()
    st = State(c)
    crash = ENV.get("FAKE_CRASH_S")
    if crash:
        after, _, how = crash.partition(":")

        def die_later():
            time.sleep(float(after))
            if how == "oom":
                os.kill(os.getpid(), signal.SIGKILL)
            say("Memory access fault by GPU node-1 (Agent handle: 0x55d0c8). Reason: Page not present or supervisor privilege.", f"halogen: a component exited (rc={how or 1}); shutting down", err=True)
            os._exit(int(how or 1))
        threading.Thread(target=die_later, daemon=True).start()
    addrs = [(a.rpartition(":")[0].strip("[]"), int(a.rpartition(":")[2])) for a in ENV.get("FAKE_LISTEN", "127.0.0.1:%d" % number("HALOGEN_API_PORT", number("LOOM_PORT", number("LLAMA_ARG_PORT", 8731)))).split(",") if a]
    seconds = float(ENV.get("FAKE_LOAD_S") or 6)
    refuse = ENV.get("FAKE_LOAD_REFUSE") == "1"
    if refuse:
        load(c, seconds)
    try:
        servers = [Server(a, st) for a in addrs]
    except OSError as e:
        die(1, f"serve_api: cannot listen: {e.strerror}")
    for s in servers:
        threading.Thread(target=s.serve_forever, daemon=True).start()
    if not refuse:
        load(c, seconds)
    st.ready.set()
    say(f"serve_api: {c.model} on port {number("HALOGEN_API_PORT", number("LOOM_PORT", 8731))}, context {c.ctx}, {c.slots} slot(s)" + (", API key required" if c.keys else ""))
    threading.Event().wait()


if __name__ == "__main__":
    main()
