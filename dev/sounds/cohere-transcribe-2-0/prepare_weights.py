#!/usr/bin/env python3
"""One-time weight preparation for CohereLabs/cohere-transcribe-2.0 Loom recognition package.

Reads `model.safetensors` from a Hugging Face snapshot of CohereLabs/cohere-transcribe-2.0 and writes:
  1. `cohere_asr2_bf16.safetensors` (single shared parameter slab for all Loom stages):
     - Analytically folds each Conformer layer's `conv.batch_norm` (eps=1e-5) into
       `conv.depthwise_conv.{weight,bias}` in FP64 -> BF16 (squeezed to [1280, 9]).
     - Squeezes 1x1 conv weights `pointwise_conv1` [2560, 1280, 1] -> [2560, 1280] and
       `pointwise_conv2` [1280, 1280, 1] -> [1280, 1280], and subsampler conv weights
       `conv.{0,2,5}` [256, 1, 3, 3] -> [256, 3, 3], `conv.{3,6}` [256, 256, 1, 1] -> [256, 256].
     - Keeps all encoder, bridge, and decoder weights in exact BF16 layout with clean Loom keys.
     - Drops training-only `num_batches_tracked` scalars and optional `aux_ctc.*` alignment heads
       (pass `--keep-alignment` to retain `aux_ctc.*`).
     - Stores F32 Slaney mel filterbank `[128, 257]` (`featurizer.fb_f32`) and periodic=False
       Hann window `[400]` (`featurizer.window_f32`) inside the same safetensors file so Stage 0
       needs only a single parameter source scope.
"""
import argparse
import math
import shutil
import time
from pathlib import Path

import numpy as np
import torch
from safetensors.torch import load_file, save_file


def slaney_mel_filterbank(n_fft: int = 512, n_mels: int = 128, sr: int = 16000) -> np.ndarray:
    """Exact Slaney mel filterbank matching HuggingFace `audio_utils.mel_filter_bank(..., norm='slaney', mel_scale='slaney')`."""
    f_min = 0.0
    f_max = sr / 2.0
    n_freqs = n_fft // 2 + 1

    def hz_to_mel(f):
        f_sp = 200.0 / 3.0
        min_log_hz = 1000.0
        min_log_mel = min_log_hz / f_sp
        logstep = math.log(6.4) / 27.0
        f = np.asarray(f, dtype=np.float64)
        mel = f / f_sp
        mask = f >= min_log_hz
        mel = np.where(mask, min_log_mel + np.log(np.maximum(f, min_log_hz) / min_log_hz) / logstep, mel)
        return mel

    def mel_to_hz(m):
        f_sp = 200.0 / 3.0
        min_log_hz = 1000.0
        min_log_mel = min_log_hz / f_sp
        logstep = math.log(6.4) / 27.0
        m = np.asarray(m, dtype=np.float64)
        hz = m * f_sp
        mask = m >= min_log_mel
        hz = np.where(mask, min_log_hz * np.exp(logstep * (m - min_log_mel)), hz)
        return hz

    fft_freqs = np.linspace(0.0, sr / 2.0, n_freqs, dtype=np.float64)
    mel_pts = np.linspace(hz_to_mel(f_min), hz_to_mel(f_max), n_mels + 2, dtype=np.float64)
    f_pts = mel_to_hz(mel_pts)
    f_diff = np.diff(f_pts)
    slopes = f_pts[None, :] - fft_freqs[:, None]  # [n_freqs, n_mels + 2]

    down_slopes = -slopes[:, :-2] / f_diff[:-1]
    up_slopes = slopes[:, 2:] / f_diff[1:]
    fb = np.maximum(0.0, np.minimum(down_slopes, up_slopes))  # [n_freqs, n_mels]
    enorm = 2.0 / (f_pts[2 : n_mels + 2] - f_pts[:n_mels])
    fb *= enorm[None, :]
    return np.ascontiguousarray(fb.T, dtype=np.float32)  # [128, 257]


