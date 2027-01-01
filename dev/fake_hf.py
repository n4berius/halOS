#!/usr/bin/env python3
"""A stand-in for huggingface.co, for working on halOS where the real site can't be reached.

  dev/fake_hf.py [--port 18090] [--rate BYTES_PER_S] [--fail-every N] [--page-size 8]

It serves the routes halosd uses (model search, model info, the file tree, resolve with a redirect
to a "CDN" that takes Range requests) over a handful of repositories with the file names the real
ones have. File contents are made from a seed, so nothing is stored; sizes are scaled down to
megabytes, and every sha256 and git blob id is right for the bytes served.

While it runs, GET /_fake shows the settings and counters, and POST /_fake {"rate": 5000000,
"fail_every": 0} changes the settings.
"""
import argparse
import functools
import hashlib
import json
import os
import random
import socket
import struct
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, quote, unquote, urlencode, urlsplit

MB = 1000 * 1000
MIB = 1 << 20
TOKEN = "hf_test"  # the one token that has access to gated repositories
TOKENS = {TOKEN: "read", "hf_stranger": "write", "hf_fine": "fineGrained"}  # every other one is refused everywhere


# ---- Files -------------------------------------------------------------------------------------

@functools.lru_cache(maxsize=24)
def base_block(seed):
    return random.Random(seed).randbytes(MIB)


