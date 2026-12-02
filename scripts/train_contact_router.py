#!/usr/bin/env python3
"""Learn when to spend two RTS forecasts on fixed or learned candidates."""

import argparse
import hashlib
import json
from collections import Counter
from pathlib import Path
from statistics import mean

import numpy as np

import train_contact_cascade as cascade
import train_contact_interactions as interactions
import train_contact_pairwise as pairwise
import train_contact_phase as phase
import train_contact_shortlist as shortlist
import train_contact_trajectory as trajectory


POLICIES = ("fixed-two", "gated-two", "router", "cautious-router")
MARGINS = (0.0, 0.05)
INNER_FOLDS = 4


def build_expert_folds(folds, states):
    groups = np.array([state.seed % INNER_FOLDS for state in states])
    experts = {}
    for label, mask in folds.items():
        experts[label] = mask
        for group in range(INNER_FOLDS):
            experts[f"{label}/inner-{group}"] = mask & (groups != group)
    return experts, groups


def shortlisted(options, weights):
    fixed = cascade.fixed_rank(options)
    learned = cascade.ml_rank(options, weights)
    return fixed, learned


def route_features(options, fixed, learned, weights):
    if not fixed or set(fixed) == set(learned):
        return None
    score = {action: sum(value * coef for value, coef in zip(options[action][0], weights, strict=True))
             / (phase.FEATURE_SCALE * phase.WEIGHT_SCALE) for action in set(fixed) | set(learned)}
    first = options[fixed[0]][0]
    common = [value / phase.FEATURE_SCALE for value in first[:4] + first[phase.FEATURE_COUNT:phase.FEATURE_COUNT + 8]]
    counts = [sum(action[0] == kind for action in learned) - sum(action[0] == kind for action in fixed) for kind in range(3)]
    fixed_low = min(score[action] for action in fixed)
    learned_low = min(score[action] for action in learned)
    return np.array([*common, len(set(fixed) & set(learned)) / 2.0, *(count / 2 for count in counts),
                     min(1.0, max(-1.0, score[learned[0]] - max(score[a] for a in fixed))),
                     min(1.0, max(-1.0, learned_low - fixed_low)),
                     min(1.0, max(-1.0, (mean(score[a] for a in learned) - mean(score[a] for a in fixed))))])


def outcome(state, actions, measured):
    winner = trajectory.heuristic_choice(actions, measured)
    return winner, 0.0 if winner is None else state.options[winner][1]


def fit_router(states, traces, mask, label, base_weights, groups):
    features, targets = [], []
    for index, state in enumerate(states):
        if not mask[index]:
            continue
        weights = base_weights[f"{label}/inner-{groups[index]}"]
        fixed, learned = shortlisted(state.options, weights)
        row = route_features(state.options, fixed, learned, weights)
        if row is None:
            continue
        measured = traces[cascade.state_key(state)]
        target = outcome(state, learned, measured)[1] - outcome(state, fixed, measured)[1]
        features.append(row)
        targets.append(target)
    if not features:
        return None, dict(disagreements=0, changed_outcomes=0)
    matrix = np.asarray(features)
    fit = np.linalg.solve(matrix.T @ matrix + np.eye(matrix.shape[1]) * 2.0, matrix.T @ np.asarray(targets))
    weights = np.rint(fit * phase.WEIGHT_SCALE).astype(int).tolist()
    return weights, dict(disagreements=len(targets), changed_outcomes=sum(target != 0 for target in targets))


def score_states(states, traces, included, expert, router):
    result = {name: [] for name in POLICIES}
    for state, use in zip(states, included, strict=True):
        if not use:
            continue
        fixed, learned = shortlisted(state.options, expert)
        row = route_features(state.options, fixed, learned, expert)
        margin = 0.0 if row is None or router is None else float(row @ router) / phase.WEIGHT_SCALE
        choices = (fixed, learned, *(learned if margin > threshold else fixed for threshold in MARGINS))
        measured = traces[cascade.state_key(state)]
        for name, actions in zip(POLICIES, choices, strict=True):
            action, gain = outcome(state, actions, measured)
            result[name].append(dict(family=state.family, seed=state.seed, deployment=state.deployment, side=state.side,
                                     opponent=state.opponent, baseline=state.baseline, gain=gain, action=action,
                                     learned=actions == learned and set(fixed) != set(learned), predicted_gain=margin))
    return result


def summarize_rows(rows):
    return {**phase.summarize(rows), "switched": sum(row["learned"] for row in rows),
            "by_family": {family: phase.summarize([row for row in rows if row["family"] == family])
                          for family in sorted({row["family"] for row in rows})}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--holdout", type=Path)
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    original, traces = trajectory.load_states(args.indices)
    states, _ = trajectory.expand_states(original, traces)
    folds = trajectory.fitting_folds(states)
    experts, groups = build_expert_folds(folds, states)
    batch = next(interactions.regularized_batches(pairwise.build_batches(shortlist.gated_states(states, traces), experts)))
    (weights,), timing = shortlist.fit((batch,), args.benchmark_cuda)
    base_weights = dict(zip(experts, weights, strict=True))
    routers, diagnostics = {}, {}
    predictions = {name: {} for name in POLICIES}
    for label, train in folds.items():
        routers[label], diagnostics[label] = fit_router(states, traces, train, label, base_weights, groups)
        if label == "full":
            continue
        split, _ = label.split("/", 1)
        rows = score_states(states, traces, ~train, base_weights[label], routers[label])
        for name, values in rows.items():
            predictions[name].setdefault(split, []).extend(values)
    holdout = None
    if args.holdout:
        held, measured = trajectory.load_states([args.holdout])
        if {state.seed for state in held} & {state.seed for state in states}:
            raise ValueError("Training and holdout map seeds overlap")
        held, _ = trajectory.expand_states(held, measured)
        holdout = score_states(held, measured, np.ones(len(held), dtype=bool), base_weights["full"], routers["full"])

    args.out.mkdir(parents=True, exist_ok=True)
    weights_path = args.out / "router.json"
    weights_path.write_text(json.dumps(dict(gated=base_weights["full"], router=routers["full"], margins=MARGINS)), encoding="utf-8")
    summaries = {name: {split: summarize_rows(rows) for split, rows in subsets.items()} for name, subsets in predictions.items()}
    report = dict(states=len(states), timing=timing, experts=len(experts), router_training=diagnostics,
                  models=summaries, weights_sha256=hashlib.sha256(weights_path.read_bytes()).hexdigest(),
                  indices_sha256={str(path): hashlib.sha256(path.read_bytes()).hexdigest() for path in args.indices})
    if holdout is not None:
        report["holdout"] = dict(sha256=hashlib.sha256(args.holdout.read_bytes()).hexdigest(),
                                 models={name: summarize_rows(rows) for name, rows in holdout.items()})
        for name, rows in holdout.items():
            predictions[name]["holdout"] = rows
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=predictions), indent=2), encoding="utf-8")
    print(json.dumps({"timing": timing, "fit": diagnostics["full"], "points": {
        name: {split: stat["points"] for split, stat in subsets.items()} for name, subsets in summaries.items()}}), flush=True)


if __name__ == "__main__":
    main()
