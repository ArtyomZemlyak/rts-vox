"""Shared bit-exact INT8 SCReLU forward pass & PyTorch Straight-Through Estimator (STE).

Matches Rust (`crates/modding/src/{walking_ml,battle_ai_ml}.rs`) and WGSL (`crates/gpu/src/ml_batch.rs`):
- Input quantization: round & clamp to `[-127, 127]` (`i8`)
- Layer 1: `acc1 = (b1[j] << 6) + sum_i(w1[j, i] * x[i])`; `z = clamp(acc1 >> 6, 0, 127)`; `h[j] = (z * z) >> 7`
- Layer 2: `acc2 = (b2[j] << 6) + sum_i(w2[j, i] * h[i])`; `out[j] = clamp(acc2 >> 6, -127, 127)`
"""

from __future__ import annotations

import math
from typing import Sequence


def round_half_away_from_zero(v: float) -> int:
    """Matches PyTorch / C `round()` on half-way values if needed; clamp to integer."""
    if v >= 0.0:
        return int(math.floor(v + 0.5))
    return -int(math.floor(-v + 0.5))


def quantize_i8_input(xs: Sequence[float | int]) -> list[int]:
    """Quantize input feature vector to `[-127, 127]` per feature contract."""
    out = []
    for v in xs:
        iv = v if isinstance(v, int) else int(round(float(v)))
        out.append(max(-127, min(127, iv)))
    return out


def eval_quant_screlu_int8_with_hidden(
    in_dim: int,
    hid_dim: int,
    out_dim: int,
    w1: Sequence[int],
    b1: Sequence[int],
    w2: Sequence[int],
    b2: Sequence[int],
    x: Sequence[int | float],
) -> tuple[list[int], list[int]]:
    """Pure-Python bit-exact reference matching Rust `eval_screlu_mlp_i8` (`(hidden_h, out)`)."""
    assert len(w1) == hid_dim * in_dim
    assert len(b1) == hid_dim
    assert len(w2) == out_dim * hid_dim
    assert len(b2) == out_dim
    xq = quantize_i8_input(x)
    assert len(xq) == in_dim

    hidden: list[int] = []
    for j in range(hid_dim):
        bj = max(-4096, min(4096, int(b1[j])))
        acc = bj << 6
        row = j * in_dim
        for i in range(in_dim):
            wj = max(-127, min(127, int(w1[row + i])))
            acc += wj * xq[i]
        # Python `>>` on signed int is exact arithmetic floor shift (`acc >> 6`), matching Rust `i32 >> 6`.
        z = max(0, min(127, acc >> 6))
        h = (z * z) >> 7
        hidden.append(h)

    outputs: list[int] = []
    for k in range(out_dim):
        bk = max(-4096, min(4096, int(b2[k])))
        acc2 = bk << 6
        row2 = k * hid_dim
        for j in range(hid_dim):
            wk = max(-127, min(127, int(w2[row2 + j])))
            acc2 += wk * hidden[j]
        out_k = max(-127, min(127, acc2 >> 6))
        outputs.append(out_k)

    return hidden, outputs


try:
    import torch
    import torch.nn as nn

    def ste_round_clamp(x: torch.Tensor, lo: float, hi: float) -> torch.Tensor:
        xc = x.clamp(lo, hi)
        return xc + (xc.round() - xc).detach()

    def ste_rshift(x: torch.Tensor, bits: int) -> torch.Tensor:
        scaled = x / float(1 << bits)
        return scaled + (torch.floor(scaled) - scaled).detach()

    def ste_clamp_leaky(x: torch.Tensor, lo: float, hi: float, slope: float = 0.02) -> torch.Tensor:
        hard = x.clamp(lo, hi)
        soft = torch.where(x < lo, lo + slope * (x - lo), torch.where(x > hi, hi + slope * (x - hi), x))
        return soft + (hard - soft).detach()

    class QuantSCReLU(nn.Module):
        """Exact Straight-Through Estimator (STE) matching Rust INT8 SCReLU `(acc >> 6).clamp(0,127)` -> `(z*z)>>7`."""

        def __init__(self, in_dim: int, hid_dim: int, out_dim: int, init_scale: float = 18.0) -> None:
            super().__init__()
            self.in_dim = in_dim
            self.hid_dim = hid_dim
            self.out_dim = out_dim
            self.w1 = nn.Parameter(torch.randn(hid_dim, in_dim) * init_scale)
            self.b1 = nn.Parameter(torch.zeros(hid_dim))
            self.w2 = nn.Parameter(torch.randn(out_dim, hid_dim) * init_scale)
            self.b2 = nn.Parameter(torch.zeros(out_dim))

        def forward_with_hidden(self, x: torch.Tensor) -> tuple[torch.Tensor, torch.Tensor]:
            xq = ste_round_clamp(x, -127.0, 127.0)
            w1 = ste_round_clamp(self.w1, -127.0, 127.0)
            b1 = ste_round_clamp(self.b1, -4096.0, 4096.0)
            w2 = ste_round_clamp(self.w2, -127.0, 127.0)
            b2 = ste_round_clamp(self.b2, -4096.0, 4096.0)
            acc1 = xq @ w1.t() + b1 * 64.0
            z = ste_clamp_leaky(ste_rshift(acc1, 6), 0.0, 127.0)
            h = ste_rshift(z * z, 7)
            acc2 = h @ w2.t() + b2 * 64.0
            out = ste_clamp_leaky(ste_rshift(acc2, 6), -127.0, 127.0)
            return h, out

        def forward(self, x: torch.Tensor) -> torch.Tensor:
            return self.forward_with_hidden(x)[1]

except ImportError:  # pragma: no cover - environments without PyTorch still get pure-Python reference & tests
    pass
