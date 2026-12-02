#!/usr/bin/env python3
"""Train contact scores with compact interactions between observed RTS features."""

import argparse
import json
from dataclasses import replace
from pathlib import Path

import numpy as np

import train_contact_pairwise as pairwise
import train_contact_phase as phase


COUNT = 18
WIDTH = phase.CONTEXT_FEATURE_COUNT + COUNT


def expand(features):
    context = features[phase.FEATURE_COUNT:]
    if len(context) != 23:
        raise ValueError("Contact interactions require the 23 observed features")
    cover = context[16] - context[15]
    target_lane = context[11] - context[10]
    route_reload = features[6]
    (_, enemy_ready, _, _, own_damage, enemy_damage, gap, shields, target_reload, aim_change,
     _, _, target_protected, target_ready, allies_aiming, _, _, _, outgoing, incoming, _, travel, progress) = context
    terms = (
        (cover, incoming), (cover, enemy_damage), (cover, own_damage),
        (cover, route_reload), (outgoing, route_reload), (incoming, own_damage),
        (incoming, enemy_ready), (outgoing, travel), (travel, route_reload), (progress, own_damage),
        (target_lane, target_reload), (target_lane, aim_change),
        (target_protected, target_reload), (target_ready, own_damage), (allies_aiming, target_reload),
        (outgoing, allies_aiming), (incoming, shields), (gap, outgoing),
    )
    # Rust's signed integer division truncates toward zero.
    extra = []
    for left, right in terms:
        product = left * right
        quotient = abs(product) // phase.FEATURE_SCALE
        extra.append(quotient if product >= 0 else -quotient)
    return [*features, *extra]


def regularized_batches(batches):
    for x, w, y, penalty in batches:
        modified = penalty.copy()
        for i in range(len(modified)):
            if i % WIDTH >= phase.CONTEXT_FEATURE_COUNT:
                modified[i, i] += 1.75
        yield x, w, y, modified


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("--pairwise", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    states = [replace(state, options={action: (expand(row[0]), *row[1:]) for action, row in state.options.items()})
              for state in phase.load_states(args.indices)]
    folds = {"full": np.ones(len(states), dtype=bool)}
    for split in ("family", "cohort", "deployment", "opponent"):
        values = np.array([getattr(state, split) for state in states])
        if len(set(values)) > 1:
            folds.update({f"{split}/{value}": values != value for value in sorted(set(values))})
    builder = pairwise.build_batches if args.pairwise else phase.build_batches
    batches = tuple(regularized_batches(builder(states, folds)))
    models, timing = phase.fit_device(batches, len(folds), args.benchmark_cuda)
    predictions = phase.evaluate(states, models, folds)
    summary = {name: {fold: phase.summarize(rows) for fold, rows in by_fold.items()}
               for name, by_fold in predictions.items()}
    args.out.mkdir(parents=True, exist_ok=True)
    for name, by_fold in models.items():
        assert all(abs(w) <= 1_000_000 for w in by_fold[0])
        (args.out / f"{name}.txt").write_text(",".join(map(str, by_fold[0])), encoding="ascii")
    report = dict(states=len(states), labels=sum(len(state.options) for state in states), models=summary, timing=timing,
                  width=WIDTH, pairwise=args.pairwise)
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=predictions), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
