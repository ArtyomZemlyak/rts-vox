#!/usr/bin/env python3
"""PyTorch QAT warm-start + `pycma` (`sep-CMA-ES`) closed-loop trainer for Locomotion `v5`:
- Level-2 Exteroceptive Terrain (`3x5`) + Multi-Walker Traffic (`3x4`) + Kinematic (`5`) `NavHead (32->20->4)`
- Level-1 Multi-Morphology `MotorHead` (`quad_motor_weight_milli`, `octo_motor_weight_milli`, `motor_l2` refinement)
- Strict zero-regression hinge against proven `v4` (`out/walking-ml-v4-20261121/walking-ml-v4.ron`).
"""

from __future__ import annotations

import argparse
import csv
import os
import re
import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ml_lab_events as lab

NAV_IN, NAV_HID, NAV_OUT = 32, 20, 4
MOT_HID, MOT_OUT = 20, 6


@contextmanager
def checkpoint_staging(target: Path):
    """Ask the Rust worker to save here, then publish the acknowledged checkpoint."""
    target.parent.mkdir(parents=True, exist_ok=True)
    partial = target.with_name(f"{target.name}.{os.getpid()}.partial")
    try:
        yield partial
        for retry in range(6):
            try:
                partial.replace(target)
                break
            except PermissionError:
                if retry == 5:
                    raise
                time.sleep(0.04)
    finally:
        partial.unlink(missing_ok=True)


def watch_interval(value: str) -> int:
    every = int(value)
    if every < 0:
        raise argparse.ArgumentTypeError("watch interval must be nonnegative")
    return every


def watch_environment(default_directory: Path, every: int, cwd: Path):
    env = os.environ.copy()
    run_directory = lab.run_directory()
    configured = env.get("RTS_ML_ATTEMPT_DIR")
    directory = (
        cwd / configured if configured else
        run_directory / "attempts" if run_directory is not None else
        default_directory
    ).resolve()
    env["RTS_ML_ATTEMPT_DIR"] = str(directory)
    env["RTS_ML_ATTEMPT_EVERY"] = str(every)
    if run_directory is not None:
        env.setdefault("RTS_ML_RECORD_LEADERS", "1")
    return env, directory


def read_eval_reply(stdout, attempt_directory: Path | None, stage: str, step: int, candidates=(),
                    *, scored=False, split=None, course_scores=None) -> str:
    course_kind = "зачётная попытка" if scored else "контрольная трасса"
    course = None
    for line in stdout:
        line = line.rstrip("\r\n")
        if line.startswith("COURSE_TAPE\t"):
            course = int(line.split("\t")[1])
            continue
        if line.startswith("COURSE\t"):
            _, case_id, holdout, label, *scores = line.split("\t")
            if course_scores is not None:
                for rows, score in zip(course_scores, scores, strict=True):
                    rows.append(dict(id=int(case_id), holdout=holdout == "1", label=label, score=float(score)))
            continue
        if line.startswith("LIVE_WALK\t"):
            _, ordinal, scenario, tick, seal = line.split("\t")
            run_directory = lab.run_directory()
            if attempt_directory is not None and run_directory is not None:
                live_path = (attempt_directory / f"attempt-{int(ordinal):08d}.live.rtsr").resolve()
                if live_path.is_relative_to(run_directory.resolve()):
                    lab.emit("live_attempt", ordinal=int(ordinal), label=f"{scenario} · {course_kind}",
                             tape=live_path.relative_to(run_directory.resolve()).as_posix(), tick=int(tick),
                             stage=stage, step=step, split=split,
                             end_hash=None if seal == "-" else int(seal))
            continue
        if not line.startswith("WATCH_SAMPLE\t"):
            return line
        _, ordinal, candidate, scenario, score, *markers = line.split("\t", 5)
        print(line, flush=True)
        run_directory = lab.run_directory()
        if attempt_directory is None or run_directory is None:
            continue
        path = (attempt_directory / f"attempt-{int(ordinal):08d}.rtsr").resolve()
        if path.is_relative_to(run_directory.resolve()):
            index = int(candidate)
            leader = markers == ["leader"]
            prefix = "Лидер · " if leader else ""
            lab.attempt(
                path, f"{prefix}{scenario} · {course_kind} · #{ordinal} · {score}",
                stage, step, "walking-attempt",
                ordinal=int(ordinal), candidate=f"g{step:04d}-{index + 1:04d}", score=float(score),
                leader=leader, split=split, course=course,
                weights=candidates[index] if 0 <= index < len(candidates) else None,
            )
            try:
                path.with_suffix(".live.rtsr").unlink(missing_ok=True)
            except OSError:
                pass
    raise RuntimeError("Walking evaluator closed stdout before returning scores")


