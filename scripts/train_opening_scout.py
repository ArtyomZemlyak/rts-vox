#!/usr/bin/env python3
"""Rank opening alternatives before the extended physical forecast."""

import argparse
import json
import math
from pathlib import Path
from statistics import mean
from time import perf_counter

import numpy as np

from train_plan_search import PLANS, SHORT_MARGIN, load_trials


CONTEXT = 107
COMMON = 70
SCALE = 10_000
FORECAST_INPUTS = 16
INPUTS = COMMON + 2 * (CONTEXT - COMMON) + FORECAST_INPUTS
META_INPUTS = 14
ENEMY_SPIDERS = META_INPUTS + (COMMON - META_INPUTS - 4) // 2 + 2
INTERACTION_GEOMETRY = (0, 1, 5, 6, 7, 10)
INTERACTIONS = 6 * len(INTERACTION_GEOMETRY)
NAMES = (*PLANS[1:], "rules-opening")
PLAN_INPUT = dict(zip(NAMES, np.eye(len(NAMES)), strict=True))


def load(paths, score_column, *, context_column="initial_features"):
    def opening_row(key, plan, forecast, entry):
        initial = json.loads(entry[context_column])
        scores = float(entry["short_score"]), float(entry[score_column])
        if (len(initial) != CONTEXT or any(type(value) is not int or abs(value) > 127 for value in initial)
                or not all(map(math.isfinite, scores))):
            raise ValueError(f"Invalid opening context for {key}/{plan}")
        short, _, win, _ = forecast
        return np.asarray(initial) / 127, np.asarray(short) / 127, *scores, win

    return load_trials(paths, outcomes_required=False, transform=opening_row)


def interactions_of(initial):
    features = np.rint(initial * 127).astype(np.int32)
    conditions = (features[10], features[2] - features[3], features[8] - features[9],
                  features[COMMON - 4], features[COMMON - 3], features[ENEMY_SPIDERS])
    geometry = features[COMMON + np.asarray(INTERACTION_GEOMETRY)]
    return np.trunc(np.outer(conditions, geometry).ravel() / 127) / 127


def inputs(plan, row, base, *, initial_only=False, interactions=False):
    initial, short, score, _, _ = row
    geometry = initial[COMMON:]
    forecast = (np.zeros(FORECAST_INPUTS),) if initial_only else (
        short[1:10], short[13:18], np.clip([score / 400, base[2] / 400], -1.5, 1.5),
    )
    tail = (interactions_of(initial),) if interactions else ()
    return np.concatenate((PLAN_INPUT[plan], geometry, geometry - base[0][COMMON:], initial[:COMMON],
                           *forecast, *tail))


def fit_models(states, excluded, device, *, initial_only=False, interactions=False, terminal_only=False,
               late_forecast_only=False):
    keys, samples, target, influence = [], [], [], []
    for key, plans in states.items():
        base = plans["base"]
        alternatives = [(name, row) for name, row in plans.items() if name != "base"]
        if terminal_only:
            outcomes = [row[-1] for row in plans.values() if row[-1] is not None]
            if len(set(outcomes)) < 2:
                continue
            reference = base[-1] if base[-1] is not None else mean(outcomes)
            alternatives = [(name, row) for name, row in alternatives if row[-1] is not None]
        for name, row in alternatives:
            keys.append(key)
            samples.append(inputs(name, row, base, initial_only=initial_only, interactions=interactions))
            if terminal_only:
                target.append((row[-1] - reference) / 2)
            else:
                late = np.tanh((row[3] - base[3]) / 400)
                if initial_only and not late_forecast_only:
                    early = np.tanh((row[2] - base[2]) / 400)
                    late = (early + late) / 2
                target.append(late)
            influence.append(1 / len(alternatives))
    if not samples:
        raise ValueError("Training needs opening alternatives")
    values, target = np.asarray(samples), np.asarray(target)[:, None]
    selected = np.array([[key not in cohort for key in keys] for cohort in excluded])
    if not selected.any(axis=1).all():
        raise ValueError("Every fold needs training alternatives")
    penalty = 1.5 * np.eye(values.shape[1])
    if device == "cuda":
        import torch

        if not torch.cuda.is_available():
            raise RuntimeError("CUDA training requires PyTorch with an available CUDA device")

        def index_on_device(array):
            return torch.from_numpy(array).to("cuda")

        values, target, influence, penalty = map(index_on_device, (values, target, np.asarray(influence), penalty))
        concatenate, stack, solve = torch.cat, torch.stack, torch.linalg.solve
    else:
        index_on_device = np.asarray
        concatenate, stack, solve = np.concatenate, np.stack, np.linalg.solve

    # Each fold excludes a different subset of the same weighted training rows.
    # Reuse the full normal equations when the held-out portion is smaller.
    design = concatenate((values, target), 1)
    weighted = values.T * influence
    full = weighted @ design
    systems = []
    for keep in selected:
        removed = np.count_nonzero(~keep)
        if removed == 0:
            systems.append(full)
            continue
        subtract = removed <= len(keep) - removed
        indices = index_on_device(np.flatnonzero(~keep if subtract else keep))
        partial = weighted[:, indices] @ design[indices]
        systems.append(full - partial if subtract else partial)
    equations = stack(systems)
    gram, rhs = equations[:, :, :-1], equations[:, :, -1:]
    coefficients = solve(gram + penalty, rhs)
    if device == "cuda":
        return (coefficients[:, :, 0] * SCALE).round().int().cpu().numpy()
    return np.rint(coefficients[:, :, 0] * SCALE).astype(np.int32)


