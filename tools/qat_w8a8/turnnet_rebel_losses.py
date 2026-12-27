"""
Standalone PyTorch helpers for depth-limited Turn Value Nets plugged into Flop ReBeL CFR.

Addresses three failure modes observed when moving from offline turn-net MSE to live flop CFR:
1. Active-range zero-sum + dedicated scalar `shift` head (prevents ReBeL refresh drift).
2. Train-vs-inference `r=0, eq=0` zero-reach dropout on folded combos (fixes +Q(call) bias
   when live CFR queries folded combos at exact zero reach without a query-prior floor).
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
    Under card removal (blockers), pass blocker-weighted marginal reach (i.e. each combo's
    dealt weight against the opponent's active range) for exact dealt zero-sum.
    """
    d_f32 = d_raw.float()
    w = reach.float().clamp(min=0.0)
    w_sum = w.sum(dim=-1, keepdim=True)
    has_mass = w_sum > eps
    w_norm = torch.where(has_mass, w / w_sum.clamp(min=eps), torch.zeros_like(w))
    mean_active = (w_norm * d_f32).sum(dim=-1, keepdim=True)  # [B, 2, 1]
    centered = d_f32 - mean_active
    half = 0.5 * shift.float().view(-1, 1, 1)
    sign = torch.tensor([1.0, -1.0], device=d_raw.device, dtype=torch.float32).view(1, 2, 1)
    return (centered + sign * half).to(dtype=d_raw.dtype)


def apply_zero_reach_dropout(
    reach_in: torch.Tensor,    # [B, 2, N] input range weights fed to the net
    eq_in: torch.Tensor,       # [B, 2, N] input conditional showdown equity vs opponent
    fold_mask: torch.Tensor,   # [B, 2, N] bool mask of folded/off-support combos (e.g. mix-floor combos)
    p_drop: float = 0.65,
) -> tuple[torch.Tensor, torch.Tensor]:
    """
    Simulate live CFR's exact zero-reach folded tokens during training:
    When a combo is folded in live flop CFR (without a query-prior floor), BOTH its reach
    AND its conditional equity drop to exact 0.0. Randomly zeroing BOTH inputs on `fold_mask`
    combos (while still supervising against their true turn EV targets) prevents folded combos
    from going OOD and snapping back to d ~= 0 at inference.
    """
    if p_drop <= 0.0:
        return reach_in, eq_in
    b = reach_in.shape[0]
    sample_apply = torch.rand(b, 1, 1, device=reach_in.device) < p_drop
    zero_out = sample_apply & fold_mask.bool()
    r_f32 = torch.where(zero_out, torch.zeros_like(reach_in, dtype=torch.float32), reach_in.float())
    e_out = torch.where(zero_out, torch.zeros_like(eq_in), eq_in)
    # Renormalize ONLY rows where dropout actually fired (leaves unmasked samples untouched, AMP-safe).
    row_changed = zero_out.any(dim=-1, keepdim=True)
    r_sum = r_f32.sum(dim=-1, keepdim=True)
    r_norm = torch.where(r_sum > 1e-8, r_f32 / r_sum.clamp(min=1e-8), torch.zeros_like(r_f32))
    r_out = torch.where(row_changed, r_norm, reach_in.float()).to(dtype=reach_in.dtype)
    return r_out, e_out