def build_analytic_nav_dataset(n_samples: int = 16000, seed: int = 20261123):
    """Synthetic C2-mirrored oracle supervision for L2 exteroceptive + traffic steering warm-start."""
    import numpy as np
    import torch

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

    xs = np.round(np.clip(xs, -127.0, 127.0)).astype(np.float32)
    return torch.from_numpy(xs), torch.from_numpy(ys)


def train_qat_nav_warmstart(
    epochs: int = 260,
    n_samples: int = 16000,
    seed: int = 20261123,
    learning_rate: float = 0.45,
    weight_decay: float = 1e-4,
):
    import numpy as np
    import torch
    import torch.nn as nn
    from quant_screlu import QuantSCReLU

    torch.manual_seed(seed)
    if lab.run_directory() is not None:
        torch.set_num_threads(int(os.environ.get("RTS_ML_THREADS", "2")))
    lab.stage("oracle", "Генерация примеров рельефа и встречного движения")
    x, y = build_analytic_nav_dataset(n_samples=n_samples, seed=seed)
    lab.stage("qat", "NavHead учится выбирать курс и скорость", epochs)
    model = QuantSCReLU(NAV_IN, NAV_HID, NAV_OUT, init_scale=18.0)
    opt = torch.optim.AdamW(model.parameters(), lr=learning_rate, weight_decay=weight_decay)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=max(1, epochs))
    loss_fn = nn.SmoothL1Loss(beta=8.0)

    for epoch in range(1, epochs + 1):
        opt.zero_grad()
        pred = model(x)
        loss = loss_fn(pred, y)
        loss.backward()
        opt.step()
        sched.step()
        if lab.run_directory() is not None:
            lab.metrics("qat", epoch, loss=loss.item())

    with torch.no_grad():
        final_loss = float(loss_fn(model(x), y).item())
    print(f"[QAT warm-start] NavHead SmoothL1 loss = {final_loss:.3f}", flush=True)
    w1 = model.w1.detach().clamp(-127, 127).round().numpy().astype(np.int32).reshape(-1)
    b1 = model.b1.detach().clamp(-4096, 4096).round().numpy().astype(np.int32).reshape(-1)
    w2 = model.w2.detach().clamp(-127, 127).round().numpy().astype(np.int32).reshape(-1)
    b2 = model.b2.detach().clamp(-4096, 4096).round().numpy().astype(np.int32).reshape(-1)
    return w1, b1, w2, b2


def parse_v4_motor_l2(ron_path: Path) -> tuple[list[int], list[int]]:
    if not ron_path.is_file():
        raise FileNotFoundError(f"Base walking-ml RON pack not found: {ron_path}")
    text = ron_path.read_text(encoding="utf-8")
    m = re.search(
        r"motor_l2:\s*\(\s*weights:\s*\[([^\]]+)\]\s*,\s*biases:\s*\[([^\]]+)\]",
        text,
        re.S,
    )
    if not m:
        raise ValueError(f"Could not parse motor_l2 from {ron_path}")
    w2 = [int(x.strip()) for x in m.group(1).split(",") if x.strip()]
    b2 = [int(x.strip()) for x in m.group(2).split(",") if x.strip()]
    if len(w2) != MOT_OUT * MOT_HID or len(b2) != MOT_OUT:
        raise ValueError(
            f"Invalid motor_l2 dimensions in {ron_path}: got ({len(w2)}, {len(b2)}), expected ({MOT_OUT * MOT_HID}, {MOT_OUT})"
        )
    return w2, b2


