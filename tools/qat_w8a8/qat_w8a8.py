"""
Symmetric W8A8 INT8 Quantization-Aware Training (QAT) + Binary Export for PyTorch.

Quantization contract (matches `w8a8_gemm.rs` bit-for-bit):
- Weights: symmetric per-output-row INT8 in [-127, +127] (never -128):
    w_scale[r] = max(|W[r, :]|) / 127.0
    w_q[r, k]  = clamp(round_half_to_even(W[r, k] / w_scale[r]), -127, 127)
- Activations: symmetric per-token INT8 in [-127, +127] (never -128):
    x_scale[t] = max(|X[t, :]|) / 127.0
    x_q[t, k]  = clamp(round_half_to_even(X[t, k] / x_scale[t]), -127, 127)
- GEMM:
    acc_i32[t, r] = sum_k (int32(x_q[t, k]) * int32(w_q[r, k]))
    Y[t, r]       = float32(acc_i32[t, r]) * (x_scale[t] * w_scale[r]) + bias[r]

Usage in training:
    # 1. Replace heavy hidden nn.Linear layers with QatLinearW8A8 (or call convert_linear_to_qat).
    # 2. Train normally with qat_enabled=False for 70-80% of epochs.
    # 3. Optionally fold SmoothQuant migration scales from LayerNorm -> QatLinearW8A8.
    # 4. Call set_qat_enabled(model, True) for the final 20-30% epochs (cosine LR ~0.1-0.2x).
    # 5. Export quantized layers via `export_w8a8_layer` / `save_w8a8_bundle`.
"""

from __future__ import annotations

import struct
from dataclasses import dataclass
from typing import Iterable, Optional

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

EPS = 1e-12
MAGIC = b"W8A8LIN1"  # 8-byte magic for standalone layer bundle


def fake_quant_sym_i8(x: torch.Tensor, dim: int = -1, eps: float = EPS) -> torch.Tensor:
    """Symmetric per-slice INT8 fake quantization in [-127, +127] with STE."""
    amax = x.detach().abs().amax(dim=dim, keepdim=True)
    scale = (amax / 127.0).clamp(min=eps)
    q = (x / scale).round().clamp(-127.0, 127.0) * scale
    q = torch.where(amax > eps, q, torch.zeros_like(q))
    return x + (q - x).detach()


class QatLinearW8A8(nn.Linear):
    """Drop-in nn.Linear with switchable symmetric W8A8 STE quantization."""

    def __init__(
        self,
        in_features: int,
        out_features: int,
        bias: bool = True,
        *,
        quantize_activations: bool = True,
        qat_enabled: bool = False,
    ) -> None:
        super().__init__(in_features, out_features, bias=bias)
        self.quantize_activations = quantize_activations
        self.qat_enabled = qat_enabled

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        if not self.qat_enabled:
            return F.linear(x, self.weight, self.bias)
        w = fake_quant_sym_i8(self.weight, dim=-1)
        if self.quantize_activations:
            x = fake_quant_sym_i8(x, dim=-1)
        return F.linear(x, w, self.bias)


def convert_linear_to_qat(
    module: nn.Module,
    *,
    skip_names: Iterable[str] = (),
    min_params: int = 4096,
    quantize_activations: bool = True,
) -> int:
    """In-place replace qualifying nn.Linear children with QatLinearW8A8."""
    skip = set(skip_names)
    replaced = 0

    def _walk(parent: nn.Module, prefix: str = "") -> None:
        nonlocal replaced
        for name, child in list(parent.named_children()):
            full = f"{prefix}.{name}" if prefix else name
            if full in skip or name in skip:
                continue
            if isinstance(child, nn.Linear) and not isinstance(child, QatLinearW8A8):
                if child.in_features * child.out_features >= min_params:
                    qat = QatLinearW8A8(
                        child.in_features,
                        child.out_features,
                        bias=child.bias is not None,
                        quantize_activations=quantize_activations,
                        qat_enabled=False,
                    ).to(device=child.weight.device, dtype=child.weight.dtype)
                    with torch.no_grad():
                        qat.weight.copy_(child.weight)
                        if child.bias is not None and qat.bias is not None:
                            qat.bias.copy_(child.bias)
                    setattr(parent, name, qat)
                    replaced += 1
                    continue
            _walk(child, full)

    _walk(module)
    return replaced


def set_qat_enabled(module: nn.Module, enabled: bool) -> None:
    for m in module.modules():
        if isinstance(m, QatLinearW8A8):
            m.qat_enabled = enabled


