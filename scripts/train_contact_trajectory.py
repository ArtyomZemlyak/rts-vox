#!/usr/bin/env python3
"""Fit contact rankers on short trajectory differences and full RTS Vox outcomes."""

import argparse
import csv
import hashlib
import json
from dataclasses import replace
from pathlib import Path
from statistics import mean
from tempfile import TemporaryDirectory

import numpy as np

import train_contact_interactions as interactions
import train_contact_pairwise as pairwise
import train_contact_phase as phase


CHECKPOINTS = [40, 80, 160]
WIDTH = interactions.WIDTH + 6 * len(CHECKPOINTS)
POLICIES = ("static", "preview-all", "preview-top-two", "heuristic-all", "heuristic-top-two")
HEURISTIC_MARGIN = 12


def load_states(indices):
    cohorts = {}
    stages = {}
    traces = {}
    for path in indices:
        index = json.loads(path.read_bytes())
        if index["checkpoints"] != CHECKPOINTS:
            raise ValueError(f"Unexpected preview checkpoints in {path}")
        stage = index.get("decision_stage", "after-shot")
        for case in index["cases"]:
            cohort = case["cohort"]
            if stages.setdefault(cohort, stage) != stage:
                raise ValueError(f"Mixed decision stages in cohort {cohort}")
            table = (path.parent / case["table"]).resolve()
            if hashlib.sha256(table.read_bytes()).hexdigest() != case["sha256"]:
                raise ValueError(f"Trajectory digest mismatch in {table}")
            cohorts.setdefault(cohort, []).append(dict(case, table=str(table)))
            scope = case["family"], case["seed"], case["deployment"], case["opponent"]
            with table.open(newline="", encoding="utf-8") as source:
                for row in csv.DictReader(source, delimiter="\t"):
                    key = (*scope, row["side"])
                    actions = traces.setdefault(key, {})
                    action = tuple(json.loads(row["action"]))
                    if action in actions:
                        raise ValueError(f"Repeated trajectory in {table}")
                    actions[action] = json.loads(row["trajectory"])
    with TemporaryDirectory(prefix="rts-contact-trajectory-") as temporary:
        paths = []
        for cohort, cases in cohorts.items():
            path = Path(temporary) / f"context-{cohort}.json"
            index = dict(cohort=cohort, cases=cases, feature_count=phase.CONTEXT_FEATURE_COUNT,
                         decision_stage=stages[cohort])
            path.write_text(json.dumps(index), encoding="utf-8")
            paths.append(path)
        states = phase.load_states(paths)
    return states, traces


def differences(trace, reference):
    values = []
    for current, base in zip(trace, reference, strict=True):
        win, alive, other_alive, armed, other_armed, damage, other_damage, _ = current
        base_win, base_alive, base_other_alive, base_armed, base_other_armed, base_damage, base_other_damage, base_score = base
        raw = ((win - base_win) / 2,
               (alive - other_alive - base_alive + base_other_alive) / 4,
               (armed - other_armed - base_armed + base_other_armed) / 4,
               damage - base_damage, other_damage - base_other_damage, base_score / 600)
        values.extend(round(max(-1, min(1, value)) * phase.FEATURE_SCALE) for value in raw)
    return values


def fitting_folds(states):
    folds = {"full": np.ones(len(states), dtype=bool)}
    for split in ("family", "cohort", "deployment", "opponent"):
        values = np.array([getattr(state, split) for state in states])
        if len(set(values)) > 1:
            folds.update({f"{split}/{value}": values != value for value in sorted(set(values))})
    return folds


def fit_preview_batches(states, folds, width=WIDTH):
    for x, sample_weight, target, penalty in pairwise.build_batches(states, folds):
        penalty = penalty.copy()
        for index in range(len(penalty)):
            column = index % width
            if column >= phase.CONTEXT_FEATURE_COUNT:
                penalty[index, index] += 1.75 if column < interactions.WIDTH else 3.0
        yield x, sample_weight, target, penalty


def heuristic_choice(options, traces):
    best = min(options, key=lambda action: (-traces[action][-1][-1], action), default=None)
    return best if best is not None and traces[best][-1][-1] - traces[phase.BASE][-1][-1] >= HEURISTIC_MARGIN else None