def fold_batch_norm_into_depthwise(
    dw_w: torch.Tensor,
    dw_b: torch.Tensor,
    bn_w: torch.Tensor,
    bn_b: torch.Tensor,
    bn_mean: torch.Tensor,
    bn_var: torch.Tensor,
    eps: float = 1e-5,
) -> tuple[torch.Tensor, torch.Tensor]:
    """Analytically fold nn.BatchNorm1d(eps=1e-5) into depthwise Conv1d [C, 1, K] -> [C, K]."""
    w = dw_w.squeeze(1).to(torch.float64)  # [C, K]
    b = dw_b.to(torch.float64)             # [C]
    gamma = bn_w.to(torch.float64)
    beta = bn_b.to(torch.float64)
    mean = bn_mean.to(torch.float64)
    var = bn_var.to(torch.float64)

    scale = gamma / torch.sqrt(var + eps)
    w_fold = w * scale[:, None]
    b_fold = (b - mean) * scale + beta
    return w_fold.to(torch.bfloat16).contiguous(), b_fold.to(torch.bfloat16).contiguous()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--hf-dir", type=Path, required=True, help="HF snapshot of CohereLabs/cohere-transcribe-2.0")
    ap.add_argument("--pkg-dir", type=Path, default=Path(__file__).resolve().parent,
                    help="Target package directory containing model.json")
    ap.add_argument("--keep-alignment", action="store_true", help="Also keep aux_ctc alignment head weights")
    args = ap.parse_args()
    param_dir = args.pkg_dir / "parameter"
    param_dir.mkdir(parents=True, exist_ok=True)

    tok_src = args.hf_dir / "tokenizer.json"
    if not tok_src.is_file():
        raise FileNotFoundError(f"Missing {tok_src}")
    tok_tmp = args.pkg_dir / "tokenizer.json.part"
    try:
        shutil.copy2(tok_src, tok_tmp)
        tok_tmp.replace(args.pkg_dir / "tokenizer.json")
    except BaseException:
        tok_tmp.unlink(missing_ok=True)
        raise

    t0 = time.perf_counter()
    sd = load_file(str(args.hf_dir / "model.safetensors"))
    out: dict[str, torch.Tensor] = {}

    # 1. Exact F32 featurizer tables (verify against checkpoint's BF16 copies when present)
    fb_f32 = torch.from_numpy(slaney_mel_filterbank(512, 128, 16000))
    win_f32 = torch.hann_window(400, periodic=False, dtype=torch.float32)
    if "preprocessor.featurizer.fb" in sd:
        ckpt_fb = sd["preprocessor.featurizer.fb"].squeeze(0).float()
        fb_diff = (fb_f32 - ckpt_fb).abs().max().item()
        print(f"Mel filterbank max diff vs checkpoint BF16: {fb_diff:.3e}")
    if "preprocessor.featurizer.window" in sd:
        ckpt_win = sd["preprocessor.featurizer.window"].float()
        win_diff = (win_f32 - ckpt_win).abs().max().item()
        print(f"Hann window max diff vs checkpoint BF16:    {win_diff:.3e}")
    out["featurizer.fb_f32"] = fb_f32.contiguous()
    out["featurizer.window_f32"] = win_f32.contiguous()

    # 2. Subsampler (pre_encode)
    for idx in (0, 2, 5):
        out[f"enc.pre.conv{idx}.w"] = sd[f"encoder.pre_encode.conv.{idx}.weight"].squeeze(1).to(torch.bfloat16).contiguous()
        out[f"enc.pre.conv{idx}.b"] = sd[f"encoder.pre_encode.conv.{idx}.bias"].to(torch.bfloat16).contiguous()
    for idx in (3, 6):
        out[f"enc.pre.conv{idx}.w"] = sd[f"encoder.pre_encode.conv.{idx}.weight"].squeeze(-1).squeeze(-1).to(torch.bfloat16).contiguous()
        out[f"enc.pre.conv{idx}.b"] = sd[f"encoder.pre_encode.conv.{idx}.bias"].to(torch.bfloat16).contiguous()
    out["enc.pre.out.w"] = sd["encoder.pre_encode.out.weight"].to(torch.bfloat16).contiguous()
    out["enc.pre.out.b"] = sd["encoder.pre_encode.out.bias"].to(torch.bfloat16).contiguous()

    # 3. 48 Conformer encoder layers (with BatchNorm1d folded into depthwise_conv)
    num_enc_layers = 48
    for l in range(num_enc_layers):
        p = f"encoder.layers.{l}"
        q = f"enc.l.{l}"
        out[f"{q}.norm_ff1"] = sd[f"{p}.norm_feed_forward1.weight"].to(torch.bfloat16).contiguous()
        for proj in ("gate", "up", "down"):
            out[f"{q}.ff1.{proj}.w"] = sd[f"{p}.feed_forward1.{proj}_proj.weight"].to(torch.bfloat16).contiguous()
            out[f"{q}.ff1.{proj}.b"] = sd[f"{p}.feed_forward1.{proj}_proj.bias"].to(torch.bfloat16).contiguous()

        out[f"{q}.norm_att"] = sd[f"{p}.norm_self_att.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.att.q.w"] = sd[f"{p}.self_attn.linear_q.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.att.k.w"] = sd[f"{p}.self_attn.linear_k.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.att.v.w"] = sd[f"{p}.self_attn.linear_v.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.att.o.w"] = sd[f"{p}.self_attn.linear_out.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.att.o.b"] = sd[f"{p}.self_attn.linear_out.bias"].to(torch.bfloat16).contiguous()
        out[f"{q}.att.q_norm"] = sd[f"{p}.self_attn.q_norm.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.att.k_norm"] = sd[f"{p}.self_attn.k_norm.weight"].to(torch.bfloat16).contiguous()

        out[f"{q}.norm_conv"] = sd[f"{p}.norm_conv.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.conv.pw1.w"] = sd[f"{p}.conv.pointwise_conv1.weight"].squeeze(-1).to(torch.bfloat16).contiguous()
        out[f"{q}.conv.pw1.b"] = sd[f"{p}.conv.pointwise_conv1.bias"].to(torch.bfloat16).contiguous()
        dw_w, dw_b = fold_batch_norm_into_depthwise(
            sd[f"{p}.conv.depthwise_conv.weight"],
            sd[f"{p}.conv.depthwise_conv.bias"],
            sd[f"{p}.conv.batch_norm.weight"],
            sd[f"{p}.conv.batch_norm.bias"],
            sd[f"{p}.conv.batch_norm.running_mean"],
            sd[f"{p}.conv.batch_norm.running_var"],
            eps=1e-5,
        )
        out[f"{q}.conv.dw.w"] = dw_w
        out[f"{q}.conv.dw.b"] = dw_b
        out[f"{q}.conv.pw2.w"] = sd[f"{p}.conv.pointwise_conv2.weight"].squeeze(-1).to(torch.bfloat16).contiguous()
        out[f"{q}.conv.pw2.b"] = sd[f"{p}.conv.pointwise_conv2.bias"].to(torch.bfloat16).contiguous()

        out[f"{q}.norm_ff2"] = sd[f"{p}.norm_feed_forward2.weight"].to(torch.bfloat16).contiguous()
        for proj in ("gate", "up", "down"):
            out[f"{q}.ff2.{proj}.w"] = sd[f"{p}.feed_forward2.{proj}_proj.weight"].to(torch.bfloat16).contiguous()
            out[f"{q}.ff2.{proj}.b"] = sd[f"{p}.feed_forward2.{proj}_proj.bias"].to(torch.bfloat16).contiguous()

    out["enc.final_norm"] = sd["encoder.final_norm.weight"].to(torch.bfloat16).contiguous()
    out["dec.bridge.w"] = sd["transf_decoder._decoder.encoder_bridge.weight"].to(torch.bfloat16).contiguous()

    # 4. 8-layer Transformer decoder + tied token embedding / LM head
    out["dec.embed.w"] = sd["transf_decoder._decoder.embedding.token_embedding.weight"].to(torch.bfloat16).contiguous()
    num_dec_layers = 8
    for l in range(num_dec_layers):
        p = f"transf_decoder._decoder.layers.{l}"
        q = f"dec.l.{l}"
        out[f"{q}.self_norm"] = sd[f"{p}.self_norm.weight"].to(torch.bfloat16).contiguous()
        for proj in ("q", "k", "v", "o"):
            out[f"{q}.self.{proj}.w"] = sd[f"{p}.self_attention.{proj}_proj.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.self.q_norm"] = sd[f"{p}.self_attention.q_norm.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.self.k_norm"] = sd[f"{p}.self_attention.k_norm.weight"].to(torch.bfloat16).contiguous()

        out[f"{q}.cross_norm"] = sd[f"{p}.cross_norm.weight"].to(torch.bfloat16).contiguous()
        for proj in ("q", "k", "v", "o"):
            out[f"{q}.cross.{proj}.w"] = sd[f"{p}.cross_attention.{proj}_proj.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.cross.q_norm"] = sd[f"{p}.cross_attention.q_norm.weight"].to(torch.bfloat16).contiguous()
        out[f"{q}.cross.k_norm"] = sd[f"{p}.cross_attention.k_norm.weight"].to(torch.bfloat16).contiguous()

        out[f"{q}.ffn_norm"] = sd[f"{p}.ffn_norm.weight"].to(torch.bfloat16).contiguous()
        for proj in ("gate", "up", "down"):
            out[f"{q}.ffn.{proj}.w"] = sd[f"{p}.ffn.{proj}_proj.weight"].to(torch.bfloat16).contiguous()

    out["dec.final_norm"] = sd["transf_decoder._decoder.final_norm.weight"].to(torch.bfloat16).contiguous()

    if args.keep_alignment:
        for k, v in sd.items():
            if k.startswith("aux_ctc."):
                out[k] = v.to(torch.bfloat16).contiguous()

    out_path = param_dir / "cohere_asr2_bf16.safetensors"
    out_tmp = out_path.with_suffix(".safetensors.part")
    try:
        save_file(out, str(out_tmp))
        out_tmp.replace(out_path)
    except BaseException:
        out_tmp.unlink(missing_ok=True)
        raise
    total_mb = out_path.stat().st_size / (1024 * 1024)
    print(f"Wrote {out_path} ({len(out)} tensors, {total_mb:.1f} MiB) in {time.perf_counter() - t0:.2f}s")
    print(f"Ready: {args.pkg_dir}")


if __name__ == "__main__":
    main()
