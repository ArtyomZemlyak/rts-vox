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
import csv
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ml_lab_events as lab
from score_battle_ai_ml import PROCEDURAL_FAMILIES, SELECTABLE_FAMILIES, paired_results, summarize

TGT_IN, TGT_HID, TGT_OUT = 24, 20, 4
LAYER_SIZES = (TGT_HID * TGT_IN, TGT_HID, TGT_OUT * TGT_HID, TGT_OUT)
PARAMETER_COUNT = sum(LAYER_SIZES) + 8
STOCK_MODEL = Path("data/battle-ai-ml.ron")
DEFAULT_CANDIDATE = Path("out/battle-ai-ml/battle-ai-ml.ron")


def watch_sample_label(response, generation, opponents):
    _, ordinal, index, opponent, arena, side, outcome, *rest = response.split("\t")
    number = int(ordinal)
    result = {"1": "победа", "0": "ничья", "-1": "поражение"}[outcome]
    team = "синие" if side == "Allied" else "красные"
    rival = opponents[int(opponent)]
    rival = "правила" if rival == "Rules" else rival
    candidate = f"g{generation:04d}-{int(index) + 1:04d}"
    score = f" · очки {float(rest[0]):+.1f}" if rest else ""
    return number, f"Попытка {number} · {candidate} · {team} против «{rival}» · {result}{score} · {arena}"


def evolution_positions(head):
    if head == "all":
        return list(range(PARAMETER_COUNT))
    if head == "tactics":
        return list(range(sum(LAYER_SIZES), PARAMETER_COUNT))
    first_output_weight = sum(LAYER_SIZES[:2])
    first_output_bias = sum(LAYER_SIZES[:3])
    first_threshold = sum(LAYER_SIZES) + 4
    if head == "target":
        return [*range(first_output_weight, first_output_weight + TGT_HID),
                first_output_bias, *range(first_threshold - 4, first_threshold)]
    return [*range(first_output_weight + TGT_HID, first_output_bias),
            *range(first_output_bias + 1, first_threshold - 4),
            *range(first_threshold, PARAMETER_COUNT)]


def build_tactical_oracle_dataset(n_samples: int = 20000, seed: int = 20261123):
    """Synthetic tactical oracle dataset spanning focus-fire, terrain LOS/flank, kiting, and shield cover."""
    import numpy as np
    import torch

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

    xs = np.round(np.clip(xs, -127.0, 127.0)).astype(np.float32)
    return torch.from_numpy(xs), torch.from_numpy(ys)


def train_qat_warmstart(
    epochs=280,
    device="cpu",
    n_samples=20000,
    seed=20261123,
    learning_rate=0.45,
    weight_decay=1e-4,
    on_initial=None,
):
    import numpy as np
    import torch
    import torch.nn as nn
    from quant_screlu import QuantSCReLU

    if device == "cuda" and not torch.cuda.is_available():
        raise RuntimeError("CUDA QAT was requested, but PyTorch cannot use CUDA")
    torch.manual_seed(seed)
    torch.set_num_threads(max(1, min(64, int(os.environ.get("RTS_ML_THREADS", "2")))))
    # QAT uses integer-valued float32 accumulators. Reduced-precision matmul can
    # change the bits selected by the subsequent arithmetic shift.
    torch.set_float32_matmul_precision("highest")
    lab.stage("oracle", "Генерация примеров выбора цели и тактики")
    x, y = build_tactical_oracle_dataset(n_samples=n_samples, seed=seed)
    lab.stage("qat", "TargetHead учится на примерах правил", epochs)
    x, y = x.to(device), y.to(device)
    model = QuantSCReLU(TGT_IN, TGT_HID, TGT_OUT, init_scale=16.0).to(device)

    def quantized_layers():
        return tuple(
            layer.detach().clamp(-limit, limit).round().cpu().numpy().astype(np.int32).reshape(-1)
            for layer, limit in ((model.w1, 127), (model.b1, 4096), (model.w2, 127), (model.b2, 4096))
        )

    if on_initial is not None:
        on_initial(quantized_layers())
    opt = torch.optim.AdamW(model.parameters(), lr=learning_rate, weight_decay=weight_decay)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=max(1, epochs))
    loss_fn = nn.SmoothL1Loss(beta=8.0)

    metrics_enabled = lab.run_directory() is not None
    losses = []
    started = time.perf_counter()
    for epoch in range(1, epochs + 1):
        opt.zero_grad()
        pred = model(x)
        loss = loss_fn(pred, y)
        loss.backward()
        opt.step()
        sched.step()
        if metrics_enabled:
            losses.append(loss.detach())
            if len(losses) == 16 or epoch == epochs:
                first_epoch = epoch - len(losses) + 1
                for step, value in enumerate(torch.stack(losses).tolist(), first_epoch):
                    lab.metrics("qat", step, loss=value)
                losses.clear()

    with torch.no_grad():
        final_loss = float(loss_fn(model(x), y).item())
    print(f"[QAT warm-start] {device} | {time.perf_counter() - started:.3f}s | "
          f"TargetHead SmoothL1 loss = {final_loss:.3f}", flush=True)
    return quantized_layers()