def validate_inputs_before_training(repo: Path, base_ron: Path, require_worker: bool = True, worker=None) -> tuple[Path, list[int], list[int], Path]:
    """Validate tracked/explicit base RON pack and worker binary BEFORE launching PyTorch warm-start."""
    base_path = base_ron if base_ron.is_absolute() else (repo / base_ron)
    mot_w2, mot_b2 = parse_v4_motor_l2(base_path)
    exe_name = "train_walking_v5.exe" if sys.platform == "win32" else "train_walking_v5"
    worker_exe = worker or repo / "target" / "sim-test" / exe_name
    if require_worker and not worker_exe.is_file():
        raise FileNotFoundError(f"Build {worker_exe} first!")
    return base_path, mot_w2, mot_b2, worker_exe


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--base-v4",
        "--base-ron",
        dest="base_v4",
        type=Path,
        default=Path("data/walking-ml.ron"),
        help="Reproducible base walking-ml RON pack (defaults to tracked data/walking-ml.ron)",
    )
    parser.add_argument(
        "--out-ron",
        type=Path,
        default=Path("out/walking-ml-v5/walking-ml-v5.ron"),
        help="Candidate output RON path (defaults to run directory; never overwrites data/walking-ml.ron unless --promote-to-stock passes gate)",
    )
    parser.add_argument(
        "--promote-to-stock",
        action="store_true",
        help="Copy verified candidate to data/walking-ml.ron ONLY if train + holdout arrival gates pass with zero lost participants",
    )
    parser.add_argument("--gens", type=int, default=20)
    parser.add_argument("--popsize", type=int, default=16)
    parser.add_argument("--warmstart-epochs", type=int, default=260)
    parser.add_argument("--seed", type=int, default=20261123)
    parser.add_argument("--learning-rate", type=float, default=0.45)
    parser.add_argument("--weight-decay", type=float, default=1e-4)
    parser.add_argument("--dataset-samples", type=int, default=16000)
    parser.add_argument("--cma-sigma", type=float, default=1.0)
    parser.add_argument("--freeze-motor", action=argparse.BooleanOptionalAction, default=True)
    parser.add_argument("--rust-bin", type=Path)
    parser.add_argument("--watch-every", type=watch_interval, default=os.environ.get("RTS_ML_ATTEMPT_EVERY", "10"),
                        help="Record the first candidate and every Nth candidate after that (0 disables)")
    args = parser.parse_args(argv)

    repo = Path(__file__).resolve().parent.parent
    try:
        base_path, mot_w2_list, mot_b2_list, worker_exe = validate_inputs_before_training(repo, args.base_v4, worker=args.rust_bin)
    except (FileNotFoundError, ValueError) as exc:
        raise SystemExit(str(exc)) from exc

    import cma
    import numpy as np

    mot_w2 = np.array(mot_w2_list, dtype=np.int32)
    mot_b2 = np.array(mot_b2_list, dtype=np.int32)
    nav_w1, nav_b1, nav_w2, nav_b2 = train_qat_nav_warmstart(
        epochs=args.warmstart_epochs,
        n_samples=args.dataset_samples,
        seed=args.seed,
        learning_rate=args.learning_rate,
        weight_decay=args.weight_decay,
    )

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
    out_path = repo / args.out_ron
    env, attempt_directory = watch_environment(out_path.parent / "attempts", args.watch_every, repo)
    preview = "recordings" if args.watch_every else (
        "leaders" if env.get("RTS_ML_RECORD_LEADERS") == "1" else "disabled"
    )
    lab.stage("arena", "Rust проверяет базовый контроллер и NavHead после обучения", 2, preview=preview)
    proc = subprocess.Popen(
        [str(worker_exe), "--serve", str(base_path)],
        cwd=str(repo),
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        bufsize=1,
    )
    assert proc.stdin is not None and proc.stdout is not None
    ready = proc.stdout.readline().strip()
    print(f"[worker] {ready}", flush=True)

    def eval_batch(vecs: list[np.ndarray], stage: str = "arena", step: int = 1) -> list[tuple[float, float]]:
        candidates = [",".join(str(int(round(v))) for v in vec) for vec in vecs]
        payload = ";".join(candidates)
        proc.stdin.write(f"EVAL_BATCH {payload}\n")
        proc.stdin.flush()
        resp = read_eval_reply(proc.stdout, attempt_directory, stage, step, candidates)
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
    lab.metrics("arena", 1, baseline=init_scores[0][0])
    lab.metrics("arena", 2, warmstart=init_scores[1][0])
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
        args.cma_sigma,
        {
            "CMA_diagonal": True,
            "popsize": args.popsize,
            "seed": args.seed,
            "verbose": -9,
        },
    )

    def save(path, vector):
        payload = ",".join(str(int(round(v))) for v in vector)
        with checkpoint_staging(path) as partial:
            proc.stdin.write(f"SAVE {partial} {payload}\n")
            proc.stdin.flush()
            reply = proc.stdout.readline().strip()
            if not reply.startswith("SAVED "):
                raise RuntimeError(f"Navigation checkpoint failed: {reply}")
        print(f"[worker] SAVED {path}", flush=True)

    if lab.run_directory() is not None:
        warmstart = out_path.with_name("checkpoint-warmstart.ron")
        save(warmstart, best_vec)
        lab.artifact(warmstart, "Лучший контроллер после QAT", "arena", 2, "checkpoint")

    lab.stage("nav_cma", "CMA-ES: варианты маршрутов проходят симуляцию", args.gens, preview=preview)
    t0 = time.perf_counter()
    for gen in range(1, args.gens + 1):
        xs_norm = es.ask()
        cands = [expand_vec(x * scales) for x in xs_norm]
        lab.begin_generation("nav_cma", gen, len(cands))
        res = eval_batch(cands, "nav_cma", gen)
        fits = [r[0] for r in res]
        means = [r[1] for r in res]
        es.tell(xs_norm, [-f for f in fits])
        lab.population("nav_cma", gen, fits, mean_score=means)

        bi = int(np.argmax(fits))
        if fits[bi] > best_fit:
            best_fit = fits[bi]
            best_mean = means[bi]
            best_vec = cands[bi].copy()
            if lab.run_directory() is not None:
                checkpoint = out_path.with_name(f"checkpoint-{gen:04d}.ron")
                save(checkpoint, best_vec)
                lab.artifact(checkpoint, "Веса лидера", "nav_cma", gen, "checkpoint")
        lab.metrics("nav_cma", gen, champion=best_fit, mean_score=best_mean)
        if gen % 4 == 0 or gen == 1 or gen == args.gens:
            elapsed = time.perf_counter() - t0
            print(
                f"  gen {gen:02d}/{args.gens} | gen_best={fits[bi]:.3f} (mean={means[bi]:.3f}) | "
                f"overall_best={best_fit:.3f} (mean={best_mean:.3f}) | "
                f"nav_w={int(round(best_vec[idx_w]))} quad_w={int(round(best_vec[idx_w+1]))} octo_w={int(round(best_vec[idx_w+2]))} | {elapsed:.1f}s",
                flush=True,
            )

    payload = ",".join(str(int(round(v))) for v in best_vec)
    save(out_path, best_vec)
    lab.artifact(out_path, "Итоговые веса", "nav_cma", args.gens, "checkpoint")

    lab.stage("verify", "Проверка прибытия на знакомых и незнакомых картах", preview="reports")
    proc.stdin.write(f"GATE {payload}\n")
    proc.stdin.flush()
    gate_reply = proc.stdout.readline().strip()
    print(f"[gate] {gate_reply}", flush=True)
    if not gate_reply.startswith(("GATE_PASS", "GATE_FAIL")):
        raise RuntimeError(f"Navigation gate did not return a result: {gate_reply}")
    gate_ok = gate_reply.startswith("GATE_PASS")
    lab.emit("gate", stage="verify", passed=gate_ok, message=gate_reply)

    if args.promote_to_stock:
        if not gate_ok:
            proc.stdin.write("QUIT\n")
            proc.stdin.flush()
            proc.wait()
            raise SystemExit(f"Refusing to overwrite data/walking-ml.ron: {gate_reply}")
        stock_path = repo / "data" / "walking-ml.ron"
        save(stock_path, best_vec)

    proc.stdin.write("QUIT\n")
    proc.stdin.flush()
    if proc.wait() != 0:
        raise RuntimeError("Navigation evaluator failed")
    if lab.run_directory() is not None:
        report = out_path.with_name("benchmark-v5.csv")
        subprocess.run([str(worker_exe), "--benchmark", str(base_path), str(out_path), str(report)], cwd=repo, check=True)
        lab.artifact(report, "По картам: прибытие, застревания, контакты и наклон", "verify")
        with report.open(encoding="utf-8", newline="") as stream:
            rows = list(csv.DictReader(stream))
        for step, row in enumerate(rows, 1):
            lab.emit("evaluation", stage="verify", step=step, id=row["arena"], split=row["split"],
                     values={key: float(row[key]) for key in ("v4_score", "v5_score", "v4_reach", "v5_reach")})
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