def evaluate(static, preview, traces, folds, ordinary, dynamic):
    rows = {name: {} for name in POLICIES}
    for index, (fold, mask) in enumerate(folds.items()):
        if fold == "full":
            continue
        split, label = fold.split("/", 1)
        for original, with_preview, training in zip(static, preview, mask, strict=True):
            if training:
                continue
            ranking = sorted(original.options, key=lambda action: (
                -sum(value * weight for value, weight in zip(original.options[action][0], ordinary[index], strict=True)), action))
            shortlist = {action: with_preview.options[action] for action in ranking[:2]}
            scope = original.family, original.seed, original.deployment, original.opponent, original.side
            measured = traces[scope]
            oracle_all = max([0, *(values[1] for values in original.options.values())])
            oracle_shortlist = max([0, *(values[1] for values in shortlist.values())])
            choices = (phase.choose(original.options, ordinary[index]), phase.choose(with_preview.options, dynamic[index]),
                       phase.choose(shortlist, dynamic[index]), heuristic_choice(original.options, measured),
                       heuristic_choice(shortlist, measured))
            for name, action in zip(POLICIES, choices, strict=True):
                gain = 0 if action is None else original.options[action][1]
                rows[name].setdefault(split, []).append(dict(held_out=label, family=original.family, seed=original.seed,
                    deployment=original.deployment, opponent=original.opponent, side=original.side, action=action,
                    gain=gain, baseline=original.baseline, oracle_all=oracle_all, oracle_shortlist=oracle_shortlist))
    return rows


def expand_states(states, traces):
    static, preview = [], []
    for state in states:
        scope = state.family, state.seed, state.deployment, state.opponent, state.side
        actions = traces[scope]
        reference = actions[phase.BASE]
        ordinary = {key: (interactions.expand(values[0]), *values[1:]) for key, values in state.options.items()}
        projected = {key: (features + differences(actions[key], reference), gain, utility)
                     for key, (features, gain, utility) in ordinary.items()}
        static.append(replace(state, options=ordinary))
        preview.append(replace(state, options=projected))
    return static, preview


def summarize_selection(rows):
    result = phase.summarize(rows)
    result["oracle_all"] = result["baseline"] + mean(row["oracle_all"] for row in rows)
    result["oracle_shortlist"] = result["baseline"] + mean(row["oracle_shortlist"] for row in rows)
    return result


def summarize_by(rows, field):
    return {label: summarize_selection([row for row in rows if row[field] == label])
            for label in sorted({row[field] for row in rows})}


def summarize_rows(rows):
    return {name: {split: {**summarize_selection(values), "by_fold": summarize_by(values, "held_out")}
                   for split, values in splits.items()} for name, splits in rows.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("--holdout", type=Path)
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    states, traces = load_states(args.indices)
    static, preview = expand_states(states, traces)
    if args.holdout:
        held, held_traces = load_states([args.holdout])
        if {state.seed for state in held} & {state.seed for state in states}:
            raise ValueError("Holdout and training may not share map seeds")
        held_static, held_preview = expand_states(held, held_traces)
    folds = fitting_folds(states)
    static_batch = tuple(interactions.regularized_batches(pairwise.build_batches(static, folds)))
    preview_batch = tuple(fit_preview_batches(preview, folds))
    ordinary, static_timing = phase.fit_device(static_batch, len(folds), args.benchmark_cuda)
    dynamic, dynamic_timing = phase.fit_device(preview_batch, len(folds), args.benchmark_cuda)
    rows = evaluate(static, preview, traces, folds, ordinary["shared"], dynamic["shared"])
    summary = summarize_rows(rows)
    args.out.mkdir(parents=True, exist_ok=True)
    weights = args.out / "preview-shared.txt"
    weights.write_text(",".join(map(str, dynamic["shared"][0])), encoding="ascii")
    report = dict(states=len(states), labels=sum(len(state.options) for state in states), models=summary,
                  timing=dict(static=static_timing, preview=dynamic_timing), checkpoints=CHECKPOINTS,
                  weights_sha256=hashlib.sha256(weights.read_bytes()).hexdigest(),
                  indices_sha256={str(path): hashlib.sha256(path.read_bytes()).hexdigest() for path in args.indices})
    if args.holdout:
        held_rows = evaluate(held_static, held_preview, held_traces, {"independent/holdout": np.zeros(len(held), dtype=bool)},
                             ordinary["shared"][:1], dynamic["shared"][:1])
        report["holdout"] = dict(states=len(held), sha256=hashlib.sha256(args.holdout.read_bytes()).hexdigest(),
                                 models={name: {"total": summarize_selection(groups["independent"]),
                                                "by_family": summarize_by(groups["independent"], "family"),
                                                "by_opponent": summarize_by(groups["independent"], "opponent")}
                                         for name, groups in held_rows.items()})
        for name in POLICIES:
            rows[name].update(held_rows[name])
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=rows), indent=2), encoding="utf-8")
    print(json.dumps({"timing": report["timing"], "states": len(states), "points": {
        name: {split: values["points"] for split, values in splits.items()} for name, splits in summary.items()}}), flush=True)


if __name__ == "__main__":
    main()