def fit_listwise(states, excluded, device, terminal_weight, *, initial_only=False, interactions=False):
    import torch

    if device == "cuda" and not torch.cuda.is_available():
        raise RuntimeError("CUDA training requires PyTorch with an available CUDA device")
    active = {key: plans for key, plans in states.items() if len(plans) > 1}
    if not active:
        raise ValueError("Training needs opening alternatives")
    width = max(len(plans) - 1 for plans in active.values())
    dimensions = len(NAMES) + INPUTS + (INTERACTIONS if interactions else 0)
    rows = np.zeros((len(active), width, dimensions))
    utility = np.zeros((len(active), width))
    present = np.zeros_like(utility, dtype=bool)
    partial_outcomes = np.zeros_like(utility)
    partial_present = np.zeros_like(present)
    base_outcomes = np.zeros_like(utility)
    base_present = np.zeros_like(present)
    for group, plans in enumerate(active.values()):
        base = plans["base"]
        labelled = all(row[-1] is not None for row in plans.values())
        distinct_outcomes = {row[-1] for name, row in plans.items() if name != "base" and row[-1] is not None}
        partial = not labelled and len(distinct_outcomes) > 1
        for index, (name, row) in enumerate((p for p in plans.items() if p[0] != "base")):
            rows[group, index] = inputs(name, row, base, initial_only=initial_only, interactions=interactions)
            early = math.tanh((row[2] - base[2]) / 240)
            late = math.tanh((row[3] - base[3]) / 240)
            terminal = row[-1] / 2 if labelled else 0
            utility[group, index] = (early + late) / 2 + terminal_weight * terminal
            present[group, index] = True
            if partial and row[-1] is not None:
                partial_outcomes[group, index] = row[-1] / 2
                partial_present[group, index] = True
            elif not labelled and base[-1] is not None and row[-1] is not None and row[-1] != base[-1]:
                base_outcomes[group, index] = float(row[-1] > base[-1])
                base_present[group, index] = True

    # Every candidate in one state shares the same normalization.
    center = rows.sum(axis=1) / present.sum(axis=1)[:, None]
    rows = (rows - center[:, None, :]) * present[:, :, None]
    folds = np.asarray([[key not in cohort for key in active] for cohort in excluded], dtype=np.float64)
    counts = folds.sum(axis=1, keepdims=True)
    if not counts.all():
        raise ValueError("Every fold needs training alternatives")
    design, valid, targets, weights = (
        torch.from_numpy(array).to(device) for array in (rows, present, utility, folds / counts)
    )
    target_probabilities = torch.softmax((targets * 3).masked_fill(~valid, -1.0e6), dim=-1)
    partial_mask = partial_target = None
    if terminal_weight > 0 and partial_present.any():
        partial_mask = torch.from_numpy(partial_present).to(device)
        partial_logits = torch.from_numpy(partial_outcomes).to(device) * 3
        partial_target = torch.softmax(partial_logits.masked_fill(~partial_mask, -1.0e6), dim=-1)
    base_mask = base_target = base_mass = None
    if terminal_weight > 0 and base_present.any():
        base_mask = torch.from_numpy(base_present).to(device)
        base_target = torch.from_numpy(base_outcomes).to(device)
        base_mass = base_mask.sum(dim=-1, keepdim=True).clamp_min(1)
    design = design.reshape(-1, dimensions)
    fitted = []
    for batch in weights.split(32):
        coefficients = torch.zeros((len(batch), dimensions), device=device, dtype=design.dtype)
        for _ in range(96):
            logits = (coefficients @ design.T).reshape(len(batch), len(active), width)
            probabilities = torch.softmax(logits.masked_fill(~valid, -1.0e6), dim=-1)
            error = probabilities - target_probabilities
            if partial_mask is not None:
                partial_probabilities = torch.softmax(logits.masked_fill(~partial_mask, -1.0e6), dim=-1)
                comparison = (partial_probabilities - partial_target).masked_fill(~partial_mask, 0)
                error += terminal_weight * comparison
            if base_mask is not None:
                comparison = (logits.sigmoid() - base_target).masked_fill(~base_mask, 0) / base_mass
                error += terminal_weight * comparison
            error *= batch[:, :, None]
            gradient = error.reshape(len(batch), -1) @ design + 0.03 * coefficients
            coefficients -= 0.25 * gradient
        fitted.append((coefficients * SCALE).round().int().cpu())
    return torch.cat(fitted).numpy()


