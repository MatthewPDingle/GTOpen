"""
Symmetric W8A8 INT8 Quantization-Aware Training (QAT) + Binary Export for PyTorch.

Quantization contract (matches `crates/solver/examples/w8a8_gemm_bench.rs` bit-for-bit):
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
from typing import Iterable

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

EPS = 1e-12
MAGIC = b"W8A8LIN1"  # 8-byte magic for standalone layer bundle


def fake_quant_sym_i8(x: torch.Tensor, dim: int = -1, eps: float = EPS) -> torch.Tensor:
    """Symmetric per-slice INT8 fake quantization in [-127, +127] with STE (AMP-safe, matches Rust/export)."""
    x_f32 = x.float()
    amax = x_f32.detach().abs().amax(dim=dim, keepdim=True)
    valid = torch.isfinite(amax) & (amax > eps)
    safe_amax = torch.where(valid, amax, torch.ones_like(amax))
    scale = safe_amax / 127.0
    inv_s = 127.0 / safe_amax
    q = (x_f32 * inv_s).round().clamp(-127.0, 127.0) * scale
    q = torch.where(valid, q, torch.zeros_like(q)).to(dtype=x.dtype)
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
                        qat.weight.requires_grad_(child.weight.requires_grad)
                        if child.bias is not None and qat.bias is not None:
                            qat.bias.copy_(child.bias)
                            qat.bias.requires_grad_(child.bias.requires_grad)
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
    if not norm.elementwise_affine or norm.weight is None:
        raise ValueError("apply_smoothquant_ln_linear requires LayerNorm with elementwise_affine=True")
    if not linears:
        raise ValueError("linears must be non-empty")
    dim = norm.weight.shape[0]
    if act_absmax.shape != (dim,):
        raise ValueError(f"act_absmax shape {tuple(act_absmax.shape)} != ({dim},)")
    for lin in linears:
        if lin.in_features != dim:
            raise ValueError(f"linear in_features {lin.in_features} != LayerNorm dim {dim}")

    act = act_absmax.to(device=norm.weight.device, dtype=torch.float32)
    w_max = torch.zeros_like(act)
    for lin in linears:
        w_max = torch.maximum(
            w_max,
            lin.weight.detach().to(device=norm.weight.device, dtype=torch.float32).abs().amax(dim=0),
        )
    scale = act.clamp(min=1e-5).pow(alpha) / w_max.clamp(min=1e-5).pow(1.0 - alpha)
    scale = scale.clamp(min=1e-3, max=1e3).to(dtype=norm.weight.dtype)
    norm.weight.div_(scale)
    if norm.bias is not None:
        norm.bias.div_(scale)
    for lin in linears:
        lin.weight.mul_(scale.to(device=lin.weight.device, dtype=lin.weight.dtype).unsqueeze(0))
    return scale


def _quantize_rows_np(x2: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Symmetric per-row [-127, +127] quantization with NaN/Inf/zero/empty-row safety."""
    x2 = np.asarray(x2, dtype=np.float32)
    if x2.shape[1] == 0:
        return np.zeros((x2.shape[0], 0), dtype=np.int8), np.zeros(x2.shape[0], dtype=np.float32)
    amax = np.max(np.abs(x2), axis=1)
    valid = np.isfinite(amax) & (amax > np.float32(EPS))
    safe_amax = np.where(valid, amax, np.float32(1.0))
    scale = np.where(valid, safe_amax / np.float32(127.0), np.float32(0.0)).astype(np.float32)
    inv_s = np.where(valid, np.float32(127.0) / safe_amax, np.float32(0.0)).astype(np.float32)
    # Replace non-finite rows before rint so invalid inputs never produce undefined int8 casts.
    safe_x = np.where(valid[:, None], x2, np.float32(0.0))
    q = np.clip(np.rint(safe_x * inv_s[:, None]), -127, 127).astype(np.int8)
    q[~valid] = 0
    return q, scale