def fine_tune_target_pairs(
    parameters, paths, epochs, device, distill_maneuvers=False, runtime_costs=False,
):
    """Learn target preferences from trials with comparable firing opportunities."""
    import numpy as np
    import torch
    from torch import nn
    from torch.nn import functional
    from quant_screlu import QuantSCReLU, ste_clamp_leaky, ste_round_clamp, ste_rshift

    groups = {}
    cost_columns = ("chosen_base_cost", "alternative_base_cost")
    for path in paths:
        with path.open(encoding="utf-8", newline="") as stream:
            reader = csv.DictReader(stream, delimiter="\t")
            if runtime_costs and not set(cost_columns).issubset(reader.fieldnames or ()):
                raise ValueError(f"{path} requires --replay-opening-ranks before cost-aware training")
            for row in reader:
                features = tuple(tuple(json.loads(row[f"{kind}_features"])) for kind in ("chosen", "alternative"))
                for values in features:
                    if len(values) != TGT_IN or any(type(value) is not int or abs(value) > 127 for value in values):
                        raise ValueError(f"Invalid TargetHead features in {path}")
                if features[0] != features[1]:
                    group = groups.setdefault((row["arena"], row["side"]), {})
                    costs = tuple(int(row[column]) for column in cost_columns) if runtime_costs else (0, 0)
                    group[features, costs] = None
    if not groups:
        raise ValueError("Training traces contain no distinct target alternatives")

    preferred, alternatives, weights = [], [], []
    preferred_costs, alternative_costs = [], []
    for group in groups.values():
        for (choice, alternative), (chosen_cost, alternative_cost) in group:
            preferred.append(choice)
            alternatives.append(alternative)
            preferred_costs.append(chosen_cost)
            alternative_costs.append(alternative_cost)
            weights.append(1 / (len(groups) * len(group)))
    count = len(preferred)
    set_threads = max(1, min(64, int(os.environ.get("RTS_ML_THREADS", "2"))))
    torch.set_num_threads(set_threads)
    torch.set_float32_matmul_precision("highest")
    pairs = torch.tensor(preferred + alternatives, dtype=torch.float32, device=device)
    weights = torch.tensor(weights, dtype=torch.float32, device=device)
    if runtime_costs:
        target_weight_milli = int(parameters[-8])
        if target_weight_milli <= 0:
            raise ValueError("Cost-aware training requires a nonzero model target weight")
        base_costs = torch.tensor(preferred_costs + alternative_costs, dtype=torch.float32, device=device)
        temperature = 16.0 * target_weight_milli * 16.0 / 1270.0
    else:
        temperature = 16.0
    output_offset = sum(LAYER_SIZES[:2])
    bias_offset = sum(LAYER_SIZES[:3])
    start = torch.as_tensor(parameters, dtype=torch.float32, device=device)
    network = QuantSCReLU(TGT_IN, TGT_HID, TGT_OUT).to(device)
    network.requires_grad_(False)
    hidden_anchor = start[:LAYER_SIZES[0]].reshape(TGT_HID, TGT_IN)
    hidden_bias_anchor = start[LAYER_SIZES[0]:output_offset]
    with torch.no_grad():
        network.w1.copy_(hidden_anchor)
        network.b1.copy_(hidden_bias_anchor)
        embedding, _ = network.forward_with_hidden(pairs)
    weight_anchor = start[output_offset:output_offset + TGT_HID]
    bias_anchor = start[bias_offset:bias_offset + 1]
    target_weight = nn.Parameter(weight_anchor.clone())
    target_bias = nn.Parameter(bias_anchor.clone())
    trainable = [target_weight, target_bias]
    if distill_maneuvers:
        with torch.no_grad():
            network.w2.copy_(start[output_offset:bias_offset].reshape(TGT_OUT, TGT_HID))
            network.b2.copy_(start[bias_offset:bias_offset + TGT_OUT])
            oracle, _ = build_tactical_oracle_dataset(1024)
            calibration = torch.cat((oracle.to(device), pairs))
            motion_anchor = network(calibration)[:, 1:]
        trainable.extend((network.w1.requires_grad_(), network.b1.requires_grad_()))

    def ranking_loss():
        hidden = network.forward_with_hidden(pairs)[0] if distill_maneuvers else embedding
        w = ste_round_clamp(target_weight, -127.0, 127.0)
        b = ste_round_clamp(target_bias, -4096.0, 4096.0)
        pred = ste_clamp_leaky(ste_rshift(hidden @ w + b * 64.0, 6), -127.0, 127.0)
        if runtime_costs:
            bonus = pred * target_weight_milli * 16.0 / 1270.0
            pred = bonus + (bonus.trunc() - bonus).detach() - base_costs
        return (functional.softplus((pred[count:] - pred[:count]) / temperature) * weights).sum()

    optimizer = torch.optim.AdamW(trainable, lr=0.16, weight_decay=0)
    lab.stage("target_pairs", "Обучение выбора цели по парным решениям из симуляции", epochs)
    started = time.perf_counter()
    with torch.no_grad():
        initial_loss = ranking_loss().item()
    for epoch in range(1, epochs + 1):
        optimizer.zero_grad()
        loss = ranking_loss()
        drift = (target_weight - weight_anchor).square().mean() + (target_bias - bias_anchor).square().mean()
        objective = loss + 0.002 * drift
        if distill_maneuvers:
            motion_error = ((network(calibration)[:, 1:] - motion_anchor) / 16).square().mean()
            hidden_drift = (network.w1 - hidden_anchor).square().mean()
            hidden_drift += (network.b1 - hidden_bias_anchor).square().mean()
            objective = objective + 0.25 * motion_error + 0.002 * hidden_drift
        objective.backward()
        optimizer.step()
        if lab.run_directory() is not None and (epoch == 1 or epoch % 16 == 0 or epoch == epochs):
            lab.metrics("target_pairs", epoch, loss=loss.item())

    result = parameters.copy()
    if distill_maneuvers:
        result[:LAYER_SIZES[0]] = network.w1.detach().clamp(-127, 127).round().cpu().numpy().reshape(-1).astype(np.int32)
        result[LAYER_SIZES[0]:output_offset] = network.b1.detach().clamp(-4096, 4096).round().cpu().numpy().astype(np.int32)
    result[output_offset:output_offset + TGT_HID] = target_weight.detach().clamp(-127, 127).round().cpu().numpy().astype(np.int32)
    result[bias_offset] = int(target_bias.detach().clamp(-4096, 4096).round().item())
    with torch.no_grad():
        final_loss = ranking_loss().item()
    print(f"[target pairs] {device} | {time.perf_counter() - started:.3f}s | "
          f"{count} choices in {len(groups)} arena/side groups | "
          f"ranking loss {initial_loss:.4f} -> {final_loss:.4f}", flush=True)
    return result


