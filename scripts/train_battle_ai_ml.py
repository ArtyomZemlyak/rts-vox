#!/usr/bin/env python3
"""PyTorch QAT warm-start + Accelerated League Self-Play `sep-CMA-ES` (`pycma`) trainer
for the deterministic `INT8 SCReLU` Tactical Battle AI (`TargetHead: 24 -> 20 -> 4`):
- Focus-fire coordination & finishing wounded/leg-crippled targets
- Real 3D voxel terrain LOS & parabolic ballistic-arc occlusion awareness + flanking
- Standoff kiting (range advantage / wounded) & standing shield-dome / allied cover retreat
- Exact bit-identical `WGSL dot4I8Packed` quantization layout (`24 -> 20 -> 4`).
"""

from __future__ import annotations

import argparse
import subprocess
import time
from pathlib import Path

import cma
import numpy as np
import torch
import torch.nn as nn

TGT_IN, TGT_HID, TGT_OUT = 24, 20, 4


class QuantSCReLU(nn.Module):
    """Exact Straight-Through Estimator (STE) matching Rust INT8 SCReLU & WGSL dot4I8Packed."""

    def __init__(self, in_dim: int, hid_dim: int, out_dim: int) -> None:
        super().__init__()
        self.w1 = nn.Parameter(torch.randn(hid_dim, in_dim) * 16.0)
        self.b1 = nn.Parameter(torch.zeros(hid_dim))
        self.w2 = nn.Parameter(torch.randn(out_dim, hid_dim) * 16.0)
        self.b2 = nn.Parameter(torch.zeros(out_dim))

    @staticmethod
    def q_weight(w: torch.Tensor) -> torch.Tensor:
        qc = w.clamp(-127.0, 127.0)
        return qc + (qc.round() - qc).detach()

    @staticmethod
    def q_bias(b: torch.Tensor) -> torch.Tensor:
        qc = b.clamp(-4096.0, 4096.0)
        return qc + (qc.round() - qc).detach()

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        w1 = self.q_weight(self.w1)
        b1 = self.q_bias(self.b1)
        w2 = self.q_weight(self.w2)
        b2 = self.q_bias(self.b2)
        acc1 = x @ w1.t() + b1 * 64.0
        z = (acc1 / 64.0).clamp(0.0, 127.0)
        h = (z * z) / 128.0
        acc2 = h @ w2.t() + b2 * 64.0
        return (acc2 / 64.0).clamp(-127.0, 127.0)