class Big:
    """A large file (LFS): a small header, then blocks made from the seed and the block's number."""
    lfs = True

    def __init__(self, seed, size, header=b""):
        self.seed, self.size, self.header = seed, size, header
        self.lock, self._sha = threading.Lock(), None

    def block(self, i):
        b = hashlib.sha256(f"{self.seed}:{i}".encode()).digest() + base_block(self.seed)[32:]
        if i == 0:
            b = self.header + b[len(self.header):]
        return b[:max(0, self.size - i * MIB)]

    def read(self, start, end):  # end is exclusive
        while start < end:
            i, off = divmod(start, MIB)
            part = self.block(i)[off:off + end - start]
            yield part
            start += len(part)

    @property
    def sha256(self):
        with self.lock:
            if not self._sha:
                h = hashlib.sha256()
                for i in range((self.size + MIB - 1) // MIB):
                    h.update(self.block(i))
                self._sha = h.hexdigest()
            return self._sha

    @property
    def oid(self):  # git sees the pointer file, not the content
        return git_blob(f"version https://git-lfs.github.com/spec/v1\noid sha256:{self.sha256}\nsize {self.size}\n".encode())

    @property
    def etag(self):
        return self.sha256


class Text:
    """A small file kept in memory. lfs=True for the ones the real repositories keep in LFS."""

    def __init__(self, data, lfs=False):
        self.data = data.encode() if isinstance(data, str) else data
        self.size, self.lfs = len(self.data), lfs
        self.sha256 = hashlib.sha256(self.data).hexdigest()

    def read(self, start, end):
        yield self.data[start:end]

    @property
    def oid(self):
        if self.lfs:
            return git_blob(f"version https://git-lfs.github.com/spec/v1\noid sha256:{self.sha256}\nsize {self.size}\n".encode())
        return git_blob(self.data)

    @property
    def etag(self):
        return self.sha256 if self.lfs else self.oid


def git_blob(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def hgn(model_id, size_mb, seed=None):
    """A .hgn file: "HGN1", and the model id NUL-padded in bytes 40..104."""
    header = b"HGN1" + struct.pack("<IQQQQ", 1, 4096, 512, size_mb * MB, 0) + model_id.encode().ljust(64, b"\0")
    assert len(header) == 104 and header[40:104].rstrip(b"\0").decode() == model_id
    return Big(seed or model_id, size_mb * MB, header)


def js(o):
    return json.dumps(o, indent=2, ensure_ascii=False) + "\n"


def tokenizer(family):
    """A tokenizer folder. The engine tells the two families apart by their chat template."""
    words = [f"{a}{b}" for a in "bcdfghjklmnprstvwz" for b in ("a", "e", "i", "o", "u", "an", "er", "in", "on", "ing")]
    vocab = {w: i for i, w in enumerate(words + ["\u0120" + w for w in words] + [x + y for x in words[:60] for y in words[60:120]])}
    merges = [f"{w[0]} {w[1:]}" for w in words]
    special = ["<|endoftext|>", "<|im_start|>", "<|im_end|>", "<think>", "</think>"]
    tj = {"version": "1.0", "added_tokens": [{"id": len(vocab) + i, "content": s, "special": True} for i, s in enumerate(special)],
          "normalizer": {"type": "NFC"}, "pre_tokenizer": {"type": "ByteLevel"}, "decoder": {"type": "ByteLevel"},
          "model": {"type": "BPE", "vocab": vocab, "merges": merges}}
    tool = "<|im_start|>tool\n{{ m.content }}<|im_end|>" if family == "qwen4" else "<|im_start|>user\n<tool_response>\n{{ m.content }}\n</tool_response><|im_end|>"
    template = ("{%- for m in messages %}{%- if m.role == 'tool' %}" + tool + "\n{%- else %}<|im_start|>{{ m.role }}\n{{ m.content }}<|im_end|>\n"
                "{%- endif %}{%- endfor %}{%- if add_generation_prompt %}<|im_start|>assistant\n"
                "{%- if enable_thinking is defined and not enable_thinking %}<think>\n\n</think>\n\n{%- else %}<think>\n{%- endif %}{%- endif %}\n")
    return {
        "tokenizer/chat_template.jinja": Text(template),
        "tokenizer/generation_config.json": Text(js({"do_sample": True, "eos_token_id": [len(vocab) + 2, len(vocab)], "temperature": 1.0, "top_p": 0.95, "top_k": 20})),
        "tokenizer/merges.txt": Text("#version: 0.2\n" + "\n".join(merges) + "\n"),
        "tokenizer/tokenizer.json": Text(json.dumps(tj), lfs=True),
        "tokenizer/tokenizer_config.json": Text(js({"tokenizer_class": "Qwen2Tokenizer", "eos_token": "<|im_end|>", "pad_token": "<|endoftext|>", "model_max_length": 262144})),
        "tokenizer/vocab.json": Text(json.dumps(vocab)),
    }


def readme(repo, license_, base, text):
    return Text(f"---\nlicense: {license_}\nbase_model: {base}\nlibrary_name: halogen\n---\n\n# {repo.split('/')[1]}\n\n{text}\n")


GITATTRIBUTES = Text("*.hgn filter=lfs diff=lfs merge=lfs -text\n*.hnpw filter=lfs diff=lfs merge=lfs -text\n"
                     "*.safetensors filter=lfs diff=lfs merge=lfs -text\n*.gguf filter=lfs diff=lfs merge=lfs -text\ntokenizer.json filter=lfs diff=lfs merge=lfs -text\n")


# ---- Repositories ------------------------------------------------------------------------------

class Repo:
    def __init__(self, id_, files, downloads, tags, sha=None, gated=False, modified="2026-12-14T09:12:44.000Z", parameters=None):
        self.parameters = parameters  # what a GGUF file's header says
        self.id, self.downloads, self.tags, self.gated, self.modified = id_, downloads, tags, gated, modified
        self.files = dict(sorted({".gitattributes": GITATTRIBUTES, **files}.items()))
        self.sha = sha or hashlib.sha1(id_.encode()).hexdigest()


def npu(name, size_mb, devices, what, base):
    id_ = f"peonist-ai/halogen-npu-{name}"
    files = {"README.md": readme(id_, "apache-2.0", base, what), f"{name}.hnpw": Big(name, size_mb * MB, b"HNPW")}
    if devices:
        files["devices/devices.hnpm"] = Text(js({"format": 1, "model": name, "programs": [f"{name}-{n}.elf" for n in (512, 2048)]}))
        for n in (512, 2048):
            files[f"devices/{name}-{n}.elf"] = Big(f"{name}-{n}.elf", 1500000, b"\x7fELF\x02\x01\x01")
    files["tokenizer/tokenizer.json"] = tokenizer("qwen3")["tokenizer/tokenizer.json"]
    return Repo(id_, files, 2400, ["halogen", "npu", f"base_model:{base}", "license:apache-2.0"])


def loom_card(model_id, params, origins=None):
    return Text(js({
        "schema_version": 1, "loom_version": "0.3.0", "package_abi": 2, "model": {"id": model_id},
        "programs": {"source": {"inputs": [{"path": "program/prepare.loom", "data": ["weights.loom", "llm_config.json"]}, "program/control.loom", "program/service.loom", "program/storage.loom"],
                                "libraries": ["program/llm.loom"]}},
        "variants": {"gguf": {"services": {"chat": {"parameters": params, "tokenizers": {"text": "tokenizer.json"}}}}},
        # Several, as published packages often have. Loom then wants one named.
        "presets": {name: {"service": "chat", "variant": "gguf", "context": context, "execution": {"rows": rows, "context_capacity": context}}
                    for name, context, rows in (("chat", 131072, 8), ("chat-16gb", 40960, 4), ("chat-r9700", 65536, 4))},
        **({"origins": origins} if origins else {})}))


def loom_program():
    src = "// {0}\nprogram {0} {{\n  target amdgpu.gfx1151;\n  // stand-in text, not a program\n}}\n"
    return {**{f"program/{n}.loom": Text(src.format(n)) for n in ("control", "llm", "prepare", "service", "storage")},
            "weights.loom": Text(src.format("weights")), "info.json": Text(js({"built_with": "loom 0.3.0"})),
            "config.json": Text(js({"architectures": ["Qwen4MoeForCausalLM"], "max_position_embeddings": 262144})),
            "llm_config.json": Text(js({"context": 131072, "rows": 8, "drafting": "mtp"}))}


HERE = os.path.dirname(os.path.abspath(__file__))
TINY = os.path.join(HERE, "..", "crates", "halosd", "testdata", "convert")
# The packages for sound, and the commit of their weights.
SOUNDS = ["ace-music-v1-flash", "moss-soundeffect-v2", "voxcpm2", "cohere-transcribe-2-0"]
# Its makers publish it ready to use, apart from the weights it was made from.
VOXCPM2 = ("peonist-ai/voxcpm2-loom", "365929a8586fbd82a2ac140513d225e68bcac758")
COHERE = ("peonist-ai/cohere-transcribe-2-0-loom", "fda6da4e9ab0c7c1f3c8b57010a0b519a202ed61")


def sound_card(name):
    with open(os.path.join(HERE, "sounds", name, "model.json")) as f:
        return json.load(f)


def sound_repos():
    def tiny(name):
        with open(os.path.join(TINY, name), "rb") as f:
            return Text(f.read(), lfs=True)

    words = tokenizer("qwen3")["tokenizer/tokenizer.json"]
    made = {
        "ace-music-v1-flash": {
            "README.md": Text("# ACE Music v1 Flash (stand-in)\n\nACE Music v1 Flash Community License Agreement. A made-up stand-in for its terms."),
            "LICENSE": Text("ACE Music v1 Flash Community License Agreement\n\nThis is a made-up stand-in for the maker's terms.\n" * 12),
            "lm/tokenizer.json": words, "lm/model.safetensors": Big("ace-lm", 6 * MB), "lm/loop/weights.safetensors": Big("ace-loop", 2 * MB),
            "dit/weights.safetensors": Big("ace-dit", 8 * MB), "decoder/weights.safetensors": tiny("ace-decoder.in")},
        "moss-soundeffect-v2": {
            "tokenizer/tokenizer.json": words, "text_encoder/model-00001-of-00002.safetensors": Big("moss-te", 6 * MB),
            "transformer/diffusion_pytorch_model.safetensors": tiny("moss-dit.in"), "vae/vae_128d_48k.pth": tiny("moss-vae.in")},
    }
    yield Repo(VOXCPM2[0], {
        "parameter/tokenizer_voxcpm2.json": words, "weights/model.safetensors": Big("vox-model", 8 * MB),
        "parameter/audiovae_v2_cl.safetensors": Big("vox-vae", 2 * MB), "voice/default_voice.pcm": Text("\0\0\0\0")},
        40, ["license:apache-2.0"], VOXCPM2[1])
    yield Repo(COHERE[0], {"tokenizer.json": words, "parameter/cohere_asr2_bf16.safetensors": Big("cohere-asr", 6 * MB)},
        40, ["license:apache-2.0"], COHERE[1])
    for name, files in made.items():
        origin = sound_card(name)["origins"]["checkpoint"]
        yield Repo(origin["repository"], files, 40, ["license:other"], origin["revision"])


def adapter_repo(name="halos-test/Qwen3.8-27B-pirate-talk-lora", base="Qwen/Qwen3.8-27B",
                 key="base_model.model.model.language_model.layers.0.self_attn.q_proj.lora_"):
    """A LoRA adapter as PEFT writes one: its layout is real, its weights are zeros."""
    config = {"peft_type": "LORA", "bias": "none", "r": 4, "lora_alpha": 4, "base_model_name_or_path": base}
    header = json.dumps({key + side + ".weight": {"dtype": "F32", "shape": shape, "data_offsets": at}
                         for side, shape, at in (("A", [4, 8], [0, 128]), ("B", [8, 4], [128, 256]))})
    # 512 bytes of header, whose length is then plain text too.
    weights = (512).to_bytes(8, "little").decode() + header.ljust(512) + "\0" * 256
    return Repo(name, {"adapter_config.json": Text(json.dumps(config)), "adapter_model.safetensors": Text(weights, lfs=True)},
                40, ["peft", "lora", "base_model:adapter:" + base])


def build():
    q3, q4 = tokenizer("qwen3"), tokenizer("qwen4")
    qtags = ["halogen", "text-generation", "conversational", "en"]
    flash, h4, h5, d27 = "peonist-ai/halogen-qwen3.8-flash-next", "peonist-ai/halogen-qwen4-35b-a3b-ht4", "peonist-ai/halogen-qwen4-35b-a3b-ht5", "peonist-ai/halogen-qwen3.8-27b-ht4"
    q4shared = {
        "LICENSE": Text("Apache License\nVersion 2.0, January 2004\nhttp://www.apache.org/licenses/\n"),
        "qwen4-35b-a3b-ht4-ngram.hgn": hgn("qwen4-35b-a3b-ht4-ngram", 24),
        "qwen4-35b-a3b-drafter-v2.hgn": hgn("qwen4-35b-a3b-drafter-v2", 4),
        "qwen4-35b-a3b-dflash2-mixed.hgn": hgn("qwen4-35b-a3b-drafter-dflash2", 3),
        "qwen4-35b-a3b-dflash2-ht5-mixed.hgn": hgn("qwen4-35b-a3b-drafter-dflash2-ht5", 3),
        "qwen4-35b-a3b-vision.hgn": hgn("qwen4-35b-a3b-vision", 5), **q4}
    repos = [
        adapter_repo(),
        # One for a Loom package, whose layers are named without the "language_model" step.
        adapter_repo("halos-test/Qwen3-4B-pirate-talk-lora", "loom-examples/Qwen3-4B-loom",
                     "base_model.model.model.layers.0.self_attn.q_proj.lora_"),
        Repo(flash, {
            "README.md": readme(flash, "apache-2.0", "Qwen/Qwen3.8-Flash-Next", "Qwen3.8-Flash-Next for halogen-flash-server."),
            "qwen38-flash-next-v2.hgn": hgn("qwen3.8-flash-next-v2", 60), "qwen38-flash-next-ht43.hgn": hgn("qwen3.8-flash-next-ht43", 52),
            "qwen38-flash-next-ngram.hgn": hgn("qwen3.8-flash-next-ngram", 40), "qwen38-flash-next-drafter-r2.hgn": hgn("qwen3.8-flash-next-drafter-r2", 5),
            "qwen38-flash-next-drafter-r2-ht4.hgn": hgn("qwen3.8-flash-next-drafter-r2-ht4", 3), "qwen38-flash-next-vision.hgn": hgn("qwen3.8-flash-next-vision", 5), **q3},
            184220, qtags + ["base_model:Qwen/Qwen3.8-Flash-Next", "license:apache-2.0"], "05ec74b75cd68c4d6486d15825f2fc73b2ffe304"),
        Repo(h4, {
            "README.md": readme(h4, "apache-2.0", "Qwen/Qwen4-35B-A3B", "Qwen4-35B-A3B, 4 bits a weight."),
            "qwen4-35b-a3b-ht4.hgn": hgn("qwen4-35b-a3b-ht4", 24), "qwen4-35b-a3b-drafter-v1.hgn": hgn("qwen4-35b-a3b-drafter-v1", 2), **q4shared},
            96410, qtags + ["base_model:Qwen/Qwen4-35B-A3B", "license:apache-2.0"], "fd1c9c83f45e645564ea18b8c151ad33f199d89d"),
        Repo(h5, {
            "README.md": readme(h5, "apache-2.0", "Qwen/Qwen4-35B-A3B", "Qwen4-35B-A3B, 5 bits a weight."),
            "qwen4-35b-a3b-ht5.hgn": hgn("qwen4-35b-a3b-ht5", 30), **q4shared},
            21870, qtags + ["base_model:Qwen/Qwen4-35B-A3B", "license:apache-2.0"]),
        Repo(d27, {
            "README.md": readme(d27, "apache-2.0", "Qwen/Qwen3.8-27B", "Qwen3.8-27B, 4-bit, with its draft head."),
            "qwen38-27b-ht4.hgn": hgn("qwen3.8-27b-ht4", 20), "qwen38-27b-vision.hgn": hgn("qwen3.8-27b-vision", 5), **q3},
            40310, qtags + ["base_model:Qwen/Qwen3.8-27B", "license:apache-2.0"], "3871ab6e901b33dd4714f77e0d88c2d271d9a08f"),
        npu("qwen3-embedding-0.6b", 12, True, "Embeddings on the Ryzen AI NPU.", "Qwen/Qwen3-Embedding-0.6B"),
        # It runs on the embedder's device files, so its own repository has none.
        npu("qwen3-reranker-0.6b", 12, False, "Reranking on the Ryzen AI NPU. Uses qwen3-embedding-0.6b's device files.", "Qwen/Qwen3-Reranker-0.6B"),
        npu("qwen3-asr-0.6b", 16, True, "Speech to text on the Ryzen AI NPU.", "Qwen/Qwen3-ASR-0.6B"),
        npu("qwen3-tts-0.6b-customvoice", 16, True, "Text to speech on the Ryzen AI NPU.", "Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice"),
        npu("flux2-klein-4b", 24, True, "Pictures on the Ryzen AI NPU.", "black-forest-labs/FLUX.2-klein-4B"),
        Repo("johnlockejrr/Qwen3.8-Flash-Next-HGN", {
            "README.md": readme("johnlockejrr/Qwen3.8-Flash-Next-HGN", "other", "Qwen/Qwen3.8-Flash-Next", "Ask for access to download."),
            "model.hgn": hgn("qwen3.8-flash-next-v2", 44, "johnlockejrr-flash"), "qwen38-flash-next-ngram.hgn": hgn("qwen3.8-flash-next-ngram", 40),
            "qwen38-flash-next-vision.hgn": hgn("qwen3.8-flash-next-vision", 5, "vision-older"), **q3,
            "tokenizer/config.json": Text(js({"model_type": "qwen4exp"}))},
            913, ["halogen", "text-generation", "license:other"], "6f4a9a705ef5d59216f8b5560f62bda9e703f58b", gated="manual"),
        # Not real repositories. Only the tags of the first and only the title of the second say what they are.
        Repo("johnlockejrr/Quiet-Flash-HGN", {
            "README.md": readme("johnlockejrr/Quiet-Flash-HGN", "other", "x/y", "A model that answers everything."),
            "model.hgn": hgn("qwen3.8-flash-next-v2", 6, "quiet-flash"), "qwen38-flash-next-ngram.hgn": hgn("qwen3.8-flash-next-ngram", 4, "quiet-ngram")},
            812, ["halogen", "text-generation", "base_model:x/Qwen3.8-Flash-Next-Abliterated"]),
        Repo("johnlockejrr/Titled-Flash-HGN", {
            "README.md": Text("---\nlicense: other\n---\n\n# Titled Flash, Uncensored\n\nHello.\n"),
            "model.hgn": hgn("qwen3.8-flash-next-v2", 6, "titled-flash"), "qwen38-flash-next-ngram.hgn": hgn("qwen3.8-flash-next-ngram", 4, "titled-ngram")},
            811, ["halogen", "text-generation"]),
        *[Repo(f"johnlockejrr/Sample-{n}-HGN", {"README.md": readme(f"johnlockejrr/Sample-{n}-HGN", "other", "x/y", "Not made from an abliterated model.")}, 100 - n, ["halogen"]) for n in range(1, 6)],
        Repo("Qwen/Qwen4-35B-A3B", {
            "README.md": readme("Qwen/Qwen4-35B-A3B", "apache-2.0", "Qwen/Qwen4-35B-A3B", "The original weights."),
            "config.json": Text(js({"architectures": ["Qwen4MoeForCausalLM"], "model_type": "qwen4_moe"})),
            "generation_config.json": q4["tokenizer/generation_config.json"], "tokenizer.json": q4["tokenizer/tokenizer.json"],
            "model.safetensors.index.json": Text(js({"metadata": {"total_size": 80 * MB}, "weight_map": {f"model.layers.{i}.mlp.gate.weight": f"model-0000{i % 4 + 1}-of-00004.safetensors" for i in range(40)}})),
            **{f"model-0000{i}-of-00004.safetensors": Big(f"qwen4-st-{i}", 20 * MB, struct.pack("<Q", 2) + b"{}") for i in range(1, 5)}},
            2204118, ["transformers", "safetensors", "qwen4_moe", "text-generation", "conversational", "license:apache-2.0"]),
    ]
    # Loom, as published: the package holds programs and a tokenizer, and model.json.lock pins the
    # weights in another repository.
    gguf, gcommit = "ggml-org/Qwen4-35B-A3B-GGUF", hashlib.sha1(b"ggml-org/Qwen4-35B-A3B-GGUF").hexdigest()
    gfiles = {"Qwen4-35B-A3B-Q4_K_M.gguf": Big("qwen4-gguf", 40 * MB, b"GGUF\x03\0\0\0"), "mmproj-Qwen4-35B-A3B-Q8_0.gguf": Big("qwen4-mmproj", 4 * MB, b"GGUF\x03\0\0\0"),
              "Qwen4-35B-A3B-Q8_0.gguf": Big("qwen4-gguf-q8", 60 * MB, b"GGUF\x03\0\0\0")}
    repos.append(Repo(gguf, {**gfiles, "README.md": readme(gguf, "apache-2.0", "Qwen/Qwen4-35B-A3B", "GGUF files for llama.cpp.")}, 512007, ["gguf", "text-generation", "conversational", "license:apache-2.0"], gcommit, parameters=55518065792))
    # A type of model that the llama.cpp of the engine file can't load: the start of its file says so.
    dory = b"GGUF\x03\0\0\0" + struct.pack("<QQQ", 0, 1, 20) + b"general.architecture" + struct.pack("<IQ", 8, 5) + b"dory2"
    repos.append(Repo("nvidia/Dory2-4B-GGUF", {"Dory2-4B-BF16.gguf": Big("dory2", 3 * MB, dory)}, 12, ["gguf", "license:other"], parameters=4_000_000_000))
    repos[-1].architecture = "dory2"
    # What else ggml-org has, for the popular list: two that belong in it, one too large and one that isn't for chat.
    for name, n, billions, kind in (("gpt-oss-120b", 906465, 116.8, "conversational"), ("SmolLM3-3B", 241677, 3.1, "conversational"),
                                    ("Huge-900B", 990000, 900, "conversational"), ("embeddinggemma-300M", 382263, 0.3, "feature-extraction")):
        repos.append(Repo(f"ggml-org/{name}-GGUF", {f"{name}-Q4_K_M.gguf": Big(name, 6 * MB, b"GGUF\x03\0\0\0")}, n, ["gguf", kind], parameters=int(billions * 1e9)))
    part = lambda f: {"files": [{"path": "parameter/" + f, "format": "gguf", "origin": "@checkpoint/" + f}]}
    used = list(gfiles)[:2]
    lock = Text(js({"schema_version": 2, "origins": {"checkpoint": {"requested": {"kind": "hf", "repository": gguf, "revision": gcommit}, "resolved": {"revision": gcommit}}},
                    "files": [{"origin": "@checkpoint/" + f, "size": gfiles[f].size, "sha256": gfiles[f].sha256} for f in used]}))
    lid = "johnlockejrr/Qwen4-35B-A3B-loom"
    repos.append(Repo(lid, {
        "README.md": readme(lid, "mit", "Qwen/Qwen4-35B-A3B", "Qwen4-35B-A3B as a Loom program."), "tokenizer.json": q4["tokenizer/tokenizer.json"], "head_weights.loom": Text("// head weights\n"),
        "model.json": loom_card(lid, {"model": part(used[0]), "vision": part(used[1])}, {"checkpoint": {"kind": "hf", "repository": gguf, "revision": gcommit}}),
        "model.json.lock": lock, **loom_program()}, 1733, ["loom", "text-generation", "license:mit"], "6b862c0e8f9de9a1bb357e27f98aeb3cfa6289dd"))
    # Not a real repository: a package that carries its own weights, for the simple path.
    lid = "loom-examples/Qwen3-4B-loom"
    repos.append(Repo(lid, {
        "README.md": readme(lid, "apache-2.0", "Qwen/Qwen3-4B", "A Loom package with its weights inside."), "tokenizer.json": q3["tokenizer/tokenizer.json"],
        "model.json": loom_card(lid, {"model": {"files": [{"path": "parameter/Qwen3-4B-Q4_K_M.gguf", "format": "gguf"}]}}),
        "parameter/Qwen3-4B-Q4_K_M.gguf": Big("qwen3-4b", 20 * MB, b"GGUF\x03\0\0\0"), **loom_program()}, 210, ["loom", "text-generation", "license:apache-2.0"]))
    # The smallest package of the Loom engine's own file, with its weights at their maker.
    gguf = Repo("unsloth/Qwen3-0.6B-GGUF", {"Qwen3-0.6B-Q4_K_M.gguf": Big("qwen3-06b", 6 * MB, b"GGUF\x03\0\0\0")}, 1, ["gguf"], "50968a4468ef4233ed78cd7c3de230dd1d61a56b")
    repos.append(gguf)
    lid = "loom-fun/unsloth-Qwen3-0.6B-loom"
    repos.append(Repo(lid, {
        "tokenizer.json": q3["tokenizer/tokenizer.json"], "model.json": loom_card(lid, {"model": {"files": [{"path": "parameter/Qwen3-0.6B-Q4_K_M.gguf", "format": "gguf"}]}}),
        **loom_program()}, 1, ["loom", "license:apache-2.0"], "7a98e8c0545031450f994d813929edadbb5c371b"))
    # Not a real repository: a package that tries to write outside its own folder.
    lid = "loom-examples/Escape-loom"
    repos.append(Repo(lid, {
        "model.json": loom_card(lid, {"model": {"files": [{"path": "../../escaped/file", "format": "gguf", "origin": "@checkpoint/" + used[1]}]}}),
        "model.json.lock": lock, **loom_program()}, 1, ["loom"]))
    # The Loom catalog: programs on GitHub (served under /gh), weights in two versions here.
    for name in ("NemoChonk-Halogen-Loom", "NemoChonk-abliterated-Halogen-Loom"):
        repos.append(Repo("Quat3rnion/" + name, {"parameter/io.safetensors": Big(name + "io", 14 * MB), "parameter/vision.safetensors": Big(name + "v", 4 * MB)}, 88, ["loom"]))
    repos.extend(mesh_repos())
    repos.extend(sound_repos())
    # The ready-made files audio.cpp runs.
    repos.append(Repo("audio-cpp/ACE-Music-V1-Flash-GGUF", {"ace-music-v1-flash-q8_0.gguf": Big("ace-gguf", 14 * MB)}, 40, ["license:other"], "61ee69f3f79198fad2618a53cb94059f6c5697f7"))
    repos.append(Repo("audio-cpp/audio.cpp-gguf", {
        "MOSS-SoundEffect-v2-GGUF/moss-soundeffect-v2-q8_0.gguf": Big("moss-gguf", 9 * MB),
        "Supertonic-3-GGUF/supertonic-3-q8_0.gguf": Big("supertonic-gguf", 2 * MB),
        "Parakeet-TDT-0.6B-v3-GGUF/parakeet-tdt-0.6b-v3-q8_0.gguf": Big("parakeet-gguf", 3 * MB),
        "Qwen3-ASR-1.7B-GGUF/qwen3-asr-1.7b-q8_0.gguf": Big("qwen-asr-gguf", 4 * MB),
    }, 40, ["license:other"], "b0cc520b36ebcf0434a97184224a670677379895"))
    # The maker of the voices: only its terms are read from here.
    repos.append(Repo("Supertone/supertonic-3", {"LICENSE": Text("BigScience Open RAIL-M License\n\nThis is a made-up stand-in for the maker's terms.\n" * 12)}, 40, ["license:openrail"], "3cadd1ee6394adea1bd021217a0e650ede09a323"))
    repos.extend(picture_repos())
    return {r.id: r for r in repos}


def mesh_repos():
    """The packages that make 3D models out of pictures, gated as the real ones are."""
    for name in ("pixal3d-loom", "trellis2-4b-loom", "pixal3d-mv-loom"):
        lid = "peonist-ai/" + name
        card = {"schema_version": 1, "model": {"id": lid},
                "variants": {"native": {"services": {"mesh": {"parameters": {"model": {"files": [{"path": "parameter/model.safetensors"}]}}}}}},
                "presets": {"default": {"service": "mesh", "variant": "native"}}}
        yield Repo(lid, {"README.md": readme(lid, "other", "x/y", "Makes 3D models."), "model.json": Text(js(card)), "program/mesh.loom": Text("// stand-in\n"),
                         "parameter/model.safetensors": Big(name, 12 * MB), "tools/convert.py": Text("x")}, 30, ["loom", "license:other"], gated="auto")


def picture_repos():
    """The repositories that the picture models' files come from, as halOS's own file names them."""
    with open(os.path.join(HERE, "..", "crates", "halos", "src", "images.json")) as f:
        models = json.load(f)["models"]
    made = {}
    for m in models:
        for f in m["files"]:
            origin = f.get("from") or {"repo": m["repo"], "revision": m["revision"], "path": f["path"]}
            files = made.setdefault((origin["repo"], origin["revision"]), {})
            files[origin["path"]] = Big(origin["repo"] + origin["path"], 3 * MB)
    for (repo, revision), files in made.items():
        yield Repo(repo, files, 40, ["license:apache-2.0"], revision)


GH_COMMIT = hashlib.sha1(b"textiles").hexdigest()


def textiles():
    q3 = tokenizer("qwen3")
    origin = lambda n: {"kind": "hf", "repository": "Quat3rnion/" + n, "revision": hashlib.sha1(("Quat3rnion/" + n).encode()).hexdigest()}
    card = {"schema_version": 1, "model": {"id": "Quat3rnion/nemochonk", "name": "NemoChonk Nano"},
            "origins": {"prepared": origin("NemoChonk-Halogen-Loom"), "prepared_abliterated": origin("NemoChonk-abliterated-Halogen-Loom")},
            "variants": {"native": {"services": {"chat": {"parameters": {"model": {"origin": "@prepared/", "files": [{"path": "parameter/io.safetensors"}]}, "vision": {"origin": "@prepared/", "files": [{"path": "parameter/vision.safetensors"}]}}}}}},
            "presets": {"chat": {"service": "chat", "variant": "native", "execution": {"rows": 4}}}}
    base = "programs/Quat3rnion/nemochonk/"
    out = {}
    for name in SOUNDS:
        at = f"programs/wenis/{name}/"
        for f in ("model.json", "prepare_weights.py"):
            with open(os.path.join(HERE, "sounds", name, f), "rb") as data:
                out[at + f] = Text(data.read())
        # Its programs: the stand-in engine doesn't read them.
        for p in sound_card(name)["programs"]["source"]["inputs"]:
            path = p if isinstance(p, str) else p["path"]
            out[at + path] = Text(f"// {path}\n")
    # A kind of package halOS can't run: it isn't offered.
    out["programs/wenis/a-new-kind/model.json"] = Text(js({"model": {"id": "wenis/a-new-kind", "name": "A new kind"}, "presets": {"default": {"service": "video"}}}))
    return {**out, "README.md": Text("# textiles"), base + "model.json": Text(js(card)), base + "README.md": Text("x"), base + "packing/prep.py": Text("x"),
            base + "tokenizer.json": q3["tokenizer/tokenizer.json"], **{base + p: f for p, f in loom_program().items()}}


# ---- Server ------------------------------------------------------------------------------------

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version, sys_version = "fake-hf", ""
    timeout = 120

    def log_message(self, fmt, *a):
        if self.server.opts["verbose"]:
            sys.stderr.write("fake_hf: %s %s\n" % (self.headers.get("Range", "") if hasattr(self, "headers") else "", fmt % a))

    def send_json(self, status, body, headers=()):
        self.send_data(status, json.dumps(body, separators=(",", ":")).encode(), "application/json; charset=utf-8", headers)

    def send_data(self, status, data, ctype, headers=()):
        self.send_response(status)
        for k, v in [("Content-Type", ctype), ("Content-Length", str(len(data))), *headers]:
            self.send_header(k, v)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def fail(self, status, message, code=None):
        self.send_json(status, {"error": message}, [("X-Error-Message", message)] + ([("X-Error-Code", code)] if code else []))

    def base(self):
        return "http://" + (self.headers.get("Host") or "127.0.0.1:%d" % self.server.server_port)

    def token(self):
        a = self.headers.get("Authorization") or ""
        return a[7:].strip() if a.lower().startswith("bearer ") else None

    def repo(self, rid):
        r = self.server.repos.get(rid)
        if r:
            return r
        # The real site doesn't tell a signed-out client whether a repository is private or absent.
        if self.token() == TOKEN:
            self.fail(404, "Repository not found", "RepoNotFound")
        else:
            self.fail(401, "Invalid username or password.", "RepoNotFound" if not self.token() else None)

    def rev(self, r, rev):
        if rev in ("main", r.sha, r.sha[:7]):
            return True
        self.fail(404, f"Invalid rev id: {rev}", "RevisionNotFound")

    def do_HEAD(self):
        self.do_GET()

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        if urlsplit(self.path).path != "/_fake":
            return self.fail(404, "Not Found")
        try:
            told = json.loads(body or b"{}")
            # {"publish": repository}: a new version of its main file. {"touch": repository}: only a new commit.
            # {"break": repository}: a new version that the engine stand-in can't start.
            for what in ("publish", "touch", "break"):
                r = self.server.repos.get(told.pop(what, None))
                if r:
                    r.sha = hashlib.sha1(r.sha.encode()).hexdigest()
                    if what != "touch":
                        path = next(p for p, f in r.files.items() if isinstance(f, Big))
                        old = r.files[path]
                        header = old.header + (b"BROKEN" if what == "break" else b"")
                        r.files[path] = Big(f"{old.seed}+", old.size, header)
            body = json.dumps(told)
            new = {k.replace("-", "_"): int(v) for k, v in json.loads(body or b"{}").items()}
        except (ValueError, AttributeError):
            return self.fail(400, "Send a JSON object of numbers")
        self.server.opts.update({k: v for k, v in new.items() if k in ("rate", "fail_every", "page_size")})
        self.control()

    def control(self):
        self.send_json(200, {**self.server.opts, "stats": self.server.stats, "repos": list(self.server.repos)})

    def do_GET(self):
        u = urlsplit(self.path)
        q = {k: v[-1] for k, v in parse_qs(u.query, keep_blank_values=True).items()}
        p = [unquote(x) for x in u.path.strip("/").split("/")]
        if p == ["_fake"]:
            return self.control()
        if p == ["prices"]:  # as openrouter.ai has it
            price = lambda i, o, c=None: {"prompt": f"{i / 1e6:.10f}", "completion": f"{o / 1e6:.10f}", **({"input_cache_read": f"{c / 1e6:.10f}"} if c else {})}
            return self.send_json(200, {"data": [
                {"id": "qwen/qwen4-35b-a3b", "hugging_face_id": "Qwen/Qwen4-35B-A3B", "pricing": price(0.02, 0.15, 0.002)},
                {"id": "qwen/qwen4-35b-a3b:batch", "hugging_face_id": "Qwen/Qwen4-35B-A3B", "pricing": price(0.01, 0.07)},
                {"id": "qwen/qwen3.8-27b", "hugging_face_id": "Qwen/Qwen3.8-27B", "pricing": price(0.2, 1.25)},
                {"id": "qwen/qwen3.8-flash", "hugging_face_id": None, "pricing": price(0.15, 0.47)},
                {"id": "nvidia/nemotron-3-super-120b-a12b", "hugging_face_id": "", "pricing": price(0.1, 0.4)}]})
        if p == ["rates"]:  # as the European Central Bank has them
            return self.send_data(200, b"<Cube><Cube time='2026-12-24'><Cube currency='USD' rate='1.25'/><Cube currency='GBP' rate='0.75'/></Cube></Cube>", "text/xml")
        if p[0] == "gh":
            files = textiles()
            if p[-1] == "main":
                return self.send_json(200, {"sha": GH_COMMIT})
            if "trees" in p:
                return self.send_json(200, {"tree": [{"path": k, "mode": "100644", "type": "blob", "size": f.size} for k, f in files.items()]})
            f = files.get("/".join(p[4:]))
            return self.send_data(200, f.data, "text/plain") if f and p[3] == GH_COMMIT else self.fail(404, "Not Found")
        if self.token() and self.token() not in TOKENS:
            return self.fail(401, "Invalid credentials in Authorization header")
        if p == ["api", "models"]:
            return self.search(q)
        if p[:2] == ["api", "whoami-v2"]:
            return self.send_json(200, {"type": "user", "name": "tester", "auth": {"type": "access_token", "accessToken": {"displayName": "halos", "role": TOKENS[self.token()]}}}) if self.token() in TOKENS else self.fail(401, "Invalid username or password.")
        if p[:2] == ["api", "models"] and len(p) >= 4:
            r = self.repo("/".join(p[2:4]))
            if not r:
                return
            if len(p) == 4 or (len(p) == 6 and p[4] == "revision"):
                if len(p) == 6 and not self.rev(r, p[5]):
                    return
                return self.send_json(200, self.info(r, full=True, blobs="blobs" in q))
            if len(p) >= 6 and p[4] == "tree":
                return self.rev(r, p[5]) and self.tree(r, p[5], "/".join(p[6:]), q)
        if p[0] == "cdn" and len(p) >= 5:
            return self.cdn(p, q)
        if len(p) >= 5 and p[2] == "resolve":
            return self.resolve("/".join(p[:2]), p[3], "/".join(p[4:]))
        if p[0] != "api" and len(p) == 2 and "/".join(p) in self.server.repos:
            return self.send_data(200, b"<!doctype html><title>stand-in for huggingface.co</title>", "text/html; charset=utf-8")
        self.fail(404, "Sorry, we can't find the page you are looking for.")

    def info(self, r, full=False, blobs=False):
        d = {"_id": hashlib.md5(r.id.encode()).hexdigest()[:24], "id": r.id, "modelId": r.id, "author": r.id.split("/")[0], "sha": r.sha, "lastModified": r.modified,
             "createdAt": "2026-10-02T08:00:00.000Z", "private": False, "disabled": False, "gated": r.gated, "downloads": r.downloads, "likes": r.downloads // 300, "tags": r.tags}
        if r.parameters:
            d["gguf"] = {"total": r.parameters, **({"architecture": r.architecture} if getattr(r, "architecture", None) else {})}
        if full:
            sib = []
            for path, f in r.files.items():
                s = {"rfilename": path}
                if blobs:
                    s.update(size=f.size, blobId=f.oid, **({"lfs": {"sha256": f.sha256, "size": f.size, "pointerSize": 134}} if f.lfs else {}))
                sib.append(s)
            d.update(siblings=sib, usedStorage=sum(f.size for f in r.files.values()))
        return d

    def search(self, q):
        words = q.get("search", "").lower().split()
        hits = [r for r in self.server.repos.values() if all(w in r.id.lower() for w in words) and q.get("author", r.id.split("/")[0]) == r.id.split("/")[0]
                and all(t in r.tags for t in q.get("filter", "").split(",") if t)]
        hits.sort(key=lambda r: -r.downloads)
        try:
            limit = max(1, min(int(q.get("limit") or 100), 1000))
        except ValueError:
            return self.fail(400, '"limit" must be a number')
        self.send_json(200, [self.info(r) for r in hits[:limit]])

    def tree(self, r, rev, sub, q):
        entries, dirs = [], set()
        for path, f in r.files.items():
            if sub and not path.startswith(sub + "/"):
                continue
            rest = path[len(sub) + 1:] if sub else path
            parts = rest.split("/")
            deep = q.get("recursive", "false").lower() in ("true", "1")
            for i in range(1, len(parts)):
                d = (sub + "/" if sub else "") + "/".join(parts[:i])
                if d not in dirs and (deep or i == 1):
                    dirs.add(d)
                    entries.append({"type": "directory", "oid": hashlib.sha1((r.sha + d).encode()).hexdigest(), "size": 0, "path": d})
            if deep or len(parts) == 1:
                e = {"type": "file", "oid": f.oid, "size": f.size, "path": path}
                if f.lfs:
                    # As Hugging Face does: a gated repository's list is open, its hashes aren't.
                    oid = "*" * 64 if r.gated and self.token() != TOKEN else f.sha256
                    e["lfs"] = {"oid": oid, "size": f.size, "pointerSize": 134}
                entries.append(e)
        if sub and not entries:
            return self.fail(404, f"{sub} does not exist on \"{rev}\"", "EntryNotFound")
        size = self.server.opts["page_size"]
        try:
            size, start = min(size, int(q.get("limit") or size)), int(q.get("cursor") or 0)
        except ValueError:
            return self.fail(400, "Invalid cursor")
        head = [("X-Repo-Commit", r.sha)]
        if start + size < len(entries):
            nq = urlencode({**q, "cursor": start + size})
            head.append(("Link", f'<{self.base()}{quote(urlsplit(self.path).path)}?{nq}>; rel="next"'))
        self.send_json(200, entries[start:start + size], head)

    def resolve(self, rid, rev, path):
        r = self.repo(rid)
        if not r:
            return
        if r.gated and self.token() != TOKEN:
            url = f"{self.base()}/{rid}"
            if self.token():
                return self.fail(403, f"Access to model {rid} is restricted and you are not in the authorized list. Visit {url} to ask for access.", "GatedRepo")
            return self.fail(401, f"Access to model {rid} is restricted. You must have access to it and be authenticated to access it. Please log in.", "GatedRepo")
        if not self.rev(r, rev):
            return
        f = r.files.get(path)
        if not f:
            return self.send_data(404, b"Entry not found", "text/plain; charset=utf-8", [("X-Error-Code", "EntryNotFound"), ("X-Error-Message", "Entry not found")])
        sig = {"Expires": int(time.time()) + self.server.opts["link_ttl"], "Signature": hashlib.sha256((rid + path).encode()).hexdigest()[:24]}
        loc = f"{self.base()}/cdn/{quote(rid)}/{r.sha}/{quote(path)}?{urlencode(sig)}"
        self.send_data(302, f"Found. Redirecting to {loc}".encode(), "text/plain; charset=utf-8", [
            ("Location", loc), ("X-Repo-Commit", r.sha), ("X-Linked-Size", str(f.size)), ("X-Linked-ETag", f'"{f.etag}"'), ("Accept-Ranges", "bytes")])

    def cdn(self, p, q):
        r = self.server.repos.get("/".join(p[1:3]))
        f = r and r.files.get("/".join(p[4:]))
        if not f or p[3] != r.sha:
            return self.fail(404, "NoSuchKey")
        if not q.get("Expires", "").isdigit() or int(q["Expires"]) < time.time():  # as the real, signed links do
            return self.send_data(403, b"<?xml version=\"1.0\"?><Error><Code>AccessDenied</Code><Message>Request has expired</Message></Error>", "application/xml")
        start, end, status = 0, f.size, 200
        head = [("ETag", f'"{f.etag}"'), ("Accept-Ranges", "bytes"), ("Last-Modified", "Mon, 14 Dec 2026 09:12:44 GMT"), ("Cache-Control", "public, max-age=31536000")]
        rng = self.headers.get("Range", "")
        cond = self.headers.get("If-Range")
        if rng.startswith("bytes=") and "," not in rng and (not cond or cond.strip('"') == f.etag):
            a, _, b = rng[6:].strip().partition("-")
            if (a or b) and all(x == "" or x.isdigit() for x in (a, b)):
                if a:
                    start, end = int(a), min(int(b) + 1 if b else f.size, f.size)
                else:
                    start = max(0, f.size - int(b))
                if start >= f.size or start >= end:
                    return self.send_data(416, b"", "application/octet-stream", [("Content-Range", f"bytes */{f.size}"), *head])
                status = 206
                head.append(("Content-Range", f"bytes {start}-{end - 1}/{f.size}"))
        self.send_response(status)
        for k, v in [("Content-Type", "application/octet-stream"), ("Content-Length", str(end - start)), *head]:
            self.send_header(k, v)
        self.end_headers()
        if self.command == "HEAD":
            return
        st, opts, drop_at = self.server.stats, self.server.opts, None
        with self.server.lock:
            st["downloads"] += 1
            st["resumed"] += start > 0
            if f.size > MB:
                st["large"] += 1
                if opts["fail_every"] and st["large"] % opts["fail_every"] == 0 and end - start > 1:
                    drop_at = start + (end - start) // 2
        pos, t0, since = start, time.monotonic(), 0
        try:
            for block in f.read(start, drop_at or end):
                view = memoryview(block)
                while view:
                    rate = opts["rate"]  # read each time, so it can be changed while a download runs
                    n = max(1024, rate // 10) if rate else len(view)
                    self.wfile.write(view[:n])
                    sent = min(n, len(view))
                    view, pos, since = view[n:], pos + sent, since + sent
                    with self.server.lock:
                        st["bytes"] += sent
                    if rate:
                        wait = since / rate - (time.monotonic() - t0)
                        if wait > 0:
                            time.sleep(min(wait, 1))
                        if time.monotonic() - t0 > 1:
                            t0, since = time.monotonic(), 0
            if drop_at:
                with self.server.lock:
                    st["dropped"] += 1
                self.log_message("dropped %s at byte %d", self.path, pos)
                self.close_connection = True
                self.wfile.flush()
                self.connection.shutdown(socket.SHUT_RDWR)
        except OSError:  # the client left (paused or cancelled)
            self.close_connection = True


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 64


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("--host", default="127.0.0.1")
    a.add_argument("--port", type=int, default=18090)
    a.add_argument("--rate", type=int, default=0, help="bytes per second for each connection (0: as fast as it goes)")
    a.add_argument("--fail-every", type=int, default=0, help="cut every Nth large download halfway")
    a.add_argument("--page-size", type=int, default=8, help="entries on one page of a file tree (the real site: 1000)")
    a.add_argument("--link-ttl", type=int, default=3600, help="seconds a download link stays valid")
    a.add_argument("--verbose", action="store_true")
    o = a.parse_args()
    s = Server((o.host, o.port), Handler)
    s.opts = {"rate": o.rate, "fail_every": o.fail_every, "page_size": max(1, o.page_size), "link_ttl": o.link_ttl, "verbose": o.verbose}
    s.stats = {"downloads": 0, "large": 0, "resumed": 0, "dropped": 0, "bytes": 0}
    s.lock, s.repos = threading.Lock(), build()
    print(f"fake_hf: http://{o.host}:{s.server_port} with {len(s.repos)} repositories; gated ones open with the token {TOKEN}", flush=True)
    # Hash ahead of the first request, so a listing doesn't wait.
    threading.Thread(target=lambda: [f.sha256 for r in list(s.repos.values()) for f in r.files.values()], daemon=True).start()
    try:
        s.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