@dataclass
class QuantizedW8A8Layer:
    out_features: int
    in_features: int
    w_q: np.ndarray        # int8    [out_features, in_features], values in [-127, 127]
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

    @classmethod
    def from_buffer(
        cls, buf: memoryview | bytes | bytearray, offset: int = 0
    ) -> tuple["QuantizedW8A8Layer", int]:
        if offset + 8 > len(buf):
            raise ValueError("Truncated W8A8 layer header")
        out_d, in_d = struct.unpack_from("<II", buf, offset)
        offset += 8
        if in_d > 65_536:
            raise ValueError(f"in_features ({in_d}) exceeds 65536 VNNI i32 safety bound")
        n_w = out_d * in_d
        need = n_w + out_d * 12
        if offset + need > len(buf):
            raise ValueError("Truncated W8A8 layer payload")
        w_q = np.frombuffer(buf, dtype="<i1", count=n_w, offset=offset).reshape(out_d, in_d).copy()
        offset += n_w
        w_scale = np.frombuffer(buf, dtype="<f4", count=out_d, offset=offset).copy()
        offset += out_d * 4
        w_row_sum = np.frombuffer(buf, dtype="<i4", count=out_d, offset=offset).copy()
        offset += out_d * 4
        bias = np.frombuffer(buf, dtype="<f4", count=out_d, offset=offset).copy()
        offset += out_d * 4
        if np.any(w_q == -128):
            raise ValueError("w_q contains -128; symmetric [-127, 127] is required")
        if not (np.all(np.isfinite(w_scale)) and np.all(np.isfinite(bias))):
            raise ValueError("Non-finite w_scale or bias in W8A8 layer")
        expected_sum = w_q.astype(np.int32).sum(axis=1)
        if not np.array_equal(w_row_sum, expected_sum):
            raise ValueError("Corrupted w_row_sum (mismatch with sum_k w_q[r, k])")
        return cls(out_d, in_d, w_q, w_scale, w_row_sum, bias), offset

    def forward_exact_i32(self, x_f32: np.ndarray) -> np.ndarray:
        """Reference forward matching `w8a8_gemm_bench.rs` bit-for-bit."""
        x = np.asarray(x_f32, dtype=np.float32)
        orig_shape = x.shape[:-1]
        x2 = x.reshape(-1, self.in_features)
        x_q, x_scale = _quantize_rows_np(x2)
        # int64 accumulation avoids any int32 overflow even on wide layers before cast to f32.
        acc = x_q.astype(np.int64) @ self.w_q.astype(np.int64).T
        y = acc.astype(np.float32) * (x_scale[:, None] * self.w_scale[None, :]) + self.bias[None, :]
        return y.reshape(*orig_shape, self.out_features)


@torch.no_grad()
def export_w8a8_layer(layer: nn.Linear) -> QuantizedW8A8Layer:
    w = layer.weight.detach().float().cpu().numpy()
    if not np.all(np.isfinite(w)):
        raise ValueError("Cannot export W8A8 layer with non-finite weights")
    out_d, in_d = w.shape
    w_q, w_scale = _quantize_rows_np(w)
    w_row_sum = w_q.astype(np.int32).sum(axis=1)
    bias = (
        layer.bias.detach().float().cpu().numpy().astype(np.float32)
        if layer.bias is not None
        else np.zeros(out_d, dtype=np.float32)
    )
    if not np.all(np.isfinite(bias)):
        raise ValueError("Cannot export W8A8 layer with non-finite bias")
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


def load_w8a8_bundle(path: str) -> dict[str, QuantizedW8A8Layer]:
    """Load a binary bundle written by `save_w8a8_bundle`."""
    with open(path, "rb") as f:
        raw = memoryview(f.read())
    if bytes(raw[: len(MAGIC)]) != MAGIC:
        raise ValueError("Invalid W8A8 bundle magic")
    offset = len(MAGIC)
    (count,) = struct.unpack_from("<I", raw, offset)
    offset += 4
    out: dict[str, QuantizedW8A8Layer] = {}
    for _ in range(count):
        (nlen,) = struct.unpack_from("<I", raw, offset)
        offset += 4
        name = bytes(raw[offset : offset + nlen]).decode("utf-8")
        offset += nlen
        layer, offset = QuantizedW8A8Layer.from_buffer(raw, offset)
        out[name] = layer
    if offset != len(raw):
        raise ValueError(f"Trailing bytes in W8A8 bundle ({len(raw) - offset} bytes)")
    return out