def fine_tune_maneuver_trials(parameters, paths, epochs, device, policy_version):
    """Train the movement gates on accepted move/attack comparisons."""
    import numpy as np
    import torch
    from torch import nn
    from torch.nn import functional
    from quant_screlu import QuantSCReLU, ste_clamp_leaky, ste_round_clamp, ste_rshift

    groups = {}
    for path in paths:
        with path.open(encoding="utf-8", newline="") as stream:
            for row in csv.DictReader(stream):
                if row.get("shield_exit") == "1":
                    continue
                channel = int(row["channel"])
                features = tuple(json.loads(row["features"]))
                if channel not in (1, 2, 3) or len(features) != TGT_IN or any(
                    type(value) is not int or abs(value) > 127 for value in features
                ):
                    raise ValueError(f"Invalid maneuver input in {path}")
                # The open-lane spread can move regardless of the terrain flank output.
                if channel == 2 and features[3] > 0:
                    continue
                early_flank = channel == 2 and features[1] < 0
                if early_flank and policy_version == 5:
                    continue
                move_win, attack_win = int(row["move_win"]), int(row["attack_win"])
                score_delta = float(row["move_score"]) - float(row["attack_score"])
                if (
                    move_win not in (-1, 0, 1)
                    or attack_win not in (-1, 0, 1)
                    or not math.isfinite(score_delta)
                ):
                    raise ValueError(f"Invalid maneuver outcome in {path}")
                if move_win != attack_win:
                    label, weight = float(move_win > attack_win), 1.0
                elif abs(score_delta) >= 25:
                    label, weight = float(score_delta > 0), 0.35
                else:
                    continue
                threshold = 1 if early_flank else int(parameters[channel - 5])
                groups.setdefault((row["arena"], channel), []).append(
                    (features, channel - 1, threshold, label, weight)
                )
    if not groups:
        raise ValueError("No informative maneuver trials")

    trials = [
        (features, channel, threshold, label, weight / len(group))
        for group in groups.values()
        for features, channel, threshold, label, weight in group
    ]
    features, channels, thresholds, labels, weights = zip(*trials, strict=True)
    torch.set_num_threads(max(1, min(64, int(os.environ.get("RTS_ML_THREADS", "2")))))
    torch.set_float32_matmul_precision("highest")
    x = torch.tensor(features, dtype=torch.float32, device=device)
    indices = torch.tensor(channels, dtype=torch.long, device=device)
    thresholds = torch.tensor(thresholds, dtype=torch.float32, device=device)
    labels = torch.tensor(labels, dtype=torch.float32, device=device)
    weights = torch.tensor(weights, dtype=torch.float32, device=device)
    weights /= weights.sum()
    start = torch.as_tensor(parameters, dtype=torch.float32, device=device)
    output_offset = sum(LAYER_SIZES[:2])
    bias_offset = sum(LAYER_SIZES[:3])
    network = QuantSCReLU(TGT_IN, TGT_HID, TGT_OUT).to(device)
    with torch.no_grad():
        network.w1.copy_(start[:LAYER_SIZES[0]].reshape(TGT_HID, TGT_IN))
        network.b1.copy_(start[LAYER_SIZES[0]:output_offset])
        hidden = network.forward_with_hidden(x)[0]
    move_weights_start = start[output_offset + TGT_HID:bias_offset].reshape(3, TGT_HID)
    move_bias_start = start[bias_offset + 1:bias_offset + TGT_OUT]
    move_weights = nn.Parameter(move_weights_start.clone())
    move_bias = nn.Parameter(move_bias_start.clone())
    optimizer = torch.optim.AdamW((move_weights, move_bias), lr=0.16, weight_decay=0)

    def movement_loss():
        w = ste_round_clamp(move_weights, -127.0, 127.0)
        b = ste_round_clamp(move_bias, -4096.0, 4096.0)
        raw = ste_clamp_leaky(ste_rshift(hidden @ w.T + b * 64.0, 6), -127.0, 127.0)
        logits = (raw.gather(1, indices[:, None]).squeeze(1) - thresholds) / 16.0
        return functional.binary_cross_entropy_with_logits(logits, labels, weight=weights, reduction="sum")

    lab.stage("maneuver_trials", "Обучение манёвров по парным исходам", epochs)
    started = time.perf_counter()
    with torch.no_grad():
        initial_loss = movement_loss().item()
    for epoch in range(1, epochs + 1):
        optimizer.zero_grad()
        loss = movement_loss()
        drift = (move_weights - move_weights_start).square().mean()
        drift += (move_bias - move_bias_start).square().mean()
        (loss + 0.002 * drift).backward()
        optimizer.step()
        if lab.run_directory() is not None and (epoch == 1 or epoch % 16 == 0 or epoch == epochs):
            lab.metrics("maneuver_trials", epoch, loss=loss.item())

    result = parameters.copy()
    result[output_offset + TGT_HID:bias_offset] = move_weights.detach().clamp(-127, 127).round().cpu().numpy().reshape(-1).astype(np.int32)
    result[bias_offset + 1:bias_offset + TGT_OUT] = move_bias.detach().clamp(-4096, 4096).round().cpu().numpy().astype(np.int32)
    with torch.no_grad():
        final_loss = movement_loss().item()
    print(f"[maneuver trials] {device} | {time.perf_counter() - started:.3f}s | "
          f"{len(trials)} actions | movement loss {initial_loss:.4f} -> {final_loss:.4f}", flush=True)
    return result


def candidate_output(repo: Path, requested: Path, promote: bool) -> Path:
    stock = repo / STOCK_MODEL

    def is_stock(path: Path) -> bool:
        return path.resolve() == stock.resolve() or (
            path.exists() and stock.exists() and path.samefile(stock)
        )

    candidate = repo / requested
    if is_stock(candidate) and promote:
        candidate = repo / DEFAULT_CANDIDATE
    if is_stock(candidate):
        raise ValueError("Stock is reserved for --promote-to-stock after holdout verification")
    return candidate


