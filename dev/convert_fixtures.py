#!/usr/bin/env python3
"""Makes the small files that test crates/halosd/src/model/convert, with the packages' own scripts, so
that the test compares halOS with what their authors do. Needs torch and safetensors.

    python3 -I dev/convert_fixtures.py PATH-TO-textiles

Run it only with a copy of github.com/peonist-ai/textiles whose prepare_weights.py you have read.
"""
import json, shutil, subprocess, sys, tempfile
from pathlib import Path

import torch
from safetensors.torch import save_file

out = Path(__file__).resolve().parent.parent / "crates/halosd/testdata/convert"
textiles = Path(sys.argv[1]).resolve() / "programs/wenis"
torch.manual_seed(1)


def noise(*shape, dtype=torch.float32):
    return (torch.randn(*shape) * 3).to(dtype).contiguous()


def prepare(package, hf, pkg):
    subprocess.run([sys.executable, "-I", str(textiles / package / "prepare_weights.py"),
                    "--hf-dir", str(hf), "--pkg-dir", str(pkg)], check=True)


def touch(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"-")


shutil.rmtree(out, ignore_errors=True)
out.mkdir(parents=True)
with tempfile.TemporaryDirectory() as tmp:
    hf, pkg = Path(tmp) / "ace", Path(tmp) / "ace-pkg"
    for name in ["lm/tokenizer.json", "lm/model.safetensors", "lm/loop/weights.safetensors", "dit/weights.safetensors"]:
        touch(hf / name)
    (hf / "decoder").mkdir(parents=True)
    ace = {
        "conv.weight": noise(2, 3, 4, 5), "conv.bias": noise(4), "linear.weight": noise(3, 4),
        "output_conv.weight": noise(2, 2, 3, 3), "other": noise(2, 3, 4, 5),
    }
    save_file(ace, str(hf / "decoder/weights.safetensors"))
    prepare("ace-music-v1-flash", hf, pkg)
    shutil.copy(hf / "decoder/weights.safetensors", out / "ace-decoder.in")
    shutil.copy(pkg / "parameter/decoder_f16.safetensors", out / "ace-decoder.out")

    hf, pkg = Path(tmp) / "moss", Path(tmp) / "moss-pkg"
    touch(hf / "tokenizer/tokenizer.json")
    touch(hf / "text_encoder/model-00001-of-00002.safetensors")
    (hf / "transformer").mkdir()
    (hf / "vae").mkdir()
    dit = {
        "patch_embedding.weight": noise(4, 3, 1), "blocks.0.scale_shift_table": noise(1, 6, 4),
        "head.scale_shift_table": noise(1, 2, 4), "blocks.0.q.weight": noise(4, 4), "blocks.0.q.bias": noise(4),
    }
    save_file(dit, str(hf / "transformer/diffusion_pytorch_model.safetensors"))
    state = {}

    def normed(name, *shape):
        state[name + ".weight_g"] = noise(shape[0], *([1] * (len(shape) - 1)))
        state[name + ".weight_v"] = noise(*shape)

    rates = [3, 2]
    normed("post_quant_conv", 4, 4, 1)
    normed("decoder.model.0", 6, 4, 3)
    for i, s in enumerate(rates):
        state[f"decoder.model.{i + 1}.block.0.alpha"] = noise(1, 6, 1)
        normed(f"decoder.model.{i + 1}.block.1", 6, 5, 2 * s)
        state[f"decoder.model.{i + 1}.block.1.bias"] = noise(5)
    normed("decoder.model.7", 1, 6, 7)
    # A view: its numbers aren't in the order its shape suggests.
    state["decoder.turned"] = noise(3, 2).t()
    state["encoder.left.out"] = noise(2)
    torch.save({"state_dict": state, "metadata": {"kwargs": {"decoder_rates": rates, "latent_dim": 4}, "version": "1.0"}},
               str(hf / "vae/vae_128d_48k.pth"))
    prepare("moss-soundeffect-v2", hf, pkg)
    shutil.copy(hf / "transformer/diffusion_pytorch_model.safetensors", out / "moss-dit.in")
    shutil.copy(pkg / "parameter/dit_bf16.safetensors", out / "moss-dit.out")
    shutil.copy(hf / "vae/vae_128d_48k.pth", out / "moss-vae.in")
    shutil.copy(pkg / "parameter/vae_decoder_cl.safetensors", out / "moss-vae.out")
print(*sorted(p.name + " " + str(p.stat().st_size) for p in out.iterdir()), sep="\n")