if __name__ == "__main__":
    import os
    import tempfile

    torch.manual_seed(0)
    # 1. QAT forward vs exact integer reference parity
    lin = QatLinearW8A8(192, 256, qat_enabled=True)
    x = torch.randn(37, 192)
    with torch.no_grad():
        y_qat = lin(x).numpy()
    exported = export_w8a8_layer(lin)
    y_ref = exported.forward_exact_i32(x.numpy())
    max_err = float(np.max(np.abs(y_qat - y_ref)))
    assert max_err < 1e-5, f"QAT vs integer ref mismatch: {max_err}"

    # 2. NaN / Inf / all-zero row safety (matches Rust quantize_rows)
    x_edge = np.zeros((4, 192), dtype=np.float32)
    x_edge[1, 0] = np.nan
    x_edge[2, 5] = np.inf
    x_edge[3, :] = 1.0
    y_edge = exported.forward_exact_i32(x_edge)
    assert np.all(np.isfinite(y_edge)), "Non-finite output on NaN/Inf/zero edge rows"
    assert np.allclose(y_edge[0], exported.bias)
    assert np.allclose(y_edge[1], exported.bias)
    assert np.allclose(y_edge[2], exported.bias)

    # 3. SmoothQuant exact mathematical invariance in FP32 + affine guard
    ln = nn.LayerNorm(64)
    fc = nn.Linear(64, 48)
    x_sq = torch.randn(16, 64) * torch.linspace(0.2, 5.0, 64)
    with torch.no_grad():
        y_before = fc(ln(x_sq))
        act_max = ln(x_sq).abs().amax(dim=0)
        apply_smoothquant_ln_linear(ln, [fc], act_max, alpha=0.5)
        y_after = fc(ln(x_sq))
    sq_err = float((y_before - y_after).abs().max())
    assert sq_err < 1e-5, f"SmoothQuant invariance violated: {sq_err}"

    ln_no_aff = nn.LayerNorm(64, elementwise_affine=False)
    try:
        apply_smoothquant_ln_linear(ln_no_aff, [fc], act_max)
        raise AssertionError("Expected ValueError for elementwise_affine=False")
    except ValueError:
        pass

    # 3b. convert_linear_to_qat preserves requires_grad=False on frozen params
    frozen_mod = nn.Sequential(nn.Linear(16, 16))
    frozen_mod[0].weight.requires_grad_(False)
    frozen_mod[0].bias.requires_grad_(False)
    convert_linear_to_qat(frozen_mod)
    assert not frozen_mod[0].weight.requires_grad and not frozen_mod[0].bias.requires_grad

    # 4. Binary bundle round-trip + corrupted w_row_sum rejection
    with tempfile.NamedTemporaryFile(suffix=".w8a8", delete=False) as tf:
        bundle_path = tf.name
    try:
        save_w8a8_bundle(bundle_path, [("fc0", lin)])
        loaded = load_w8a8_bundle(bundle_path)
        assert np.array_equal(loaded["fc0"].forward_exact_i32(x.numpy()), y_ref)

        corrupted = bytearray(exported.to_bytes())
        # Corrupt the first i32 entry of w_row_sum (located right after header + w_q + w_scale)
        w_row_sum_off = 8 + exported.out_features * exported.in_features + exported.out_features * 4
        corrupted[w_row_sum_off] ^= 0x01
        try:
            QuantizedW8A8Layer.from_buffer(corrupted)
            raise AssertionError("Expected ValueError on corrupted w_row_sum")
        except ValueError:
            pass
    finally:
        os.remove(bundle_path)

    print(
        f"OK: QAT parity max_err={max_err:.2e} | SmoothQuant invariance={sq_err:.2e} | "
        "NaN/Inf/zero, guards & bundle round-trip PASS"
    )
