#!/usr/bin/env python3
"""Fit the opening reserve to paired outcomes after tactical replanning."""

import argparse
import json
from itertools import combinations
from pathlib import Path
from statistics import mean
from time import perf_counter

import numpy as np

from train_opening_scout import INTERACTIONS, NAMES, SCALE, choose, inputs, load, scenario_group

SALVO_MARKER = "@salvo-context=1"


def read_states(paths, *, context_column="initial_features"):
    states = {}
    for path in paths:
        with path.open(encoding="utf-8-sig") as file:
            columns = file.readline().strip().split("\t")
        forecast_columns = [name for name in columns if name.startswith("score_")]
        if not forecast_columns or not {"phase_tick", "phase_plan", context_column} <= set(columns):
            raise ValueError(f"{path} needs adaptive outcomes, a --score-at value and {context_column}")
        for key, plans in load([path], forecast_columns[0], context_column=context_column).items():
            if key in states:
                raise ValueError(f"Duplicate arena/side {key} in {path}")
            if any(row[-1] is None for row in plans.values()):
                raise ValueError(f"{path} has incomplete outcomes for {key}")
            states[key] = plans
    return states


def encode(plans, name):
    known = name if name != "base" else NAMES[0]
    row = inputs(known, plans[name], plans["base"], initial_only=True, interactions=True)
    if name == "base":
        row[:len(NAMES)] = 0
    return row


def fit(states, menu, held_out, device):
    import torch

    differences, influence = [], []
    for key, plans in states.items():
        if plans[choose(plans, 2)][-1] > 0:
            continue
        eligible = {name: encode(plans, name) for name in plans if name == "base" or name in menu}
        pairs = []
        for first, second in combinations(eligible, 2):
            gain = plans[first][-1] - plans[second][-1]
            if gain:
                difference = eligible[first] - eligible[second]
                pairs.append((np.sign(gain) * difference, abs(gain)))
        if not pairs:
            continue
        total = sum(gain for _, gain in pairs)
        differences.extend(difference for difference, _ in pairs)
        influence.extend((key, gain / total) for _, gain in pairs)
    if not differences:
        raise ValueError("No varying outcomes among the listed reserve plans")

    masks = np.asarray([
        [0 if key in excluded else weight for key, weight in influence] for excluded in held_out
    ])
    mass = masks.sum(axis=1, keepdims=True)
    design = torch.from_numpy(np.stack(differences)).to(device)
    weights = torch.from_numpy(masks / mass.clip(min=1)).to(device)
    coefficients = torch.zeros((len(weights), design.shape[1]), dtype=design.dtype, device=device)
    # Normalize each arena/side equally, then solve all held-out fits together.
    for _ in range(120):
        error = -(coefficients @ design.T).neg().sigmoid() * weights
        gradient = error @ design + 0.06 * coefficients
        coefficients -= 0.12 * gradient
    return (coefficients * SCALE).round().int().cpu().numpy(), set(np.flatnonzero(mass[:, 0] == 0))


def read_prior(path, width):
    values, *biases = path.read_text(encoding="ascii").splitlines()
    named = dict(line.split("=", 1) for line in biases if line != SALVO_MARKER)
    coefficients = [int(named.get(name, 0)) for name in NAMES] + list(map(int, values.split(",")))
    if len(coefficients) == width - INTERACTIONS:
        coefficients.extend([0] * INTERACTIONS)
    if len(coefficients) != width:
        raise ValueError(f"Invalid initial model length in {path}")
    return np.asarray(coefficients)


def evaluate(states, prior_states, menu, fold_rows, no_train, prior):
    records = []
    for key, weights in fold_rows.items():
        plans = states[key]
        primary = choose(plans, 2)
        baseline = plans[primary][-1]
        eligible = [name for name in plans if name in menu]
        if baseline > 0 or not eligible:
            continue
        encoded = {name: np.rint(encode(plans, name) * 127).astype(np.int64) for name in eligible}
        prior_encoded = encoded if states is prior_states else {
            name: np.rint(encode(prior_states[key], name) * 127).astype(np.int64) for name in eligible
        }
        best = {
            "physical": max(eligible, key=lambda name: plans[name][2]),
            "prior": max(eligible, key=lambda name: prior_encoded[name] @ prior),
            "learned": max(eligible, key=lambda name: encoded[name] @ weights),
            "oracle": max(eligible, key=lambda name: plans[name][-1]),
        }
        points = {policy: (max(baseline, plans[name][-1]) + 1) / 2 for policy, name in best.items()}
        points["primary"] = (baseline + 1) / 2
        records.append({
            "arena": key[0], "side": key[1], "primary": primary, "selected": best, "points": points,
            "untrained_fold": key in no_train,
        })
    points = {policy: mean(row["points"][policy] for row in records)
              for policy in records[0]["points"]} if records else {}
    return {"points": points, "matches": records}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--menu", required=True, help="Comma-separated opening plan names")
    parser.add_argument("--prior", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--salvo-context", action="store_true", help="Use explicit assignment features")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--weights", type=Path, required=True)
    parser.add_argument("reports", type=Path, nargs="+")
    args = parser.parse_args()
    menu = tuple(dict.fromkeys(args.menu.split(",")))
    if not set(menu) <= set(NAMES):
        parser.error("--menu must name known non-base plans")

    import torch

    torch.set_num_threads(1)
    legacy = read_states(args.reports)
    states = read_states(args.reports, context_column="salvo_context_features") if args.salvo_context else legacy
    prior_uses_salvos = SALVO_MARKER in args.prior.read_text(encoding="ascii").splitlines()
    if prior_uses_salvos and not args.salvo_context:
        parser.error("The prior uses salvo context, so --salvo-context is required")
    prior_states = states if prior_uses_salvos else legacy
    folds = [("all", set())]
    for split in ("seed", "family"):
        groups = sorted({scenario_group(key[0], split) for key in states})
        folds.extend((split, {key for key in states if scenario_group(key[0], split) == group})
                     for group in groups)
    if args.device == "cuda":
        torch.empty(1, device=args.device)
    started = perf_counter()
    weights, empty_folds = fit(states, set(menu), [keys for _, keys in folds], args.device)
    elapsed = perf_counter() - started
    prior = read_prior(args.prior, weights.shape[1])
    results = {}
    for split in ("seed", "family"):
        models = {key: values for (group, keys), values in zip(folds, weights, strict=True)
                  if group == split for key in keys}
        no_train = {key for index in empty_folds if folds[index][0] == split for key in folds[index][1]}
        results[split] = evaluate(states, prior_states, set(menu), models, no_train, prior)

    coefficients, named = weights[0][len(NAMES):], dict(zip(NAMES, weights[0][:len(NAMES)], strict=True))
    lines = [",".join(map(str, coefficients))]
    if args.salvo_context:
        lines.append(SALVO_MARKER)
    lines.extend(f"{name}={named[name]}" for name in menu)
    args.weights.write_text("\n".join(lines) + "\n", encoding="ascii")
    output = {"states": len(states), "folds": len(folds), "untrained_folds": len(empty_folds),
              "fit_seconds": elapsed, "device": args.device, "menu": menu,
              "salvo_context": args.salvo_context, "splits": results}
    args.out.write_text(json.dumps(output, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({**{k: v for k, v in output.items() if k != "splits"},
                      "points": {k: v["points"] for k, v in results.items()}}, ensure_ascii=False))


if __name__ == "__main__":
    main()
