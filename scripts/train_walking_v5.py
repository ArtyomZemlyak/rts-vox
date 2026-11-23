#!/usr/bin/env python3
"""PyTorch QAT warm-start + `pycma` (`sep-CMA-ES`) closed-loop trainer for Locomotion `v5`:
- Level-2 Exteroceptive Terrain (`3x5`) + Multi-Walker Traffic (`3x4`) + Kinematic (`5`) `NavHead (32->20->4)`
- Level-1 Multi-Morphology `MotorHead` (`quad_motor_weight_milli`, `octo_motor_weight_milli`, `motor_l2` refinement)
- Strict zero-regression hinge against proven `v4` (`out/walking-ml-v4-20261121/walking-ml-v4.ron`).
"""

from __future__ import annotations

import argparse
import re
import subprocess
import time
from pathlib import Path

import cma
import numpy as np
import torch
import torch.nn as nn

NAV_IN, NAV_HID, NAV_OUT = 32, 20, 4
MOT_HID, MOT_OUT = 20, 6


class QuantSCReLU(nn.Module):
    """Exact Straight-Through Estimator (STE) matching Rust INT8 SCReLU `(acc >> 6).clamp(0,127)` -> `(z*z)>>7`."""

    def __init__(self, in_dim: int, hid_dim: int, out_dim: int) -> None:
        super().__init__()
        self.w1 = nn.Parameter(torch.randn(hid_dim, in_dim) * 18.0)
        self.b1 = nn.Parameter(torch.zeros(hid_dim))
        self.w2 = nn.Parameter(torch.randn(out_dim, hid_dim) * 18.0)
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