def loss_fold_gap(
    d_pred: torch.Tensor,      # [B, 2, N] predicted residuals (after centering)
    d_tgt: torch.Tensor,       # [B, 2, N] ground-truth residuals
    active_mask: torch.Tensor, # [B, 2, N] bool mask of active-range combos
    fold_mask: torch.Tensor,   # [B, 2, N] bool mask of folded/off-support combos
    active_reach: torch.Tensor | None = None,  # optional [B, 2, N] reach weights for mean_active
    min_fold_combos: int = 4,
    beta: float = 0.02,
    eps: float = 1e-8,
) -> torch.Tensor:
    """
    Explicit SmoothL1/Huber supervision on the off-support mean gap:
        gap(d) = mean_fold(d) - mean_active(d)
    Enforces strict mask disjointness (`fold_only = fold_mask & ~active_mask`) and uses
    reach-weighted `mean_active` when `active_reach` is provided (matching
    `active_centered_zero_sum_shift`).
    """
    act_m = active_mask.bool()
    fold_only = fold_mask.bool() & ~act_m
    f_cnt = fold_only.float().sum(dim=-1)  # [B, 2]
    d_p = d_pred.float()
    # Zero out masked entries via torch.where so NaN board-blocked combos never poison sums.
    zeros = torch.zeros_like(d_p)
    d_t_act = torch.where(act_m, d_tgt.float(), zeros)
    d_t_fold = torch.where(fold_only, d_tgt.float(), zeros)
    d_p_act = torch.where(act_m, d_p, zeros)
    d_p_fold = torch.where(fold_only, d_p, zeros)

    if active_reach is not None:
        w_a = torch.where(act_m, active_reach.float().clamp(min=0.0), zeros)
        a_mass = w_a.sum(dim=-1)
        valid = (a_mass > eps) & (f_cnt >= float(min_fold_combos))
        if not valid.any():
            return d_pred.sum() * 0.0
        w_a_norm = w_a / a_mass.unsqueeze(-1).clamp(min=eps)
        mean_act_pred = (d_p_act * w_a_norm).sum(dim=-1)
        mean_act_tgt = (d_t_act * w_a_norm).sum(dim=-1)
    else:
        a_cnt = act_m.float().sum(dim=-1)
        valid = (a_cnt >= 1.0) & (f_cnt >= float(min_fold_combos))
        if not valid.any():
            return d_pred.sum() * 0.0
        mean_act_pred = d_p_act.sum(dim=-1) / a_cnt.clamp(min=1.0)
        mean_act_tgt = d_t_act.sum(dim=-1) / a_cnt.clamp(min=1.0)

    mean_fold_pred = d_p_fold.sum(dim=-1) / f_cnt.clamp(min=1.0)
    mean_fold_tgt = d_t_fold.sum(dim=-1) / f_cnt.clamp(min=1.0)

    gap_pred = mean_fold_pred - mean_act_pred
    gap_tgt = mean_fold_tgt - mean_act_tgt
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
    net_sum = (w_norm * d_out).sum(dim=-1).sum(dim=-1)
    assert float(net_sum.abs().max()) < 1e-6, f"Zero-sum violated: {net_sum}"

    # All-zero reach edge case stays finite
    d_zero = active_centered_zero_sum_shift(d_raw, shift, torch.zeros_like(reach))
    assert torch.all(torch.isfinite(d_zero))

    r_aug, e_aug = apply_zero_reach_dropout(reach, torch.rand(B, 2, N), fold_mask, p_drop=1.0)
    assert float(r_aug[fold_mask].abs().max()) == 0.0
    assert float(e_aug[fold_mask].abs().max()) == 0.0

    lg_unw = loss_fold_gap(d_out, d_raw * 0.8, active_mask, fold_mask)
    lg_w = loss_fold_gap(d_out, d_raw * 0.8, active_mask, fold_mask, active_reach=reach_active)
    assert torch.isfinite(lg_unw) and float(lg_unw) > 0.0
    assert torch.isfinite(lg_w) and float(lg_w) > 0.0

    # Board-blocked NaN targets outside active/fold masks must not poison loss or gradients,
    # and empty-valid batches must remain differentiable (DDP-safe).
    d_req = d_out.detach().clone().requires_grad_(True)
    d_tgt_nan = (d_raw * 0.8).clone()
    blocked = torch.zeros_like(active_mask)
    blocked[:, :, 0] = True
    d_tgt_nan[blocked] = float("nan")
    lg_nan_safe = loss_fold_gap(d_req, d_tgt_nan, active_mask & ~blocked, fold_mask & ~blocked)
    assert torch.isfinite(lg_nan_safe)
    lg_nan_safe.backward()
    assert d_req.grad is not None and torch.all(torch.isfinite(d_req.grad))

    d_req2 = d_out.detach().clone().requires_grad_(True)
    lg_empty = loss_fold_gap(d_req2, d_tgt_nan, active_mask, torch.zeros_like(fold_mask))
    assert float(lg_empty) == 0.0 and lg_empty.requires_grad
    lg_empty.backward()
    assert d_req2.grad is not None and float(d_req2.grad.abs().max()) == 0.0

    print(
        f"OK: zero-sum max={float(net_sum.abs().max()):.2e}, "
        f"loss_fold_gap(unw={float(lg_unw):.5f}, reach_w={float(lg_w):.5f}), NaN & DDP guards PASS"
    )