def benchmark_rows(worker: Path, repo: Path, model: Path, report: Path) -> list[dict]:
    subprocess.run([str(worker), "--benchmark", str(model), str(report)], cwd=repo, check=True)
    with report.open(encoding="utf-8", newline="") as stream:
        return list(csv.DictReader(stream))


def benchmark_details(row):
    details = {"alive": [int(row["ml_alive"]), int(row["rules_alive"])],
               "damage": [float(row["ml_dmg_pct"]), float(row["rules_dmg_pct"])]}
    if "score_alive" in row:
        details["armed"] = [int(row["ml_armed"]), int(row["rules_armed"])]
        details["score_parts"] = [float(row[f"score_{name}"]) for name in ("alive", "armed", "damage", "outcome")]
    return details


def verify_seeded_battles(worker, repo, model, arena_seed, family):
    """Compare the saved model and a fixed stock snapshot on separately seeded arenas."""
    stage = "seeded_verify"
    split = "HOLDOUT_UNSEEN"
    seed = arena_seed ^ 0x9E3779B97F4A7C15
    families = (family,) if family else PROCEDURAL_FAMILIES
    output = model.parent / "unseen-arenas"
    lab.stage(stage, "Текущая и обученная модели против одних правил на новых аренах", 4,
              preview="arena_checks")
    lab.begin_generation(stage, 0, len(families) * 4, "score")
    lab.emit("match_plan", stage=stage, step=0, count=len(families) * 8)
    with tempfile.TemporaryDirectory(prefix=".battle-unseen-", dir=model.parent) as temporary:
        stock = Path(temporary) / "stock.ron"
        candidate = Path(temporary) / "candidate.ron"
        shutil.copyfile(repo / STOCK_MODEL, stock)
        shutil.copyfile(model, candidate)
        step = 0
        for deployment, prefix in (("close", "generated"), ("approach", "approach")):
            expected = {("HOLDOUT", f"{prefix}_{name}_{seed}_00") for name in families}
            for role, weights, title in (("stock", stock, "Текущая модель"), ("candidate", candidate, "Обученная модель")):
                directory = output / deployment / role
                directory.mkdir(parents=True, exist_ok=True)
                report = directory / "matches.csv"
                command = [str(worker), "--benchmark-extra" if deployment == "close" else "--benchmark-approach",
                           str(weights), str(report), str(seed), "1"]
                if family:
                    command[1] = "--benchmark-family"
                    command.extend((family, deployment))
                subprocess.run(command, cwd=repo, check=True,
                               env={**os.environ, "RTS_ML_REPLAY_DIR": str(directory),
                                    "RTS_ML_REPLAY_ALL_DIR": str(directory)})
                with report.open(encoding="utf-8", newline="") as stream:
                    rows = list(csv.DictReader(stream))
                if paired_results(rows).keys() != expected:
                    raise ValueError(f"Unexpected held-out arenas for {deployment}/{role}")
                tapes = {(row["arena"], row["side"]): directory / f"{row['arena']}-{row['side']}.rtsr" for row in rows}
                if not any(path.is_file() for path in tapes.values()):
                    # Older workers only save both sides of the first arena.
                    tapes = {(rows[0]["arena"], side): directory / f"{side}.rtsr" for side in ("Allied", "Enemy")}
                if not all(path.is_file() for path in tapes.values()):
                    raise RuntimeError(f"Incomplete held-out recordings for {deployment}/{role}")
                for row in rows:
                    arena, side = row["arena"], row["side"]
                    outcome, score = int(row["win"]), float(row["score"])
                    lab.emit("match", stage=stage, step=0, id=role, opponent="Rules",
                             arena=arena, side=side, outcome=outcome, score=score,
                             split=split, details=benchmark_details(row))
                    if tape := tapes.get((arena, side)):
                        lab.attempt(tape, f"{title} · {side} · {arena}",
                                    stage, 0, "battle-attempt", candidate=role, score=score,
                                    outcome=outcome, side=side, arena=arena, split=split)
                step += 1
                lab.metrics(stage, step)
                lab.artifact(report, f"{title} · {'близкий бой' if deployment == 'close' else 'бой с подходом'}", stage, step)