@torch.no_grad()
def apply_smoothquant_ln_linear(
    norm: nn.LayerNorm,
    linears: list[nn.Linear],
    act_absmax: torch.Tensor,
    alpha: float = 0.5,
) -> torch.Tensor:
    """
    One-shot SmoothQuant migration from LayerNorm output into downstream Linear(s):
        s_j = max(|X_j|)^alpha / max_r(|W_rj|)^(1 - alpha)
    Folds `1/s` into `norm.weight`/`norm.bias` and `s` into each `linear.weight[:, j]`.
    Call once right before enabling QAT on models with strong activation outliers.
    """
    w_max = torch.zeros_like(act_absmax)
    for lin in linears:
        w_max = torch.maximum(w_max, lin.weight.abs().amax(dim=0))
    scale = (act_absmax.clamp(min=1e-5).pow(alpha) / w_max.clamp(min=1e-5).pow(1.0 - alpha))
    scale = scale.clamp(min=1e-3, max=1e3)
    if norm.weight is not None:
        norm.weight.div_(scale)
    if norm.bias is not None:
        norm.bias.div_(scale)
    for lin in linears:
        lin.weight.mul_(scale.unsqueeze(0))
    return scale


@dataclass
class QuantizedW8A8Layer:
    out_features: int
    in_features: int
    w_q: np.ndarray        # int8  [out_features, in_features], values in [-127, 127]
    w_scale: np.ndarray    # float32 [out_features]
    w_row_sum: np.ndarray  # int32   [out_features], sum_k w_q[r, k] (for AVX-512-VNNI u8+128 offset)
    bias: np.ndarray       # float32 [out_features]

    def to_bytes(self) -> bytes:
        header = struct.pack("<II", self.out_features, self.in_features)
        return (
            header
            + self.w_q.astype("<i1", copy=False).tobytes()
            + self.w_scale.astype("<f4", copy=False).tobytes()
            + self.w_row_sum.astype("<i4", copy=False).tobytes()
            + self.bias.astype("<f4", copy=False).tobytes()
        )

    def forward_exact_i32(self, x_f32: np.ndarray) -> np.ndarray:
        """Reference forward matching `w8a8_gemm.rs` bit-for-bit."""
        x = np.asarray(x_f32, dtype=np.float32)
        orig_shape = x.shape[:-1]
        x2 = x.reshape(-1, self.in_features)
        m = x2.shape[0]
        amax = np.max(np.abs(x2), axis=1)
        x_scale = np.where(amax > EPS, amax / np.float32(127.0), np.float32(0.0)).astype(np.float32)
        inv_s = np.where(amax > EPS, np.float32(127.0) / np.where(amax > EPS, amax, np.float32(1.0)), np.float32(0.0))
        x_q = np.clip(np.rint(x2 * inv_s[:, None]), -127, 127).astype(np.int8)
        x_q[amax <= EPS] = 0
        acc = x_q.astype(np.int32) @ self.w_q.astype(np.int32).T  # exact int32 dot
        y = acc.astype(np.float32) * (x_scale[:, None] * self.w_scale[None, :]) + self.bias[None, :]
        return y.reshape(*orig_shape, self.out_features)


@torch.no_grad()
def export_w8a8_layer(layer: nn.Linear) -> QuantizedW8A8Layer:
    w = layer.weight.detach().float().cpu().numpy()
    out_d, in_d = w.shape
    amax = np.max(np.abs(w), axis=1)
    w_scale = np.where(amax > EPS, amax / np.float32(127.0), np.float32(0.0)).astype(np.float32)
    inv_s = np.where(amax > EPS, np.float32(127.0) / np.where(amax > EPS, amax, np.float32(1.0)), np.float32(0.0))
    w_q = np.clip(np.rint(w * inv_s[:, None]), -127, 127).astype(np.int8)
    w_q[amax <= EPS] = 0
    w_row_sum = w_q.astype(np.int32).sum(axis=1)
    bias = (
        layer.bias.detach().float().cpu().numpy().astype(np.float32)
        if layer.bias is not None
        else np.zeros(out_d, dtype=np.float32)
    )
    return QuantizedW8A8Layer(out_d, in_d, w_q, w_scale, w_row_sum, bias)


def save_w8a8_bundle(path: str, layers: list[tuple[str, nn.Linear]]) -> None:
    """Save named Linear layers in a tiny self-describing binary bundle."""
    with open(path, "wb") as f:
        f.write(MAGIC)
        f.write(struct.pack("<I", len(layers)))
        for name, lin in layers:
            nb = name.encode("utf-8")
            f.write(struct.pack("<I", len(nb)))
            f.write(nb)
            f.write(export_w8a8_layer(lin).to_bytes())


if __name__ == "__main__":
    torch.manual_seed(0)
    lin = QatLinearW8A8(192, 256, qat_enabled=True)
    x = torch.randn(37, 192)
    with torch.no_grad():
        y_qat = lin(x).numpy()
    exported = export_w8a8_layer(lin)
    y_ref = exported.forward_exact_i32(x.numpy())
    max_err = float(np.max(np.abs(y_qat - y_ref)))
    assert max_err < 1e-5, f"QAT vs integer ref mismatch: {max_err}"
    print(f"OK: QatLinearW8A8 vs exact i32 reference max_err = {max_err:.2e}")