def write_model(path, model, listed=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    parts = [",".join(map(str, model[len(NAMES):]))]
    parts.extend(f"{name}={value}" for name, value in zip(NAMES, model[:len(NAMES)], strict=True)
                 if listed is None or name in listed)
    path.write_text("\n".join(parts) + "\n", encoding="ascii")


def choose(arms, score_index):
    reference = arms["base"][score_index]
    candidate = max(arms, key=lambda name: arms[name][score_index])
    return candidate if arms[candidate][score_index] - reference >= SHORT_MARGIN else "base"


def duration_group(plan):
    for prefix in ("actor-shot-", "brief-", "one-", "shot-"):
        if plan.startswith(prefix) and plan[len(prefix):] in {"left", "right", "spread", "focus"}:
            return plan[len(prefix):]
    return plan


def compare(states, models, limit, *, initial_only=False, interactions=False, group_durations=False,
            contact_expand_below=None, listed_by_state=None):
    result = {}
    for key, plans in states.items():
        short = choose(plans, 2)
        if short != "base" and not initial_only:
            result[key] = short, short, 0, 0
            continue
        base = plans["base"]
        model = models[key]
        def rank(name):
            vector = inputs(name, plans[name], base, initial_only=initial_only, interactions=interactions)
            if initial_only:
                return int(np.rint(vector * 127).astype(np.int64) @ model)
            return float(vector @ model)

        if contact_expand_below is not None:
            shortlisted = plans
            if "stop-opening" in plans and base[3] > contact_expand_below:
                listed = listed_by_state.get(key) if listed_by_state is not None else None
                eligible = [name for name in plans if name not in ("base", "stop-opening")
                            and (listed is None or name in listed)]
                omitted = set(sorted(eligible, key=rank, reverse=True)[limit:])
                shortlisted = {name: row for name, row in plans.items() if name not in omitted}
            result[key] = choose(plans, 3), choose(shortlisted, 3), len(plans), len(shortlisted)
            continue

        ranking = sorted((name for name in plans if name != "base"), key=rank, reverse=True)
        if group_durations:
            grouped = {}
            for name in ranking:
                grouped.setdefault(duration_group(name), name)
            ranking = list(grouped.values())
        keep = set(ranking[:limit])
        shortlisted = {plan: row for plan, row in plans.items() if plan in keep or plan == "base"}
        if initial_only:
            short_scout = choose(shortlisted, 2)
            result[key] = (short if short != "base" else choose(plans, 3),
                           short_scout if short_scout != "base" else choose(shortlisted, 3),
                           len(plans), len(shortlisted))
        else:
            result[key] = choose(plans, 3), choose(shortlisted, 3), len(ranking), len(keep)
    selected = {"/".join(key): {"full": full, "scout": scout, "full_win": states[key][full][-1],
                               "scout_win": states[key][scout][-1]}
                for key, (full, scout, _, _) in result.items()}
    return {"fixed_points": mean((item["full_win"] + 1) / 2 for item in selected.values()),
            "scout_points": mean((item["scout_win"] + 1) / 2 for item in selected.values()),
            "full_forecasts": sum(row[2] for row in result.values()),
            "scout_forecasts": sum(row[3] for row in result.values()), "selected": selected}


def scenario_group(arena, split):
    parts = arena.rsplit("_", 3)
    if len(parts) >= 3 and parts[-2].isdecimal() and parts[-1].isdecimal():
        return parts[-2] if split == "seed" else parts[-3]
    return arena


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--weights", required=True, type=Path)
    parser.add_argument("--report", required=True, type=Path)
    parser.add_argument("--fold-dir", type=Path)
    parser.add_argument("--score-column", default="score_240")
    parser.add_argument("--limit", type=int, choices=range(1, 5), default=2)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--initial-only", action="store_true", help="fit a shortlist before the first physical forecast")
    parser.add_argument("--group-durations", action="store_true", help="keep at most one duration per tactic when scoring the shortlist")
    parser.add_argument("--listed-only", action="store_true", help="export plan biases only for plans present in training")
    parser.add_argument("--contact-expand-below", type=int,
                        help="evaluate the contact shortlist and keep all plans below this continuation score")
    parser.add_argument("--interactions", action="store_true",
                        help="learn how firing readiness, army balance and distance change route priorities")
    target = parser.add_mutually_exclusive_group()
    target.add_argument("--listwise-terminal-weight", type=float,
                        help="rank alternatives jointly and include complete match outcomes with this weight")
    target.add_argument("--terminal-only", action="store_true",
                        help="fit changes in match points from known outcomes for terminal retries")
    target.add_argument("--late-forecast-only", action="store_true",
                        help="train the initial shortlist from the later forecast")
    parser.add_argument("trials", nargs="+", type=Path)
    args = parser.parse_args()
    if args.listwise_terminal_weight is not None:
        if not math.isfinite(args.listwise_terminal_weight) or args.listwise_terminal_weight < 0:
            parser.error("--listwise-terminal-weight must be a finite nonnegative number")
    if args.terminal_only and not args.initial_only:
        parser.error("--terminal-only requires --initial-only")
    if args.late_forecast_only and not args.initial_only:
        parser.error("--late-forecast-only requires --initial-only")
    if args.group_durations and not args.initial_only:
        parser.error("--group-durations requires --initial-only")
    if args.contact_expand_below is not None and (not args.initial_only or args.group_durations):
        parser.error("--contact-expand-below needs --initial-only and no duration grouping")
    states = load(args.trials, args.score_column)
    measured = {key: arms for key, arms in states.items() if all(row[-1] is not None for row in arms.values())}
    excluded = {("all", "all"): set()}
    for split in ("seed", "family"):
        grouping = {key: scenario_group(key[0], split) for key in states}
        if len(set(grouping.values())) < 2:
            continue
        for held in sorted(set(grouping.values())):
            excluded[split, held] = {key for key, group in grouping.items() if group == held}
    started = perf_counter()
    if args.listwise_terminal_weight is None:
        fitted = fit_models(states, excluded.values(), args.device, initial_only=args.initial_only,
                            interactions=args.interactions, terminal_only=args.terminal_only,
                            late_forecast_only=args.late_forecast_only)
    else:
        fitted = fit_listwise(states, excluded.values(), args.device, args.listwise_terminal_weight,
                              initial_only=args.initial_only, interactions=args.interactions)
    elapsed = (perf_counter() - started) * 1000
    def listed(held):
        if not args.listed_only:
            return None
        return {name for key, plans in states.items() if key not in held for name in plans}

    write_model(args.weights, fitted[0], listed(set()))
    by_scope = {}
    listed_by_state = {}
    for ((split, held), keys), model in zip(excluded.items(), fitted, strict=True):
        if keys:
            names = listed(keys)
            if args.fold_dir:
                write_model(args.fold_dir / f"{split}-{held}.txt", model, names)
            by_scope.setdefault(split, {}).update((key, model) for key in keys)
            if args.contact_expand_below is not None and names is not None:
                listed_by_state.setdefault(split, {}).update((key, names) for key in keys)
    scopes = {split: compare(measured, models, args.limit, initial_only=args.initial_only,
                             interactions=args.interactions, group_durations=args.group_durations,
                             contact_expand_below=args.contact_expand_below,
                             listed_by_state=listed_by_state.get(split))
              for split, models in by_scope.items()} if measured else {}
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps({"states": len(states), "branches": sum(map(len, states.values())),
                                       "states_with_terminal_outcomes": len(measured),
                                       **({"initial_only": True} if args.initial_only else {}),
                                       **({"group_durations": True} if args.group_durations else {}),
                                       **({"interactions": INTERACTIONS} if args.interactions else {}),
                                       **({"terminal_only": True} if args.terminal_only else {}),
                                       **({"late_forecast_only": True} if args.late_forecast_only else {}),
                                       **({"contact_expand_below": args.contact_expand_below}
                                          if args.contact_expand_below is not None else {}),
                                       **({"listwise_terminal_weight": args.listwise_terminal_weight}
                                          if args.listwise_terminal_weight is not None else {}),
                                       "training": {"device": args.device, "milliseconds": elapsed, "models": len(fitted)},
                                       "result": scopes},
                                      indent=2, allow_nan=False) + "\n", encoding="utf-8")
    for split, result in scopes.items():
        print(split, result["fixed_points"], result["scout_points"],
              result["full_forecasts"], result["scout_forecasts"])


if __name__ == "__main__":
    main()
