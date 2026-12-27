"""
Standalone PyTorch helpers for depth-limited Turn Value Nets plugged into Flop ReBeL CFR.

Addresses three failure modes observed when moving from offline turn-net MSE to live flop CFR:
1. Active-range zero-sum + dedicated scalar `shift` head (prevents ReBeL refresh drift).
2. Train-vs-inference `r=0, eq=0` zero-reach dropout on folded combos (fixes +Q(call) bias).
3. Explicit off-support mean-gap Huber loss `L_fold_gap` (anchors fold/call threshold directly).
"""

from __future__ import annotations

import torch
import torch.nn.functional as F


def active_centered_zero_sum_shift(
    d_raw: torch.Tensor,      # [B, 2, N] raw per-hand residual (EV - eq_sd)
    shift: torch.Tensor,      # [B, 1]    dedicated scalar shift head (net range EV advantage)
    reach: torch.Tensor,      # [B, 2, N] active reach weights (>= 0)
    eps: float = 1e-8,
) -> torch.Tensor:
    """
    Center each player's residual on their active reach weights and add +/- 0.5 * shift.
    Guarantees:
        sum_i w_oop[i] * d_out[0, i] + sum_j w_ip[j] * d_out[1, j] == 0
    on every leaf evaluation (zero-sum minus rake when rake is handled separately).
    """
    w = reach.clamp(min=0.0)
    w_sum = w.sum(dim=-1, keepdim=True).clamp(min=eps)
    w_norm = w / w_sum
    mean_active = (w_norm * d_raw).sum(dim=-1, keepdim=True)  # [B, 2, 1]
    centered = d_raw - mean_active
    half = 0.5 * shift.view(-1, 1, 1)
    sign = torch.tensor([1.0, -1.0], device=d_raw.device, dtype=d_raw.dtype).view(1, 2, 1)
    return centered + sign * half


def apply_zero_reach_dropout(
    reach_in: torch.Tensor,    # [B, 2, N] input range weights fed to the net
    eq_in: torch.Tensor,       # [B, 2, N] input conditional showdown equity vs opponent
    fold_mask: torch.Tensor,   # [B, 2, N] bool mask of folded/off-support combos (e.g. mix-floor combos)
    p_drop: float = 0.65,
) -> tuple[torch.Tensor, torch.Tensor]:
    """
    Simulate live CFR's exact zero-reach folded tokens during training:
    When a combo is folded in live flop CFR, BOTH its reach AND its conditional equity
    (if computed over surviving combos) drop to exact 0.0. Randomly zeroing BOTH inputs
    on `fold_mask` combos (while still supervising against their true turn EV targets)
    prevents folded combos from going OOD and snapping back to d ~= 0 at inference.
    """
    if p_drop <= 0.0:
        return reach_in, eq_in
    b = reach_in.shape[0]
    sample_apply = (torch.rand(b, 1, 1, device=reach_in.device) < p_drop)
    zero_out = sample_apply & fold_mask
    r_out = torch.where(zero_out, torch.zeros_like(reach_in), reach_in)
    e_out = torch.where(zero_out, torch.zeros_like(eq_in), eq_in)
    # Renormalize surviving active reach per player to match live CFR normalization
    r_sum = r_out.sum(dim=-1, keepdim=True)
    r_out = torch.where(r_sum > 1e-8, r_out / r_sum.clamp(min=1e-8), r_out)
    return r_out, e_out


def loss_fold_gap(
    d_pred: torch.Tensor,      # [B, 2, N] predicted residuals (after centering)
    d_tgt: torch.Tensor,       # [B, 2, N] ground-truth residuals
    active_mask: torch.Tensor, # [B, 2, N] bool mask of active-range combos
    fold_mask: torch.Tensor,   # [B, 2, N] bool mask of folded/off-support combos
    min_fold_combos: int = 4,
    beta: float = 0.02,
) -> torch.Tensor:
    """
    Explicit SmoothL1/Huber supervision on the off-support mean gap:
        gap(d) = mean_fold(d) - mean_active(d)
    Directly anchors the fold/call boundary against systematic +Q(call) drift.
    """
    a_cnt = active_mask.float().sum(dim=-1)  # [B, 2]
    f_cnt = fold_mask.float().sum(dim=-1)    # [B, 2]
    valid = (a_cnt >= 1.0) & (f_cnt >= float(min_fold_combos))
    if not valid.any():
        return d_pred.new_zeros(())

    def _mean(x: torch.Tensor, m: torch.Tensor, cnt: torch.Tensor) -> torch.Tensor:
        return (x * m.float()).sum(dim=-1) / cnt.clamp(min=1.0)

    gap_pred = _mean(d_pred, fold_mask, f_cnt) - _mean(d_pred, active_mask, a_cnt)
    gap_tgt = _mean(d_tgt, fold_mask, f_cnt) - _mean(d_tgt, active_mask, a_cnt)
    per_side = F.smooth_l1_loss(gap_pred, gap_tgt, beta=beta, reduction="none")
    return per_side[valid].mean()


if __name__ == "__main__":
    torch.manual_seed(0)
    B, N = 8, 169
    d_raw = torch.randn(B, 2, N) * 0.1
    shift = torch.randn(B, 1) * 0.05
    reach = torch.rand(B, 2, N)
    fold_mask = reach < 0.35
    active_mask = ~fold_mask
    reach_active = torch.where(active_mask, reach, torch.zeros_like(reach))

    d_out = active_centered_zero_sum_shift(d_raw, shift, reach_active)
    w_norm = reach_active / reach_active.sum(dim=-1, keepdim=True)
    net_sum = (w_norm * d_out).sum(dim=-1).sum(dim=-1)  # [B]
    assert float(net_sum.abs().max()) < 1e-6, f"Zero-sum violated: {net_sum}"

    r_aug, e_aug = apply_zero_reach_dropout(reach, torch.rand(B, 2, N), fold_mask, p_drop=1.0)
    assert float(r_aug[fold_mask].abs().max()) == 0.0
    assert float(e_aug[fold_mask].abs().max()) == 0.0

    lg = loss_fold_gap(d_out, d_raw * 0.8, active_mask, fold_mask)
    assert torch.isfinite(lg) and float(lg) > 0.0
    print(f"OK: zero-sum max={float(net_sum.abs().max()):.2e}, loss_fold_gap={float(lg):.5f}")
