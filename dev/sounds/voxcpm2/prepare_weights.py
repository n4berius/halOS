#!/usr/bin/env python3
"""One-time weight and asset preparation for openbmb/VoxCPM2 Loom speech v2 package.

Produces:
  1. audiovae_v2_cl.safetensors:
     - AudioVAE V2 Encoder + Decoder (FP32) with weight_norm analytically folded in FP64 -> FP32:
       - Depthwise k=7 convs repacked to [7, C]
       - Pointwise 1x1 convs squeezed to [Cout, Cin]
       - Strided dense encoder convs repacked to [K, Cout, Cin]
       - Encoder input conv (1->128, k=7) repacked to [7, 128]
       - Decoder final conv (32->1, k=7) repacked to [7, 32]
       - Decoder CausalTransposeConv1d repacked phase-grouped to [S, 2, Cout, Cin]
       - SampleRateConditionLayer baked for out_sample_rate=48000 (bucket 3 of [20000, 30000, 40000])
       - Snake1d alpha squeezed to [C]
     - Precomputed MiniCPMLongRoPE tables: longrope_cos [8192, 128] F32, longrope_sin [8192, 128] F32
     - Precomputed LocDiT dt=0 embedding: dt0_emb [1024] BF16 (mean_mode=false constant)
  2. tokenizer_voxcpm2.json:
     - Upstream tokenizer.json with post_processor=null (no BOS prepended), plus verified 100%
       equivalence between single-token decode+lookup CJK splitting and VoxCPM2Tokenizer.
  3. default_voice.pcm:
     - 4-byte zero F32 sentinel for zero-shot / Voice Design mode ("default" stock voice).

Leaves model.safetensors (4.58 GB BF16, 577 tensors) completely unmodified as its own scope.
"""

import argparse
import json
import math
import shutil
import struct
import time
from pathlib import Path

import numpy as np
import torch
import torch.nn.functional as F
from safetensors.torch import load_file, save_file

try:
    from tokenizers import Tokenizer
except ImportError:
    Tokenizer = None


def is_cjk(c: str) -> bool:
    return (
        "\u4e00" <= c <= "\u9fff"
        or "\u3400" <= c <= "\u4dbf"
        or "\uf900" <= c <= "\ufaff"
        or "\U00020000" <= c <= "\U0002a6df"
    )


def fold_weight_norm_fp64(sd: dict[str, torch.Tensor]) -> dict[str, torch.Tensor]:
    """Fold PyTorch weight_norm (weight_g, weight_v) pairs analytically in FP64 -> FP32."""
    out: dict[str, torch.Tensor] = {}
    g_keys = {k for k in sd if k.endswith(".weight_g")}
    consumed: set[str] = set()
    max_norm_err = 0.0
    for gk in sorted(g_keys):
        prefix = gk[: -len(".weight_g")]
        vk = prefix + ".weight_v"
        if vk not in sd:
            continue
        g64 = sd[gk].to(torch.float64)
        v64 = sd[vk].to(torch.float64)
        dims = tuple(range(1, v64.ndim))
        norm_v = torch.linalg.vector_norm(v64, dim=dims, keepdim=True).clamp_min(1e-12)
        w_f32 = (g64 * (v64 / norm_v)).to(torch.float32).contiguous()

        # Self-check against PyTorch native FP32 weight_norm calculation
        g32 = sd[gk].float()
        v32 = sd[vk].float()
        w_ref = g32 * (v32 / torch.linalg.vector_norm(v32, dim=dims, keepdim=True).clamp_min(1e-12))
        err = float((w_f32 - w_ref).abs().max().item())
        max_norm_err = max(max_norm_err, err)

        out[prefix + ".weight"] = w_f32
        consumed.add(gk)
        consumed.add(vk)

    for k, v in sd.items():
        if k in consumed:
            continue
        out[k] = v.to(torch.float32).contiguous() if v.is_floating_point() else v.contiguous()

    print(f"[check] weight_norm analytical fold: {len(g_keys)} layers, max |fp64-fp32| = {max_norm_err:.3e}")
    assert max_norm_err < 1e-5, f"Unexpectedly large weight_norm fold delta: {max_norm_err}"
    return out