def build_tactical_oracle_dataset(n_samples: int = 20000, seed: int = 20261123) -> tuple[torch.Tensor, torch.Tensor]:
    """Synthetic tactical oracle dataset spanning focus-fire, terrain LOS/flank, kiting, and shield cover."""
    rng = np.random.default_rng(seed)
    xs = np.zeros((n_samples, TGT_IN), dtype=np.float32)
    ys = np.zeros((n_samples, TGT_OUT), dtype=np.float32)

    for i in range(n_samples):
        dist_ratio = float(rng.uniform(8.0, 127.0))
        in_reach = 127.0 if dist_ratio <= 64.0 else -127.0
        is_current = 127.0 if rng.random() < 0.25 else 0.0

        los_clear_b = rng.random() < 0.65
        los_clear = 127.0 if los_clear_b else -127.0
        los_block_h = 0.0 if los_clear_b else float(rng.uniform(20.0, 127.0))
        arc_clear_b = los_clear_b or (rng.random() < 0.7)
        arc_clear = 127.0 if arc_clear_b else -127.0

        focus = float(rng.choice([0.0, 31.0, 63.0, 95.0, 127.0]))
        local_allies = float(rng.integers(1, 7) * 127 // 8)
        local_enemies = float(rng.integers(1, 7) * 127 // 8)
        force_ratio = float(np.clip((local_allies - local_enemies) * 2.0, -127.0, 127.0))

        target_dmg = float(rng.uniform(0.0, 127.0) if rng.random() < 0.6 else 0.0)
        target_legs = float(rng.choice([0.0, 0.0, 32.0, 64.0, 95.0]))
        target_armed = 127.0 if rng.random() < 0.85 else -127.0
        target_mobile = 127.0 if rng.random() < 0.8 else -127.0
        target_hv = float(rng.choice([-64.0, 0.0, 0.0, 127.0]))
        target_can_hit = 127.0 if (target_armed > 0 and dist_ratio < 76.0 and rng.random() < 0.7) else -127.0

        actor_health = float(rng.uniform(25.0, 127.0))
        actor_leg_health = float(rng.choice([127.0, 127.0, 95.0, 63.0]))
        actor_long_range = float(rng.choice([-64.0, 0.0, 0.0, 127.0]))
        range_adv = float(rng.uniform(-60.0, 127.0) if actor_long_range > 0 else rng.uniform(-90.0, 70.0))

        actor_in_shield = 127.0 if rng.random() < 0.2 else -127.0
        shield_nearby = float(rng.uniform(40.0, 127.0) if rng.random() < 0.55 else 0.0)
        target_in_shield = 127.0 if rng.random() < 0.2 else -127.0
        base_urgency = 127.0 if rng.random() < 0.15 else 0.0

        xs[i] = [
            dist_ratio,
            in_reach,
            is_current,
            los_clear,
            los_block_h,
            arc_clear,
            focus,
            local_allies,
            local_enemies,
            force_ratio,
            target_dmg,
            target_legs,
            target_armed,
            target_mobile,
            target_hv,
            target_can_hit,
            actor_health,
            actor_leg_health,
            actor_long_range,
            range_adv,
            actor_in_shield,
            shield_nearby,
            target_in_shield,
            base_urgency,
        ]

        # Expert tactical supervision:
        # out[0] = attack utility: clear LOS + focus fire + wounded finish + armed + in_reach - enemy shield
        can_shoot = los_clear_b or (actor_long_range > 64.0 and arc_clear_b)
        attack_u = (
            (55.0 if can_shoot else -65.0)
            + (28.0 if in_reach > 0 else -18.0)
            + 0.35 * focus
            + 0.40 * target_dmg
            + 0.25 * target_legs
            + (28.0 if target_armed > 0 else -35.0)
            + 0.18 * target_hv
            + (18.0 if is_current > 0 else 0.0)
            - (28.0 if target_in_shield > 0 else 0.0)
            + (25.0 if base_urgency > 0 else 0.0)
            - 0.30 * dist_ratio
        )

        # out[1] = kite urgency: high when outranging & close, or wounded while enemy can hit us
        wounded = max(0.0, (110.0 - actor_health) / 85.0)
        too_close = max(0.0, (60.0 - dist_ratio) / 60.0)
        kite_u = (
            -35.0
            + (65.0 * too_close if range_adv > 15.0 else 0.0)
            + (75.0 * wounded if target_can_hit > 0 else 0.0)
            + (25.0 if actor_long_range > 64.0 and dist_ratio < 52.0 else 0.0)
            - (45.0 if actor_in_shield > 0 else 0.0)
        )

        # out[2] = flank urgency: high when direct LOS is blocked near weapon range
        flank_u = (
            (88.0 if (not can_shoot and dist_ratio < 85.0) else -55.0)
            + 0.20 * los_block_h
            - (25.0 if actor_in_shield > 0 else 0.0)
        )

        # out[3] = shield/ally cover urgency: high when wounded or outnumbered & shield is nearby
        outnumbered = max(0.0, -force_ratio / 127.0)
        cover_u = (
            -50.0
            + 120.0 * wounded
            + 110.0 * outnumbered
            + 0.35 * shield_nearby
            + (25.0 if actor_leg_health < 110.0 else 0.0)
            - (95.0 if actor_in_shield > 0 else 0.0)
        )

        ys[i] = np.clip([attack_u, kite_u, flank_u, cover_u], -127.0, 127.0)

    return torch.from_numpy(xs), torch.from_numpy(ys)


def train_qat_warmstart() -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    torch.manual_seed(20261123)
    x, y = build_tactical_oracle_dataset()
    model = QuantSCReLU(TGT_IN, TGT_HID, TGT_OUT)
    opt = torch.optim.AdamW(model.parameters(), lr=0.45, weight_decay=1e-4)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=280)
    loss_fn = nn.SmoothL1Loss(beta=8.0)

    for _ in range(280):
        opt.zero_grad()
        pred = model(x)
        loss = loss_fn(pred, y)
        loss.backward()
        opt.step()
        sched.step()

    with torch.no_grad():
        final_loss = float(loss_fn(model(x), y).item())
    print(f"[QAT warm-start] TargetHead (24->20->4) SmoothL1 loss = {final_loss:.3f}", flush=True)
    w1 = model.w1.detach().clamp(-127, 127).round().numpy().astype(np.int32).reshape(-1)
    b1 = model.b1.detach().clamp(-4096, 4096).round().numpy().astype(np.int32).reshape(-1)
    w2 = model.w2.detach().clamp(-127, 127).round().numpy().astype(np.int32).reshape(-1)
    b2 = model.b2.detach().clamp(-4096, 4096).round().numpy().astype(np.int32).reshape(-1)
    return w1, b1, w2, b2


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--out-ron", type=Path, default=Path("data/battle-ai-ml.ron"))
    parser.add_argument("--gens", type=int, default=16)
    parser.add_argument("--popsize", type=int, default=12)
    args = parser.parse_args()

    repo = Path(__file__).resolve().parent.parent
    worker_exe = repo / "target" / "sim-test" / "train_battle_ai_ml.exe"
    if not worker_exe.exists():
        raise SystemExit(f"Build {worker_exe} first!")

    w1, b1, w2, b2 = train_qat_warmstart()
    # [target_weight_milli, los_block_penalty, focus_bonus, wounded_finish_bonus,
    #  kite_threshold, flank_threshold, cover_threshold, kite_step]
    hp_lo = np.array([150, 380, 550, 350, 36, 56, 22, 120], dtype=np.float64)
    hp_hi = np.array([360, 780, 1150, 900, 84, 92, 42, 220], dtype=np.float64)
    hp0 = np.array([220, 520, 820, 520, 58, 74, 32, 170], dtype=np.int32)
    x0_int = np.concatenate([w1, b1, w2, b2, hp0])
    dim = len(x0_int)

    proc = subprocess.Popen(
        [str(worker_exe), "--serve"],
        cwd=str(repo),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        bufsize=1,
    )
    assert proc.stdin is not None and proc.stdout is not None
    print(f"[worker] {proc.stdout.readline().strip()}", flush=True)

    def eval_batch(vecs: list[np.ndarray]) -> list[tuple[float, float]]:
        payload = ";".join(",".join(str(int(round(v))) for v in vec) for vec in vecs)
        proc.stdin.write(f"EVAL_BATCH {payload}\n")
        proc.stdin.flush()
        resp = proc.stdout.readline().strip()
        assert resp.startswith("SCORES "), f"unexpected reply: {resp[:120]}"
        out = []
        for item in resp[len("SCORES ") :].split(";"):
            s, w = item.split(":")
            out.append((float(s), float(w)))
        return out

    init_sc, init_wr = eval_batch([x0_int.astype(np.float64)])[0]
    print(
        f"[init] QAT warm-start vs Rules: score={init_sc:+.2f} win_rate={init_wr*100:.1f}%",
        flush=True,
    )

    best_vec = x0_int.astype(np.float64).copy()
    best_score = init_sc
    best_wr = init_wr

    idx_hp = len(w1) + len(b1) + len(w2) + len(b2)
    scales = np.ones(dim, dtype=np.float64)
    scales[: len(w1)] = 5.0
    scales[len(w1) : len(w1) + len(b1)] = 10.0
    scales[len(w1) + len(b1) : idx_hp - TGT_OUT] = 5.0
    scales[idx_hp - TGT_OUT : idx_hp] = 10.0
    scales[idx_hp : idx_hp + 8] = [55.0, 100.0, 130.0, 120.0, 10.0, 10.0, 6.0, 25.0]

    es = cma.CMAEvolutionStrategy(
        x0_int.astype(np.float64) / scales,
        1.0,
        {
            "CMA_diagonal": True,
            "popsize": args.popsize,
            "seed": 20261123,
            "verbose": -9,
        },
    )

    out_path = repo / args.out_ron
    backup_path = repo / "out" / "battle-ai-ml" / "battle-ai-ml.ron"
    backup_path.parent.mkdir(parents=True, exist_ok=True)

    def save_checkpoint(vec: np.ndarray) -> None:
        payload = ",".join(str(int(round(v))) for v in vec)
        for target in (out_path, backup_path):
            proc.stdin.write(f"SAVE {target} {payload}\n")
            proc.stdin.flush()
            _ = proc.stdout.readline().strip()

    save_checkpoint(best_vec)

    t0 = time.perf_counter()
    for gen in range(1, args.gens + 1):
        xs_norm = es.ask()
        cands = []
        for x in xs_norm:
            v = x * scales
            v[idx_hp : idx_hp + 8] = np.clip(v[idx_hp : idx_hp + 8], hp_lo, hp_hi)
            cands.append(v)
        res = eval_batch(cands)
        scores = [r[0] for r in res]
        wrs = [r[1] for r in res]
        es.tell(xs_norm, [-s for s in scores])

        bi = int(np.argmax(scores))
        if scores[bi] > best_score:
            best_score = scores[bi]
            best_wr = wrs[bi]
            best_vec = cands[bi].copy()
            save_checkpoint(best_vec)

        # League self-play: after initial Rules mastery, add champion to HOF opponent pool!
        if gen in (6, 12) and gen < args.gens:
            hof_payload = ",".join(str(int(round(v))) for v in best_vec)
            proc.stdin.write(f"ADD_HOF {hof_payload}\n")
            proc.stdin.flush()
            hof_reply = proc.stdout.readline().strip()
            # Re-score best_vec on the updated league pool so global best tracking stays calibrated!
            best_score, best_wr = eval_batch([best_vec])[0]
            print(
                f"  [League HOF] gen {gen:02d}: added champion ({hof_reply}), calibrated score={best_score:+.2f} wr={best_wr*100:.1f}%",
                flush=True,
            )

        elapsed = time.perf_counter() - t0
        hp = [int(round(best_vec[idx_hp + k])) for k in range(8)]
        print(
            f"  gen {gen:02d}/{args.gens} | gen_best={scores[bi]:+.1f} (wr={wrs[bi]*100:.0f}%) | "
            f"overall={best_score:+.1f} (wr={best_wr*100:.0f}%) | "
            f"hp={hp} | {elapsed:.1f}s",
            flush=True,
        )

    payload = ",".join(str(int(round(v))) for v in best_vec)
    for target in (out_path, backup_path):
        proc.stdin.write(f"SAVE {target} {payload}\n")
        proc.stdin.flush()
        print(f"[worker] {proc.stdout.readline().strip()}", flush=True)

    proc.stdin.write("QUIT\n")
    proc.stdin.flush()
    proc.wait()


if __name__ == "__main__":
    main()