def promote_to_stock(worker: Path, repo: Path, candidate: Path, allow_regression: bool) -> None:
    stock = repo / STOCK_MODEL
    candidate_bytes = candidate.read_bytes()
    stock_bytes = stock.read_bytes()
    with tempfile.TemporaryDirectory(prefix=".battle-promotion-", dir=stock.parent) as temporary:
        folder = Path(temporary)
        # Evaluate the exact bytes that may be installed and the current stock snapshot.
        staged = folder / "candidate.ron"
        baseline = folder / "stock.ron"
        staged.write_bytes(candidate_bytes)
        baseline.write_bytes(stock_bytes)

        def holdout(model: Path) -> dict:
            rows = benchmark_rows(worker, repo, model, model.with_suffix(".csv"))
            return paired_results(row for row in rows if row["split"] == "HOLDOUT")

        candidate_matches = holdout(staged)
        stock_matches = holdout(baseline)
        if candidate_matches.keys() != stock_matches.keys():
            raise RuntimeError("Candidate and stock holdout arenas differ")

        def points(matches: dict) -> int:
            # Doubled match points: win=2, draw=1, loss=0.
            return sum(outcome + 1 for sides in matches.values() for outcome, _ in sides.values())

        holdout_points = points(candidate_matches)
        stock_holdout_points = points(stock_matches)
        if holdout_points < stock_holdout_points and not allow_regression:
            raise RuntimeError(
                f"Holdout regression: candidate={holdout_points / 2:g}, stock={stock_holdout_points / 2:g}"
            )
        if stock.read_bytes() != stock_bytes:
            raise RuntimeError("Stock changed during holdout verification")
        staged.replace(stock)
    print(f"Promoted battle model: holdout={holdout_points / 2:g}, stock={stock_holdout_points / 2:g}")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--out-ron", type=Path, default=DEFAULT_CANDIDATE)
    parser.add_argument("--promote-to-stock", action="store_true", help="Install the candidate after paired holdout verification")
    parser.add_argument("--allow-holdout-regression", action="store_true", help="Allow a lower holdout match-point total when promoting")
    parser.add_argument("--gens", type=int)
    parser.add_argument("--fit-only", action="store_true", help="Export fitted weights without a league benchmark")
    parser.add_argument("--popsize", type=int, default=12)
    parser.add_argument("--warmstart-epochs", type=int, default=280)
    parser.add_argument("--seed", type=int, default=20261123)
    parser.add_argument("--learning-rate", type=float, default=0.45)
    parser.add_argument("--weight-decay", type=float, default=1e-4)
    parser.add_argument("--dataset-samples", type=int, default=20000)
    parser.add_argument("--qat-device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--start-ron", type=Path, help="Evolve an existing Hybrid model without imitation pretraining")
    parser.add_argument("--search-seed", type=int, default=20261123)
    parser.add_argument("--search-sigma", type=float, default=1.0, help="Initial CMA-ES step in normalized parameter units")
    parser.add_argument("--target-pairs", type=Path, action="append", default=[])
    parser.add_argument("--maneuver-trials", type=Path, action="append", default=[])
    parser.add_argument("--maneuver-epochs", type=int, default=32)
    parser.add_argument("--pair-epochs", type=int, default=80)
    parser.add_argument("--pair-distill-maneuvers", action="store_true")
    parser.add_argument("--pair-runtime-costs", action="store_true")
    parser.add_argument("--evolve", choices=("all", "target", "maneuvers", "tactics"), default="all")
    parser.add_argument("--policy-version", type=int, choices=range(1, 19), default=1)
    parser.add_argument(
        "--selection",
        choices=("weakest-arena", "lower-tail", "worst-family", "mean-score"),
        default="weakest-arena",
    )
    parser.add_argument("--arena-seed", type=int)
    parser.add_argument("--arena-family", choices=SELECTABLE_FAMILIES)
    parser.add_argument("--watch-every", type=int, default=10,
                        help="Record the first and every Nth evaluated battle in 3D (0 disables)")
    parser.add_argument("--deployment", choices=("close", "approach", "both"), default="close")
    parser.add_argument("--variants-per-family", type=int, choices=range(1, 9), default=1)
    parser.add_argument("--rust-bin", type=Path)
    args = parser.parse_args()
    if args.allow_holdout_regression and not args.promote_to_stock:
        parser.error("--allow-holdout-regression requires --promote-to-stock")
    if args.fit_only and args.gens not in (None, 0):
        parser.error("--fit-only does not run evolution")
    if args.gens is None:
        args.gens = 0 if args.fit_only else 16
    if not math.isfinite(args.search_sigma) or args.search_sigma <= 0:
        parser.error("--search-sigma must be finite and positive")
    if args.target_pairs and (args.start_ron is None or args.pair_epochs <= 0):
        parser.error("--target-pairs requires --start-ron and positive --pair-epochs")
    if args.maneuver_trials and (args.start_ron is None or args.maneuver_epochs <= 0):
        parser.error("--maneuver-trials requires --start-ron and positive --maneuver-epochs")
    if not 0 <= args.watch_every <= 1000:
        parser.error("--watch-every must be between 0 and 1000")
    if (args.pair_distill_maneuvers or args.pair_runtime_costs) and not args.target_pairs:
        parser.error("Pair training options require --target-pairs")
    if args.arena_seed is None and (
        args.deployment != "close" or args.selection == "worst-family" or args.arena_family is not None
    ):
        parser.error("A seeded arena suite is required for this deployment or selection")

    repo = Path(__file__).resolve().parent.parent
    try:
        out_path = candidate_output(repo, args.out_ron, args.promote_to_stock)
    except ValueError as error:
        parser.error(str(error))
    worker_name = "train_battle_ai_ml.exe" if os.name == "nt" else "train_battle_ai_ml"
    worker_exe = args.rust_bin.resolve() if args.rust_bin else repo / "target" / "sim-test" / worker_name
    if not worker_exe.exists():
        raise SystemExit(f"Build {worker_exe} first!")

    import numpy as np

    # [target_weight_milli, los_block_penalty, focus_bonus, wounded_finish_bonus,
    #  kite_threshold, flank_threshold, cover_threshold, kite_step]
    hp_lo = np.array([0, 0, 0, 0, 0, 0, 0, 40], dtype=np.float64)
    hp_hi = np.array([1000, 4000, 2000, 2000, 127, 127, 127, 600], dtype=np.float64)
    hp0 = np.array([220, 520, 820, 520, 58, 74, 32, 170], dtype=np.int32)
    if args.fit_only:
        serve_command = [str(worker_exe), "--serve-weights"]
    else:
        serve_command = [str(worker_exe), "--serve"]
    if args.arena_seed is not None and not args.fit_only:
        mode = {"close": "--serve-diverse", "approach": "--serve-approach", "both": "--serve-both"}[args.deployment]
        serve_command[1:] = [mode, str(args.arena_seed), str(args.variants_per_family)]
        if args.arena_family is not None:
            serve_command[1] = "--serve-family"
            serve_command.extend((args.arena_family, args.deployment))
    preview_dir = lab.run_directory()
    worker_env = {**os.environ, "RTS_ML_BATTLE_POLICY_VERSION": str(args.policy_version)}
    worker_env.pop("RTS_ML_ATTEMPT_DIR", None)
    worker_env.pop("RTS_ML_ATTEMPT_EVERY", None)
    attempts = None
    if preview_dir is not None and args.watch_every and not args.fit_only:
        attempts = preview_dir.resolve() / "battle-attempts"
        attempts.mkdir(exist_ok=True)
        worker_env.update(RTS_ML_ATTEMPT_DIR=str(attempts), RTS_ML_ATTEMPT_EVERY=str(args.watch_every),
                          RTS_ML_BATTLE_PROGRESS="1")
    proc = subprocess.Popen(
        serve_command,
        cwd=str(repo),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        bufsize=1,
        env=worker_env,
    )
    assert proc.stdin is not None and proc.stdout is not None
    ready = proc.stdout.readline().strip()
    if not ready.startswith("READY "):
        raise RuntimeError(f"Battle evaluator failed to start: {ready}")
    print(f"[worker] {ready}", flush=True)

    def wire_weights(values):
        return ",".join(str(int(round(value))) for value in values)

    enabled = preview_dir is not None and "watch_replay=1" in ready.split()
    reference = None

    def capture_duel(weights, stage, step, name, measured=None):
        if not enabled:
            return
        try:
            prefix = "match-" if measured is not None else ""
            kind = "battle-league" if measured is not None else "battle-preview"
            path = preview_dir.resolve() / "battle-previews" / f"{prefix}{stage}-{step:04d}.rtsr"
            path.parent.mkdir(exist_ok=True)
            opponent = f"@{measured[0]}" if measured is not None else reference
            proc.stdin.write(f"WATCH {path}\t{wire_weights(weights)}\t{opponent}\n")
            proc.stdin.flush()
            response = proc.stdout.readline().strip().split("\t")
            if len(response) != 4 or response[0] != "WATCHED" or not path.is_file():
                raise RuntimeError(response[0][:180] or "воркер не ответил")
            _, arena, outcome, score = response
            if measured is not None and (arena, outcome, score) != measured[1:]:
                raise RuntimeError("исход повторного матча отличается от оценки лиги")
            result = {"1": "победа", "0": "ничья", "-1": "поражение"}[outcome]
            lab.attempt(path, f"{name} · {result} ({float(score):+.1f}) · {arena}", stage, step, kind,
                        score=float(score), outcome=int(outcome), leader=measured is None and stage == "league",
                        weights=wire_weights(weights))
        except (OSError, ValueError, RuntimeError, KeyError) as error:
            print(f"[3D] Не удалось сохранить дуэль: {error}", flush=True)

    def starting_duel(weights, label):
        nonlocal reference
        reference = wire_weights(weights)
        capture_duel(weights, "start", 0, label)

    if args.start_ron is None:
        def before_qat(layers):
            starting_duel(np.concatenate([*layers, hp0]), "До обучения")
        layers = train_qat_warmstart(
            epochs=args.warmstart_epochs,
            device=args.qat_device,
            n_samples=args.dataset_samples,
            seed=args.seed,
            learning_rate=args.learning_rate,
            weight_decay=args.weight_decay,
            on_initial=before_qat if enabled else None,
        )
        x0_int = np.concatenate([*layers, hp0])
    else:
        proc.stdin.write(f"LOAD {args.start_ron.resolve()}\n")
        proc.stdin.flush()
        reply = proc.stdout.readline().strip()
        if not reply.startswith("LOADED "):
            proc.stdin.close()
            proc.wait()
            raise RuntimeError(f"Battle checkpoint could not be loaded: {reply}")
        x0_int = np.array([int(value) for value in reply.removeprefix("LOADED ").split(",")])
        if enabled:
            starting_duel(x0_int, "Стартовый чекпойнт")
    if len(x0_int) != PARAMETER_COUNT:
        raise RuntimeError(f"Expected {PARAMETER_COUNT} checkpoint parameters, received {len(x0_int)}")
    if args.target_pairs:
        x0_int = fine_tune_target_pairs(
            x0_int, args.target_pairs, args.pair_epochs, args.qat_device,
            args.pair_distill_maneuvers, args.pair_runtime_costs,
        )
    if args.maneuver_trials:
        x0_int = fine_tune_maneuver_trials(
            x0_int, args.maneuver_trials, args.maneuver_epochs, args.qat_device, args.policy_version,
        )
    def save_checkpoint(vec: np.ndarray, generation: int, stage="league") -> None:
        payload = ",".join(str(int(round(v))) for v in vec)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix=".battle-checkpoint-", dir=out_path.parent) as temporary:
            checkpoint = Path(temporary) / "model.ron"
            proc.stdin.write(f"SAVE {checkpoint} {payload}\n")
            proc.stdin.flush()
            reply = proc.stdout.readline().strip()
            if not reply.startswith("SAVED "):
                raise RuntimeError(f"Battle checkpoint failed: {reply}")
            if lab.run_directory() is not None:
                journal_checkpoint = Path(temporary) / "journal.ron"
                shutil.copyfile(checkpoint, journal_checkpoint)
                journal_checkpoint.replace(out_path.with_name(f"checkpoint-{generation:04d}.ron"))
            checkpoint.replace(out_path)
        if lab.run_directory() is not None:
            checkpoint = out_path.with_name(f"checkpoint-{generation:04d}.ron")
            lab.artifact(checkpoint, "Веса лидера", stage, generation, "checkpoint")

    if args.start_ron is None or args.target_pairs or args.maneuver_trials:
        capture_duel(x0_int, "arena", 0, "После подгонки")

    if args.fit_only:
        lab.stage("checkpoint", "Rust сохраняет тактические веса")
        try:
            save_checkpoint(x0_int, 0, stage="checkpoint")
        finally:
            proc.stdin.close()
            status = proc.wait()
        if status != 0:
            raise RuntimeError("Battle weights worker failed")
        if args.promote_to_stock:
            promote_to_stock(worker_exe, repo, out_path, args.allow_holdout_regression)
        return

    import cma

    selection_key = {
        "weakest-arena": "robust_score",
        "lower-tail": "lower_tail_score",
        "worst-family": "family_floor_score",
    }.get(args.selection)
    trace = "match_trace=1" in ready and (selection_key is not None or lab.run_directory() is not None)
    if selection_key is not None and not trace:
        proc.stdin.close()
        proc.wait()
        raise RuntimeError("Paired-arena selection requires a worker providing match traces")
    opponents = ["Rules"]
    first_matches = {}
    live_battle = trace and attempts is not None and "live_battle=1" in ready.split()
    report_batch = trace and lab.run_directory() is not None and "batch_report=1" in ready.split()
    live = live_battle or (report_batch and attempts is not None)
    evaluation_preview = "live" if live else "recordings" if attempts is not None else None

    def eval_batch(vecs: list[np.ndarray], generation=0, candidate=None, phase="league") -> list[tuple[float, float, float]]:
        candidates = [wire_weights(vec) for vec in vecs]
        payload = ";".join(candidates)
        command = ("EVAL_BATCH_REPORT" if report_batch else "EVAL_BATCH_LIVE" if live_battle
                   else "EVAL_BATCH_TRACE" if trace else "EVAL_BATCH")
        proc.stdin.write(f"{command} {payload}\n")
        proc.stdin.flush()
        resp = proc.stdout.readline().strip()
        rules_matches = [[] for _ in vecs]
        first_matches.clear()
        while resp.startswith(("MATCH_PLAN\t", "MATCH\t", "WATCH_SAMPLE\t", "LIVE_BATTLE\t")):
            if resp.startswith("MATCH_PLAN\t"):
                lab.emit("match_plan", stage=phase, step=generation, count=int(resp.split("\t")[1]))
                resp = proc.stdout.readline().strip()
                continue
            if resp.startswith("LIVE_BATTLE\t"):
                _, number, arena, side, tick, end_hash, *identity = resp.split("\t")
                progress = json.loads(identity.pop()) if identity and identity[-1].startswith("{") else None
                label = f"{side} · {arena}"
                variant = None
                if identity:
                    index, opponent = map(int, identity)
                    rival = opponents[opponent]
                    opponent_label = "правил" if rival == "Rules" else f"«{rival}»"
                    label += f" · против {opponent_label}"
                    if phase == "league":
                        variant = (index + 1, len(candidates))
                lab.emit("live_battle", ordinal=int(number), label=label, tick=int(tick),
                         stage=phase, step=generation, side=side, variant=variant,
                         end_hash=None if end_hash == "-" else int(end_hash), battle_progress=progress)
                resp = proc.stdout.readline().strip()
                continue
            if resp.startswith("WATCH_SAMPLE\t"):
                number, label = watch_sample_label(resp, generation, opponents)
                if attempts is not None:
                    _, _, index, _, _, side, outcome, *score = resp.split("\t")
                    index = int(index)
                    lab.attempt(attempts / f"attempt-{number:08}.rtsr", label, phase, generation, "battle-attempt",
                                ordinal=number, candidate=candidate or f"g{generation:04d}-{index + 1:04d}",
                                score=float(score[0]) if score else None, outcome=int(outcome),
                                weights=candidates[index], side=side,
                                variant=(index + 1, len(candidates)) if phase == "league" else None)
                    if live:
                        try:
                            (attempts / f"attempt-{number:08d}.live.rtsr").unlink(missing_ok=True)
                        except OSError:
                            pass
                resp = proc.stdout.readline().strip()
                continue
            _, index, opponent, arena, side, outcome, score, *detail = resp.split("\t")
            if enabled:
                first_matches.setdefault((int(index), int(opponent)), (side, arena, outcome, score))
            details = None
            if detail:
                a_alive, b_alive, a_armed, b_armed, a_damage, b_damage, alive_pts, armed_pts, damage_pts, outcome_pts, failed = detail
                details = {"alive": [int(a_alive), int(b_alive)], "armed": [int(a_armed), int(b_armed)],
                           "damage": [float(a_damage), float(b_damage)],
                           "score_parts": [float(v) for v in (alive_pts, armed_pts, damage_pts, outcome_pts)],
                           "failed": failed == "1"}
            lab.emit("match", stage=phase, step=generation, arena=arena, side=side,
                     id=candidate or f"g{generation:04d}-{int(index) + 1:04d}",
                     opponent=opponents[int(opponent)], outcome=int(outcome), score=float(score), details=details)
            if details is not None and details["failed"]:
                raise RuntimeError(f"Battle rollout failed for {arena}/{side} against {opponents[int(opponent)]}")
            if selection_key is not None and opponent == "0":
                rules_matches[int(index)].append({"split": "TRAIN", "arena": arena, "side": side, "win": outcome, "score": score})
            resp = proc.stdout.readline().strip()
        assert resp.startswith("SCORES "), f"unexpected reply: {resp[:120]}"
        out = []
        for i, item in enumerate(resp[len("SCORES ") :].split(";")):
            s, w = item.split(":")
            score, match_points = float(s), float(w)
            if selection_key is not None:
                summary = summarize(rules_matches[i])
                selection = summary[selection_key]
                if selection is None:
                    raise RuntimeError("Arena worker returned no seeded families")
                # Preserve the Rules objective when new Hall-of-Fame opponents enter.
                selection += 0.001 * math.tanh(score / 400)
                out.append((selection, summary["mean_match_points"], score))
            else:
                out.append((score, match_points, score))
        return out

    def capture_league(weights, index, stage, step, name):
        opponent = len(opponents) - 1
        match = first_matches.get((index, opponent))
        if match is not None:
            side, arena, outcome, score = match
            label = f"{name} · {side} против {opponents[opponent]}"
            capture_duel(weights, stage, step, label, measured=(opponent, arena, outcome, score))

    initial_name = "Чекпоинт" if args.start_ron is not None else "QAT"
    lab.stage("arena", "Начальная проверка против Rules",
              preview=evaluation_preview or ("recordings" if enabled else "disabled"))
    init_sc, init_wr, init_league = eval_batch([x0_int.astype(np.float64)], candidate=initial_name, phase="arena")[0]
    capture_league(x0_int, 0, "arena", 0, initial_name)
    lab.metrics("arena", 0, score=init_league, selection_score=init_sc, win_rate=100 * init_wr)
    print(
        f"[init] {initial_name} vs Rules: score={init_league:+.2f} selection={init_sc:+.4f} match_points={init_wr*100:.1f}%",
        flush=True,
    )

    best_vec = x0_int.astype(np.float64).copy()
    best_score = init_sc
    best_wr = init_wr

    idx_hp = sum(LAYER_SIZES)
    scales = np.concatenate([np.repeat([5.0, 10.0, 5.0, 10.0], LAYER_SIZES),
                             [55.0, 100.0, 130.0, 120.0, 10.0, 10.0, 6.0, 25.0]])
    positions = evolution_positions(args.evolve)
    search_scales = scales[positions]
    print(f"[CMA-ES] {args.evolve}: {len(positions)} of {PARAMETER_COUNT} parameters", flush=True)

    es = cma.CMAEvolutionStrategy(
        x0_int[positions].astype(np.float64) / search_scales,
        args.search_sigma,
        {
            "CMA_diagonal": True,
            "popsize": args.popsize,
            "seed": args.search_seed,
            "verbose": -9,
        },
    )

    lab.stage("league", "Лига CMA-ES: варианты весов и тактики играют на одинаковых аренах", args.gens,
              preview=evaluation_preview or ("leaders" if enabled else "disabled"))
    save_checkpoint(best_vec, 0)

    t0 = time.perf_counter()
    sample_every = max(1, (args.gens + 7) // 8)
    for gen in range(1, args.gens + 1):
        xs_norm = es.ask()
        cands = []
        for x in xs_norm:
            v = x0_int.astype(np.float64)
            v[positions] = x * search_scales
            v[idx_hp : idx_hp + 8] = np.clip(v[idx_hp : idx_hp + 8], hp_lo, hp_hi)
            cands.append(v)
        lab.begin_generation("league", gen, len(cands), "score")
        res = eval_batch(cands, gen)
        scores = [r[0] for r in res]
        wrs = [r[1] for r in res]
        es.tell(xs_norm, [-s for s in scores])

        bi = int(np.argmax(scores))
        if scores[bi] > best_score:
            best_score = scores[bi]
            best_wr = wrs[bi]
            best_vec = cands[bi].copy()
            save_checkpoint(best_vec, gen)

        lab.population("league", gen, scores, win_rate=[100 * w for w in wrs], league_score=[r[2] for r in res])
        lab.metrics("league", gen, champion=best_score, win_rate=100 * best_wr)
        if gen in (1, args.gens) or gen % sample_every == 0:
            capture_duel(cands[bi], "league", gen, f"Лучший в поколении {gen}")
            capture_league(cands[bi], bi, "league", gen, f"Поколение {gen}")

        # League self-play: after initial Rules mastery, add champion to HOF opponent pool!
        if gen in (6, 12) and gen < args.gens:
            hof_payload = ",".join(str(int(round(v))) for v in best_vec)
            proc.stdin.write(f"ADD_HOF {hof_payload}\n")
            proc.stdin.flush()
            hof_reply = proc.stdout.readline().strip()
            if not hof_reply.startswith("OK pool="):
                raise RuntimeError(f"Could not update opponent pool: {hof_reply}")
            opponents = ["Rules", *(opponents[1:] + [f"Чемпион G{gen}"])[-2:]]
            lab.emit("league", stage="league", step=gen, opponents=opponents)
            # Re-score best_vec on the updated league pool so global best tracking stays calibrated!
            best_score, best_wr, league_score = eval_batch([best_vec], gen, "Чемпион", "calibration")[0]
            lab.metrics("calibration", gen, score=league_score, selection_score=best_score, win_rate=100 * best_wr)
            print(
                f"  [League HOF] gen {gen:02d}: added champion ({hof_reply}), calibrated league score={league_score:+.2f} selection={best_score:+.4f}",
                flush=True,
            )

        elapsed = time.perf_counter() - t0
        hp = [int(round(best_vec[idx_hp + k])) for k in range(8)]
        print(
            f"  gen {gen:02d}/{args.gens} | gen_best={scores[bi]:+.4f} (match_pts={wrs[bi]*100:.0f}%) | "
            f"overall={best_score:+.4f} (match_pts={best_wr*100:.0f}%) | "
            f"hp={hp} | {elapsed:.1f}s",
            flush=True,
        )

    proc.stdin.write("QUIT\n")
    proc.stdin.flush()
    if proc.wait() != 0:
        raise RuntimeError("Battle evaluator failed")
    if lab.run_directory() is not None:
        lab.artifact(out_path, "Итоговые веса", kind="checkpoint")
        lab.stage("verify", "Отдельная проверка против правил, включая незнакомые арены", 2,
                  preview="reports")
        report = out_path.with_name("benchmark-comparison.csv")
        with tempfile.TemporaryDirectory(prefix=".battle-report-", dir=report.parent) as temporary:
            staged_report = Path(temporary) / report.name
            rows = benchmark_rows(worker_exe, repo, out_path, staged_report)
            staged_report.replace(report)
        for step, split in enumerate(("TRAIN", "HOLDOUT"), 1):
            subset = [row for row in rows if row["split"] == split]
            lab.metrics("verify", step, **{f"{split.lower()}_score": sum(float(r["score"]) for r in subset) / len(subset),
                        f"{split.lower()}_win_rate": 100 * sum((int(r["win"]) + 1) / 2 for r in subset) / len(subset)})
            for row in subset:
                lab.emit("match", stage="verify", step=step, id="Итоговая модель", opponent="Rules",
                         arena=row["arena"], side=row["side"], outcome=int(row["win"]), score=float(row["score"]),
                         split=split, details=benchmark_details(row))
        lab.artifact(report, "Проверка по аренам: обучение и holdout", "verify")
        reference_seed = args.seed if args.arena_seed is None else args.arena_seed
        verify_seeded_battles(worker_exe, repo, out_path, reference_seed, args.arena_family)
    if args.promote_to_stock:
        promote_to_stock(worker_exe, repo, out_path, args.allow_holdout_regression)


if __name__ == "__main__":
    main()