def compute_longrope_tables(cfg: dict, max_len: int = 8192) -> tuple[torch.Tensor, torch.Tensor]:
    lm_cfg = cfg["lm_config"]
    dim = int(lm_cfg.get("kv_channels", 128))
    base = float(lm_cfg.get("rope_theta", 10000.0))
    rs = lm_cfg["rope_scaling"]
    short_factor = torch.tensor(rs["short_factor"], dtype=torch.float32)
    long_factor = torch.tensor(rs["long_factor"], dtype=torch.float32)
    orig_max = int(rs["original_max_position_embeddings"])
    max_pos = int(lm_cfg["max_position_embeddings"])
    assert short_factor.shape == (dim // 2,), short_factor.shape
    assert torch.allclose(short_factor, long_factor), "short_factor != long_factor"

    scale = max_pos / orig_max
    scaling_factor = math.sqrt(1.0 + math.log(scale) / math.log(orig_max))
    assert abs(scaling_factor - 1.0) < 1e-12, f"Expected scaling_factor=1.0, got {scaling_factor}"

    inv_freq = 1.0 / (base ** (torch.arange(0, dim, 2, dtype=torch.float32) / dim))
    t = torch.arange(max_len, dtype=torch.float32)
    freqs = torch.outer(t, 1.0 / short_factor) * inv_freq
    emb = torch.cat((freqs, freqs), dim=-1)
    cos_tbl = (emb.cos() * scaling_factor).to(torch.float32).contiguous()
    sin_tbl = (emb.sin() * scaling_factor).to(torch.float32).contiguous()
    return cos_tbl, sin_tbl


def compute_dt0_emb(model_safetensors_path: Path, hidden_dim: int = 1024) -> torch.Tensor:
    """Precompute delta_time_mlp(SinusoidalPosEmb(hidden_dim)(0)) in BF16 (mean_mode=false)."""
    sd = load_file(str(model_safetensors_path), device="cpu")
    w1 = sd["feat_decoder.estimator.delta_time_mlp.linear_1.weight"]
    b1 = sd["feat_decoder.estimator.delta_time_mlp.linear_1.bias"]
    w2 = sd["feat_decoder.estimator.delta_time_mlp.linear_2.weight"]
    b2 = sd["feat_decoder.estimator.delta_time_mlp.linear_2.bias"]

    half = hidden_dim // 2
    # SinusoidalPosEmb(0) = [sin(0) * half, cos(0) * half] = [0..0, 1..1]
    x = torch.cat([torch.zeros(1, half), torch.ones(1, half)], dim=-1).to(torch.bfloat16)
    h = F.silu(F.linear(x, w1, b1))
    out = F.linear(h, w2, b2).squeeze(0).to(torch.bfloat16).contiguous()
    return out


def prepare_audiovae_and_tables(hf_dir: Path, out_path: Path, max_rope_len: int = 8192) -> None:
    t0 = time.perf_counter()
    cfg = json.loads((hf_dir / "config.json").read_text(encoding="utf-8"))
    vae_cfg = cfg["audio_vae_config"]
    enc_rates = list(vae_cfg["encoder_rates"])  # [2, 5, 8, 8]
    dec_rates = list(vae_cfg["decoder_rates"])  # [8, 6, 5, 2, 2, 2]
    sr_bounds = list(vae_cfg["sr_bin_boundaries"])  # [20000, 30000, 40000]
    out_sr = int(vae_cfg["out_sample_rate"])  # 48000
    sr_bucket = int(sum(1 for b in sr_bounds if out_sr > b))  # torch.bucketize(48000, [20k,30k,40k]) == 3
    assert sr_bucket == 3, f"Expected sr_bucket=3 for out_sr={out_sr}, got {sr_bucket}"

    ckpt = torch.load(str(hf_dir / "audiovae.pth"), map_location="cpu", weights_only=True)
    raw_sd = ckpt.get("state_dict", ckpt)
    folded = fold_weight_norm_fp64(raw_sd)

    out: dict[str, torch.Tensor] = {}

    # --- Encoder ---
    # encoder.block.0: [128, 1, 7] -> [7, 128]
    out["enc.in.w"] = folded["encoder.block.0.weight"][:, 0, :].transpose(0, 1).contiguous()
    out["enc.in.b"] = folded["encoder.block.0.bias"].contiguous()

    for b_idx, stride in enumerate(enc_rates):
        src_b = f"encoder.block.{b_idx + 1}.block"
        dst_b = f"enc.b{b_idx}"
        for r_idx in range(3):
            src_r = f"{src_b}.{r_idx}.block"
            dst_r = f"{dst_b}.r{r_idx}"
            out[f"{dst_r}.a0"] = folded[f"{src_r}.0.alpha"].reshape(-1).contiguous()
            # Depthwise k=7: [C, 1, 7] -> [7, C]
            w_dw = folded[f"{src_r}.1.weight"]
            assert w_dw.ndim == 3 and w_dw.shape[1] == 1 and w_dw.shape[2] == 7, (src_r, w_dw.shape)
            out[f"{dst_r}.dw.w"] = w_dw[:, 0, :].transpose(0, 1).contiguous()
            out[f"{dst_r}.dw.b"] = folded[f"{src_r}.1.bias"].contiguous()
            out[f"{dst_r}.a1"] = folded[f"{src_r}.2.alpha"].reshape(-1).contiguous()
            # Pointwise 1x1: [C, C, 1] -> [C, C]
            w_pw = folded[f"{src_r}.3.weight"]
            assert w_pw.ndim == 3 and w_pw.shape[2] == 1, (src_r, w_pw.shape)
            out[f"{dst_r}.pw.w"] = w_pw[:, :, 0].contiguous()
            out[f"{dst_r}.pw.b"] = folded[f"{src_r}.3.bias"].contiguous()

        out[f"{dst_b}.a_down"] = folded[f"{src_b}.3.alpha"].reshape(-1).contiguous()
        # Strided downsample conv: [Cout, Cin, 2*s] -> [2*s, Cout, Cin]
        w_dn = folded[f"{src_b}.4.weight"]
        assert w_dn.ndim == 3 and w_dn.shape[2] == 2 * stride, (src_b, w_dn.shape, stride)
        out[f"{dst_b}.down.w"] = w_dn.permute(2, 0, 1).contiguous()
        out[f"{dst_b}.down.b"] = folded[f"{src_b}.4.bias"].contiguous()

    # encoder.fc_mu: [64, 2048, 3] -> [3, 64, 2048]
    w_mu = folded["encoder.fc_mu.weight"]
    assert w_mu.shape == (64, 2048, 3), w_mu.shape
    out["enc.fc_mu.w"] = w_mu.permute(2, 0, 1).contiguous()
    out["enc.fc_mu.b"] = folded["encoder.fc_mu.bias"].contiguous()

    # --- Decoder ---
    # decoder.model.0: depthwise [64, 1, 7] -> [7, 64]
    w_d0 = folded["decoder.model.0.weight"]
    assert w_d0.shape == (64, 1, 7), w_d0.shape
    out["dec.in_dw.w"] = w_d0[:, 0, :].transpose(0, 1).contiguous()
    out["dec.in_dw.b"] = folded["decoder.model.0.bias"].contiguous()
    # decoder.model.1: pointwise [2048, 64, 1] -> [2048, 64]
    w_d1 = folded["decoder.model.1.weight"]
    assert w_d1.shape == (2048, 64, 1), w_d1.shape
    out["dec.in_pw.w"] = w_d1[:, :, 0].contiguous()
    out["dec.in_pw.b"] = folded["decoder.model.1.bias"].contiguous()

    for b_idx, stride in enumerate(dec_rates):
        m_idx = b_idx + 2
        src_b = f"decoder.model.{m_idx}.block"
        dst_b = f"dec.b{b_idx}"

        # Bake sr_cond_model bucket 3 (48 kHz)
        out[f"{dst_b}.sr_scale"] = folded[f"decoder.sr_cond_model.{m_idx}.scale_embed.weight"][sr_bucket].contiguous()
        out[f"{dst_b}.sr_bias"] = folded[f"decoder.sr_cond_model.{m_idx}.bias_embed.weight"][sr_bucket].contiguous()

        out[f"{dst_b}.a_up"] = folded[f"{src_b}.0.alpha"].reshape(-1).contiguous()
        # CausalTransposeConv1d: [Cin, Cout, 2*s] -> phase-grouped [s, 2, Cout, Cin]
        w_up = folded[f"{src_b}.1.weight"]
        cin, cout, ks = w_up.shape
        assert ks == 2 * stride, (src_b, w_up.shape, stride)
        w_pg = torch.empty((stride, 2, cout, cin), dtype=torch.float32)
        for r in range(stride):
            w_pg[r, 0] = w_up[:, :, r].transpose(0, 1)
            w_pg[r, 1] = w_up[:, :, r + stride].transpose(0, 1)
        out[f"{dst_b}.up.w"] = w_pg.contiguous()
        out[f"{dst_b}.up.b"] = folded[f"{src_b}.1.bias"].contiguous()

        for r_idx in range(3):
            src_r = f"{src_b}.{r_idx + 2}.block"
            dst_r = f"{dst_b}.r{r_idx}"
            out[f"{dst_r}.a0"] = folded[f"{src_r}.0.alpha"].reshape(-1).contiguous()
            w_dw = folded[f"{src_r}.1.weight"]
            assert w_dw.ndim == 3 and w_dw.shape[1] == 1 and w_dw.shape[2] == 7, (src_r, w_dw.shape)
            out[f"{dst_r}.dw.w"] = w_dw[:, 0, :].transpose(0, 1).contiguous()
            out[f"{dst_r}.dw.b"] = folded[f"{src_r}.1.bias"].contiguous()
            out[f"{dst_r}.a1"] = folded[f"{src_r}.2.alpha"].reshape(-1).contiguous()
            w_pw = folded[f"{src_r}.3.weight"]
            assert w_pw.ndim == 3 and w_pw.shape[2] == 1, (src_r, w_pw.shape)
            out[f"{dst_r}.pw.w"] = w_pw[:, :, 0].contiguous()
            out[f"{dst_r}.pw.b"] = folded[f"{src_r}.3.bias"].contiguous()

    # Final Snake1d + CausalConv1d(32->1, k=7)
    out["dec.out_a"] = folded["decoder.model.8.alpha"].reshape(-1).contiguous()
    w_out = folded["decoder.model.9.weight"]
    assert w_out.shape == (1, 32, 7), w_out.shape
    out["dec.out.w"] = w_out[0].transpose(0, 1).contiguous()  # [7, 32]
    out["dec.out.b"] = folded["decoder.model.9.bias"].contiguous()

    # --- Precomputed LongRoPE + dt0_emb ---
    cos_tbl, sin_tbl = compute_longrope_tables(cfg, max_len=max_rope_len)
    out["longrope_cos"] = cos_tbl
    out["longrope_sin"] = sin_tbl
    out["dt0_emb"] = compute_dt0_emb(hf_dir / "model.safetensors", hidden_dim=int(cfg["dit_config"]["hidden_dim"]))

    save_file(out, str(out_path))
    total_mb = sum(t.numel() * t.element_size() for t in out.values()) / (1024 * 1024)
    print(f"Wrote {out_path} ({len(out)} tensors, {total_mb:.1f} MiB) in {time.perf_counter() - t0:.2f}s")


def prepare_tokenizer(hf_dir: Path, out_path: Path) -> None:
    raw_path = hf_dir / "tokenizer.json"
    tok_json = json.loads(raw_path.read_text(encoding="utf-8"))
    tok_json["post_processor"] = None
    out_path.write_text(json.dumps(tok_json, ensure_ascii=False), encoding="utf-8")

    # Optional self-check when a compatible `tokenizers` release is installed
    if Tokenizer is None:
        print("[check] tokenizer_voxcpm2.json written (post_processor=null; skipped optional tokenizers round-trip)")
        return
    tok_raw = Tokenizer.from_file(str(raw_path))
    if not hasattr(tok_raw, "get_vocab"):
        print("[check] tokenizer_voxcpm2.json written (post_processor=null; tokenizers API lacks get_vocab)")
        return
    tok_clean = Tokenizer.from_file(str(out_path))
    vocab = tok_raw.get_vocab()

    ref_split_map: dict[int, list[int]] = {}
    for token, tid in vocab.items():
        clean = token.replace("\u2581", "")
        if len(clean) >= 2 and all(is_cjk(c) for c in clean):
            cids = [vocab.get(c, 0) for c in clean]
            if all(cid != 0 for cid in cids):
                ref_split_map[tid] = cids

    def voxcpm2_ref_ids(text: str) -> list[int]:
        ids = tok_raw.encode(text, add_special_tokens=False).ids
        out_ids: list[int] = []
        for tid in ids:
            out_ids.extend(ref_split_map.get(tid, [tid]))
        return out_ids

    def loom_control_ids(text: str) -> list[int]:
        # Mirrors control.loom: input.encode(text) -> per-token input.decode([tid]) -> CJK char input.lookup
        ids = tok_clean.encode(text, add_special_tokens=True).ids
        out_ids: list[int] = []
        for tid in ids:
            s = tok_clean.decode([tid], skip_special_tokens=False).lstrip(" ")
            if len(s) >= 2 and all(is_cjk(c) for c in s):
                cids = [tok_clean.token_to_id(c) for c in s]
                if all(c is not None and c != 0 for c in cids):
                    out_ids.extend(cids)
                    continue
            out_ids.append(tid)
        return out_ids

    test_strings = [
        "Hello, world! This is VoxCPM2.",
        "(A warm, cheerful young woman)Good morning! Welcome to studio audio.",
        "(Urgent battlefield commander, shouting)Hold the line! Do not let them breach the gate!",
        "(Soft whispering voice, slow and intimate)Don't make a sound. They're right outside the door.",
        "你好世界，欢迎使用VoxCPM2语音合成系统！",
        "Hello 你好世界 test 测试 123!",
        "(温柔的女声，语速稍慢)今天天气真不错，我们去公园散步吧。",
        "国际 俱乐部 配置 歌曲 操作指南 毕业院校",
        "こんにちは世界！안녕하세요! Bonjour le monde! ¡Hola!",
    ]
    for s in test_strings:
        r_ref = voxcpm2_ref_ids(s)
        r_loom = loom_control_ids(s)
        assert r_ref == r_loom, f"Tokenizer mismatch on {s!r}:\n  ref ={r_ref}\n  loom={r_loom}"
        assert not r_loom or r_loom[0] != 1, f"Unexpected BOS token on {s!r}"

    # Also verify across all 73,440 vocab entries that decode+lookup matches ref_split_map 100%
    dec_split_map: dict[int, list[int]] = {}
    for tid in range(len(vocab)):
        s = tok_clean.decode([tid], skip_special_tokens=False).lstrip(" ")
        if len(s) >= 2 and all(is_cjk(c) for c in s):
            cids = [tok_clean.token_to_id(c) for c in s]
            if all(c is not None and c != 0 for c in cids):
                dec_split_map[tid] = cids
    assert dec_split_map == ref_split_map, f"Split map mismatch: {len(dec_split_map)} vs {len(ref_split_map)}"
    print(f"[check] tokenizer_voxcpm2.json verified: post_processor=null, {len(ref_split_map)}/19789 CJK splits 100% exact")


def write_default_voice_sentinel(out_path: Path) -> None:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_bytes(struct.pack("<f", 0.0))
    assert out_path.stat().st_size == 4
    print(f"Wrote {out_path} (4-byte zero F32 sentinel)")


def main() -> None:
    ap = argparse.ArgumentParser(description="Prepare VoxCPM2 weights, tokenizer, and default voice sentinel.")
    ap.add_argument("--hf-dir", type=Path, required=True, help="Directory with openbmb/VoxCPM2 HF snapshot")
    ap.add_argument("--pkg-dir", type=Path, default=Path(__file__).resolve().parent,
                    help="Target package directory containing model.json")
    ap.add_argument("--max-rope-len", type=int, default=8192, help="Precomputed LongRoPE table length")
    args = ap.parse_args()

    param_dir = args.pkg_dir / "parameter"
    weights_dir = args.pkg_dir / "weights"
    voice_dir = args.pkg_dir / "voice"
    param_dir.mkdir(parents=True, exist_ok=True)
    weights_dir.mkdir(parents=True, exist_ok=True)
    voice_dir.mkdir(parents=True, exist_ok=True)

    model_src = args.hf_dir / "model.safetensors"
    model_dst = weights_dir / "model.safetensors"
    if not model_src.is_file():
        raise FileNotFoundError(f"Missing {model_src}")
    if not model_dst.exists():
        tmp = model_dst.with_suffix(".safetensors.part")
        try:
            shutil.copy2(model_src, tmp)
            tmp.replace(model_dst)
        except BaseException:
            tmp.unlink(missing_ok=True)
            raise
        print(f"Copied {model_dst} ({model_dst.stat().st_size / 1e9:.2f} GB)")

    vae_tmp = param_dir / "audiovae_v2_cl.safetensors.part"
    try:
        prepare_audiovae_and_tables(args.hf_dir, vae_tmp, max_rope_len=args.max_rope_len)
        vae_tmp.replace(param_dir / "audiovae_v2_cl.safetensors")
    except BaseException:
        vae_tmp.unlink(missing_ok=True)
        raise

    tok_tmp = param_dir / "tokenizer_voxcpm2.json.part"
    try:
        prepare_tokenizer(args.hf_dir, tok_tmp)
        tok_tmp.replace(param_dir / "tokenizer_voxcpm2.json")
    except BaseException:
        tok_tmp.unlink(missing_ok=True)
        raise

    write_default_voice_sentinel(voice_dir / "default_voice.pcm")
    print(f"Ready: {args.pkg_dir}")


if __name__ == "__main__":
    main()
