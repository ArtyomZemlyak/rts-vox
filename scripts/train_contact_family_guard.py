#!/usr/bin/env python3
"""Fit contact rankers that check whether predicted gains transfer between map families."""

import argparse
import hashlib
import json
from dataclasses import replace
from pathlib import Path

import numpy as np

import train_contact_interactions as interactions
import train_contact_pairwise as pairwise
import train_contact_phase as phase


POLICIES = ("full", "family-guard", "strict-family-guard")


def expand_state(state):
    options = {action: (interactions.expand(values[0]), *values[1:]) for action, values in state.options.items()}
    return replace(state, options=options)


def fitting_folds(states):
    families = np.array([state.family for state in states])
    evaluations = {"full": np.ones(len(states), dtype=bool)}
    for split in ("family", "cohort", "deployment", "opponent"):
        values = np.array([getattr(state, split) for state in states])
        if len(set(values)) > 1:
            evaluations.update({f"{split}/{value}": values != value for value in sorted(set(values))})

    # Reuse identical masks, including a full fit without one family and the
    # ordinary model in the outer evaluation for that family.
    masks = {}
    indices = []
    for train in evaluations.values():
        members = [train, *(train & (families != family) for family in sorted(set(families[train])))]
        offsets = []
        for mask in members:
            key = mask.tobytes()
            if key not in masks:
                masks[key] = len(masks), mask
            offsets.append(masks[key][0])
        indices.append(offsets)
    return evaluations, {str(index): mask for index, mask in masks.values()}, indices


def choose(options, members, policy):
    best = None
    for action, (inputs, _, _) in options.items():
        full = sum(value * coef for value, coef in zip(inputs, members[0], strict=True))
        if policy == "full" or full < phase.THRESHOLD:
            score = full
        else:
            alternates = sorted(sum(value * coef for value, coef in zip(inputs, member, strict=True))
                                for member in members[1:])
            rank = 1 if policy == "family-guard" else 0
            score = min(full, alternates[min(rank, len(alternates) - 1)])
        candidate = -score, action
        if score >= phase.THRESHOLD and (best is None or candidate < best):
            best = candidate
    return best[1] if best else None


def evaluate(states, evaluations, members):
    reports = {policy: {} for policy in POLICIES}
    for (fold, train), bank in zip(evaluations.items(), members, strict=True):
        if fold == "full":
            continue
        split, value = fold.split("/", 1)
        for state, used_for_fit in zip(states, train, strict=True):
            if used_for_fit:
                continue
            for policy in POLICIES:
                action = choose(state.options, bank, policy)
                gain = 0 if action is None else state.options[action][1]
                reports[policy].setdefault(split, []).append(dict(
                    held_out=value, family=state.family, seed=state.seed, opponent=state.opponent, side=state.side,
                    deployment=state.deployment, baseline=state.baseline, gain=gain, action=action))
    return reports


def summarize(rows):
    return {policy: {split: {**phase.summarize(values),
                            "by_fold": {label: phase.summarize([row for row in values if row["held_out"] == label])
                                        for label in sorted({row["held_out"] for row in values})}}
                     for split, values in splits.items()} for policy, splits in rows.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    states = [expand_state(state) for state in phase.load_states(args.indices)]
    if len({state.family for state in states if state.options}) < 3:
        raise ValueError("Training needs alternatives in at least three map families")
    evaluations, masks, indices = fitting_folds(states)
    batches = tuple(interactions.regularized_batches(pairwise.build_batches(states, masks)))
    fitted, timing = phase.fit_device(batches, len(masks), args.benchmark_cuda)
    members = [[fitted["shared"][index] for index in offsets] for offsets in indices]
    assert all(abs(weight) <= 1_000_000 for member in members[0] for weight in member)
    rows = evaluate(states, evaluations, members)
    args.out.mkdir(parents=True, exist_ok=True)
    model = args.out / "guard-bank.json"
    model.write_text(json.dumps({"width": interactions.WIDTH, "members": members[0]}, separators=(",", ":")) + "\n", encoding="utf-8")
    report = dict(states=len(states), labels=sum(len(state.options) for state in states), models=summarize(rows),
                  fits=len(masks), timing=timing, weights_sha256=hashlib.sha256(model.read_bytes()).hexdigest(),
                  index_sha256={path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in args.indices})
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=rows), indent=2), encoding="utf-8")
    print(json.dumps({"states": len(states), "fits": len(masks), "timing": timing,
                      "points": {policy: {split: values["points"] for split, values in splits.items()}
                                 for policy, splits in report["models"].items()}}), flush=True)


if __name__ == "__main__":
    main()