def build_analytic_nav_dataset(n_samples: int = 16000, seed: int = 20261123) -> tuple[torch.Tensor, torch.Tensor]:
    """Synthetic C2-mirrored oracle supervision for L2 exteroceptive + traffic steering warm-start."""
    rng = np.random.default_rng(seed)
    xs = np.zeros((n_samples, NAV_IN), dtype=np.float32)
    ys = np.zeros((n_samples, NAV_OUT), dtype=np.float32)

    for i in range(n_samples):
        # 3x5 terrain height grid (`dh / (2 * step_height) * 127`)
        grid = rng.normal(0.0, 18.0, size=(3, 5))
        # Inject realistic boulders / rock pillars / side walls / craters
        mode = i % 5
        if mode == 1:  # Rock pillar on left or right ahead
            side = 1 if (i // 5) % 2 == 0 else -1
            col = 3 if side > 0 else 1
            grid[0:2, col : col + 1] += rng.uniform(70.0, 120.0)
            grid[0:2, 2] += rng.uniform(40.0, 100.0)
        elif mode == 2:  # Center boulder blocking straight path
            grid[0:2, 2] += rng.uniform(80.0, 125.0)
            if (i // 5) % 2 == 0:
                grid[:, 0:2] -= 10.0  # left open
                grid[:, 3:5] += 55.0  # right cluttered
            else:
                grid[:, 3:5] -= 10.0  # right open
                grid[:, 0:2] += 55.0  # left cluttered
        elif mode == 3:  # Narrow bridge / corridor walls on outer columns
            grid[:, 0] = rng.uniform(95.0, 127.0)
            grid[:, 4] = rng.uniform(95.0, 127.0)
        elif mode == 4:  # Smooth cross-slope / dune / parallel side scarp with clear center
            slope = rng.uniform(-30.0, 30.0)
            for c in range(5):
                grid[:, c] = slope * (c - 2) * 0.5 + rng.normal(0.0, 4.0, size=3)
            if (i // 5) % 2 == 0:
                grid[:, 4] = rng.uniform(80.0, 127.0)  # side scarp outside corridor
            else:
                grid[:, 0] = rng.uniform(80.0, 127.0)
        grid = np.clip(grid, -127.0, 127.0)
        xs[i, 0:15] = grid.reshape(-1)

        # Up to 3 neighbors (`dx, dz, closing_vx, cross_vz`)
        n_nb = int(rng.integers(0, 4))
        steer_nb = 0.0
        slow_nb = 0.0
        for k in range(n_nb):
            dx = float(rng.uniform(5.0, 115.0))
            dz = float(rng.uniform(-90.0, 90.0))
            cvx = float(rng.uniform(-30.0, 120.0))
            cvz = float(rng.uniform(-60.0, 60.0))
            base = 15 + k * 4
            xs[i, base : base + 4] = [dx, dz, cvx, cvz]
            prox = max(0.0, 1.0 - (abs(dx) + abs(dz)) / 140.0)
            if dx > 0.0 and cvx > 10.0 and abs(dz) < 55.0:
                # Steer away from neighbor lateral side (`dz > 0` -> steer negative/left, `dz < 0` -> positive/right)
                # Right-hand passing convention only when dead-center head-on (`|dz| <= 4`): bias right (`+`)
                avoid_dir = -1.0 if dz > 4.0 else (1.0 if dz < -4.0 else 0.7)
                steer_nb += avoid_dir * prox * (cvx / 127.0) * 95.0
                slow_nb = max(slow_nb, prox * (cvx / 127.0))

        vel = float(rng.uniform(0.0, 127.0))
        yaw_diff = float(rng.uniform(-90.0, 90.0))
        yaw_rate = float(rng.uniform(-90.0, 90.0))
        leg_cls = float(rng.choice([-127.0, 0.0, 127.0]))
        blocked = float(rng.uniform(0.0, 127.0) if (i % 4 == 0) else 0.0)
        xs[i, 27:32] = [vel, yaw_diff, yaw_rate, leg_cls, blocked]

        # Expert target: compare left clearance (cols 0,1) vs right clearance (cols 3,4),
        # weighted by actual center obstruction so clear corridors / side scarps don't swerve.
        left_cost = float(np.mean(np.maximum(0.0, grid[0:2, 0:2])) + 0.35 * np.mean(np.abs(grid[0:2, 0:2])))
        right_cost = float(np.mean(np.maximum(0.0, grid[0:2, 3:5])) + 0.35 * np.mean(np.abs(grid[0:2, 3:5])))
        center_cost = float(np.mean(np.maximum(0.0, grid[0:2, 2])))

        steer_terrain = 0.0 if mode == 4 else (left_cost - right_cost) * (0.15 + 0.85 * (center_cost / 127.0))
        steer = np.clip(steer_terrain + steer_nb, -120.0, 120.0)
        # Slow down moderately when center is blocked or oncoming traffic is very close
        hazard = np.clip(center_cost / 127.0 * 0.55 + slow_nb * 0.75 + blocked / 127.0 * 0.4, 0.0, 1.0)
        speed_out = np.clip(35.0 - hazard * 145.0, -110.0, 60.0)
        veer_bias = np.clip(steer * 1.05, -120.0, 120.0)
        caution = np.clip(-40.0 + hazard * 150.0, -90.0, 120.0)
        ys[i] = [speed_out, steer, veer_bias, caution]

    return torch.from_numpy(xs), torch.from_numpy(ys)


def train_qat_nav_warmstart() -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    torch.manual_seed(20261123)
    x, y = build_analytic_nav_dataset()
    model = QuantSCReLU(NAV_IN, NAV_HID, NAV_OUT)
    opt = torch.optim.AdamW(model.parameters(), lr=0.45, weight_decay=1e-4)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=260)
    loss_fn = nn.SmoothL1Loss(beta=8.0)

    for _ in range(260):
        opt.zero_grad()
        pred = model(x)
        loss = loss_fn(pred, y)
        loss.backward()
        opt.step()
        sched.step()

    with torch.no_grad():
        final_loss = float(loss_fn(model(x), y).item())
    print(f"[QAT warm-start] NavHead SmoothL1 loss = {final_loss:.3f}", flush=True)
    w1 = model.w1.detach().clamp(-127, 127).round().numpy().astype(np.int32).reshape(-1)
    b1 = model.b1.detach().clamp(-4096, 4096).round().numpy().astype(np.int32).reshape(-1)
    w2 = model.w2.detach().clamp(-127, 127).round().numpy().astype(np.int32).reshape(-1)
    b2 = model.b2.detach().clamp(-4096, 4096).round().numpy().astype(np.int32).reshape(-1)
    return w1, b1, w2, b2


def parse_v4_motor_l2(ron_path: Path) -> tuple[np.ndarray, np.ndarray]:
    text = ron_path.read_text(encoding="utf-8")
    m = re.search(
        r"motor_l2:\s*\(\s*weights:\s*\[([^\]]+)\]\s*,\s*biases:\s*\[([^\]]+)\]",
        text,
        re.S,
    )
    if not m:
        raise RuntimeError(f"Could not parse motor_l2 from {ron_path}")
    w2 = np.array([int(x.strip()) for x in m.group(1).split(",") if x.strip()], dtype=np.int32)
    b2 = np.array([int(x.strip()) for x in m.group(2).split(",") if x.strip()], dtype=np.int32)
    assert len(w2) == MOT_OUT * MOT_HID and len(b2) == MOT_OUT
    return w2, b2


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--base-v4", type=Path, default=Path("out/walking-ml-v4-20261121/walking-ml-v4.ron"))
    parser.add_argument("--out-ron", type=Path, default=Path("data/walking-ml.ron"))
    parser.add_argument("--gens", type=int, default=20)
    parser.add_argument("--popsize", type=int, default=16)
    parser.add_argument("--freeze-motor", action=argparse.BooleanOptionalAction, default=True)
    args = parser.parse_args()

    repo = Path(__file__).resolve().parent.parent
    worker_exe = repo / "target" / "sim-test" / "train_walking_v5.exe"
    if not worker_exe.exists():
        raise SystemExit(f"Build {worker_exe} first!")

    nav_w1, nav_b1, nav_w2, nav_b2 = train_qat_nav_warmstart()
    mot_w2, mot_b2 = parse_v4_motor_l2(repo / args.base_v4)

    # Initial vector: [nav_w1, nav_b1, nav_w2, nav_b2, nav_w, quad_w, octo_w, mot_w2, mot_b2]
    init_weights = np.array([200, 0, 0] if args.freeze_motor else [200, 100, 60], dtype=np.int32)
    x0_int = np.concatenate(
        [
            nav_w1,
            nav_b1,
            nav_w2,
            nav_b2,
            init_weights,
            mot_w2,
            mot_b2,
        ]
    )
    dim = len(x0_int)
    print(f"[v5 CMA-ES] dim={dim} (NavHead 32->20->4 + weights + multi-leg MotorHead L2)", flush=True)

    # Spawn persistent Rust evaluator
    proc = subprocess.Popen(
        [str(worker_exe), "--serve", str(repo / args.base_v4)],
        cwd=str(repo),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        bufsize=1,
    )
    assert proc.stdin is not None and proc.stdout is not None
    ready = proc.stdout.readline().strip()
    print(f"[worker] {ready}", flush=True)

    def eval_batch(vecs: list[np.ndarray]) -> list[tuple[float, float]]:
        payload = ";".join(",".join(str(int(round(v))) for v in vec) for vec in vecs)
        proc.stdin.write(f"EVAL_BATCH {payload}\n")
        proc.stdin.flush()
        resp = proc.stdout.readline().strip()
        assert resp.startswith("SCORES "), f"unexpected worker reply: {resp[:120]}"
        pairs = []
        for item in resp[len("SCORES ") :].split(";"):
            f_s, m_s = item.split(":")
            pairs.append((float(f_s), float(m_s)))
        return pairs

    # Evaluate zero-nav v4 baseline and warm-start x0 first
    zero_nav = x0_int.copy()
    zero_nav[len(nav_w1) + len(nav_b1) + len(nav_w2) + len(nav_b2) : len(nav_w1) + len(nav_b1) + len(nav_w2) + len(nav_b2) + 3] = [0, 0, 0]
    init_scores = eval_batch([zero_nav.astype(np.float64), x0_int.astype(np.float64)])
    print(
        f"[init] v4_base fitness={init_scores[0][0]:.3f} (mean={init_scores[0][1]:.3f}) | "
        f"v5_QAT_warmstart fitness={init_scores[1][0]:.3f} (mean={init_scores[1][1]:.3f})",
        flush=True,
    )

    # Always center CMA-ES search around active L2 + multi-leg L1 warm-start `x0_int`,
    # while tracking the strict global best across all evaluated candidates.
    best_vec = x0_int.astype(np.float64) if init_scores[1][0] >= init_scores[0][0] else zero_nav.astype(np.float64)
    best_fit, best_mean = init_scores[1] if init_scores[1][0] >= init_scores[0][0] else init_scores[0]

    # Per-coordinate step scales so weights/biases/milli-weights explore cleanly in sep-CMA-ES.
    # When --freeze-motor is set, keep biped-only motor_l2 frozen AND quad/octo arc weights at 0
    # so only NavHead (weights + nav_weight_milli) is optimized without disturbing 4/8-leg L1 gaits.
    idx_w = len(nav_w1) + len(nav_b1) + len(nav_w2) + len(nav_b2)
    opt_dim = (idx_w + 1) if args.freeze_motor else dim
    scales = np.ones(opt_dim, dtype=np.float64)
    scales[: len(nav_w1)] = 14.0
    scales[len(nav_w1) : len(nav_w1) + len(nav_b1)] = 32.0
    scales[len(nav_w1) + len(nav_b1) : idx_w - NAV_OUT] = 14.0
    scales[idx_w - NAV_OUT : idx_w] = 32.0
    if args.freeze_motor:
        scales[idx_w] = 80.0  # nav_weight_milli
    else:
        scales[idx_w : idx_w + 3] = 80.0  # nav_weight, quad_motor_weight, octo_motor_weight
        scales[idx_w + 3 : idx_w + 3 + MOT_OUT * MOT_HID] = 8.0
        scales[idx_w + 3 + MOT_OUT * MOT_HID :] = 20.0

    def expand_vec(v_opt: np.ndarray) -> np.ndarray:
        if args.freeze_motor:
            out = x0_int.astype(np.float64).copy()
            out[:opt_dim] = v_opt
            return out
        return v_opt

    es = cma.CMAEvolutionStrategy(
        x0_int[:opt_dim].astype(np.float64) / scales,
        1.0,
        {
            "CMA_diagonal": True,
            "popsize": args.popsize,
            "seed": 20261123,
            "verbose": -9,
        },
    )

    t0 = time.perf_counter()
    for gen in range(1, args.gens + 1):
        xs_norm = es.ask()
        cands = [expand_vec(x * scales) for x in xs_norm]
        res = eval_batch(cands)
        fits = [r[0] for r in res]
        means = [r[1] for r in res]
        es.tell(xs_norm, [-f for f in fits])

        bi = int(np.argmax(fits))
        if fits[bi] > best_fit:
            best_fit = fits[bi]
            best_mean = means[bi]
            best_vec = cands[bi].copy()
        if gen % 4 == 0 or gen == 1 or gen == args.gens:
            elapsed = time.perf_counter() - t0
            print(
                f"  gen {gen:02d}/{args.gens} | gen_best={fits[bi]:.3f} (mean={means[bi]:.3f}) | "
                f"overall_best={best_fit:.3f} (mean={best_mean:.3f}) | "
                f"nav_w={int(round(best_vec[idx_w]))} quad_w={int(round(best_vec[idx_w+1]))} octo_w={int(round(best_vec[idx_w+2]))} | {elapsed:.1f}s",
                flush=True,
            )

    out_path = repo / args.out_ron
    backup_path = repo / "out" / "walking-ml-v5" / "walking-ml-v5.ron"
    backup_path.parent.mkdir(parents=True, exist_ok=True)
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
