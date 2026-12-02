"""Fit the option to keep the fixed RTS shortlist from held-out swap proposals."""

import json
import os
import sys
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
swap = import_module("score-contact-fixed-swap-v1")
ASSETS = {**swap.ASSETS, "scorer": Path(__file__).resolve(), "proposal": Path(swap.__file__).resolve(),
          "previous_fit": swap.audit.LAB / "runs/rts-vox-contact-fixed-swap-v1/nodes/node_0/contact-fixed-swap-index.json"}
MODELS = ("ridge-swap", "expected-swap")
FRACTIONS = (0, 25, 50, 75, 90, 100)


def folds_for(battles):
    groups = np.asarray([battle.seed % 4 for battle in battles])
    folds = swap.forecast.trajectory.fitting_folds(battles)
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    return folds, groups


def nested_folds(folds, groups):
    all_folds = dict(folds)
    validation = {}
    for outer, train in folds.items():
        validation[outer] = {}
        for group in sorted(set(groups[train])):
            hold = train & (groups == group)
            name = f"{outer}@{group}"
            inner = train & ~hold
            if not inner.any():
                raise ValueError(f"{outer} has no independent maps for learning abstention")
            all_folds[name] = inner
            validation[outer][name] = hold
    return all_folds, validation


def proposal(row, weights):
    options = row["alternatives"]

    def margin(item):
        _, (inputs, _) = item
        return sum(a * b for a, b in zip(inputs, weights, strict=True))

    best = min(options.items(), key=lambda item: (-margin(item), item[0]), default=None)
    if best is None:
        return 0, 0.0
    return -(-margin(best) // swap.SCALE), best[1][1][1] - row["standard"][1]


def offset_at(proposals, percentile):
    positive = sorted(value for value, _ in proposals if value > 0)
    if percentile == 0 or not positive:
        return 0
    if percentile == 100:
        return positive[-1]
    return positive[(len(positive) - 1) * percentile // 100]


def choose_offset(proposals):
    # Penalize regression more than the same-sized improvement.
    def adjusted_gain(percentile):
        offset = offset_at(proposals, percentile)
        return sum(gain if gain > 0 else 1.5 * gain for score, gain in proposals if score > offset)
    return max(FRACTIONS, key=lambda percentile: (adjusted_gain(percentile), percentile))


def calibrate(rows, outer_folds, validation, bank):
    calibrated, used = {}, {}
    for name, mask in outer_folds.items():
        inner = [proposal(row, bank[fold]) for fold, held in validation[name].items()
                 for row, test in zip(rows, held, strict=True) if test]
        if len(inner) != int(mask.sum()):
            raise ValueError(f"Incomplete held-out proposal pool in {name}")
        percentile = choose_offset(inner)
        outer = [proposal(row, bank[name]) for row, trained in zip(rows, mask, strict=True) if trained]
        offset = offset_at(outer, percentile)
        weights = bank[name]
        keep_fixed = percentile == 100
        calibrated[name] = [0] * len(weights) if keep_fixed else [weights[0] - offset, *weights[1:]]
        if any(abs(value) > 1_000_000 for value in calibrated[name]):
            raise ValueError("Calibration exceeded the native coefficient range")
        used[name] = dict(percentile=percentile, bias_offset=None if keep_fixed else offset,
                          keep_fixed=keep_fixed, independent_choices=len(inner))
    return calibrated, used


def score(row, original, recalibrated):
    core = swap.score(row, *original)
    gated = swap.score(row, *recalibrated)
    for model in MODELS:
        label = f"{model}-gated"
        core["policies"][label] = gated["policies"][model]
        core["models"][label] = gated["models"][model]
    return core


def summarize(rows):
    result = swap.with_strata(rows)
    for name in rows[0]["models"]:
        result["policies"][name]["replacements"] = sum(row["models"][name]["swap"] is not None for row in rows)
    return result


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: swap.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Abstention training assets differ from the frozen request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    battles, held = swap.read_battles()
    rows = [swap.make_example(row, prior) for row in battles]
    base_folds, groups = folds_for(battles)
    fitting, validation = nested_folds(base_folds, groups)
    ridge_weights, timing_r = swap.ridge(rows, fitting)
    expected_weights, timing_e = swap.paired.fit_expected(rows, fitting, True)
    banks = {name: dict(zip(fitting, weights, strict=True))
             for name, weights in zip(MODELS, (ridge_weights, expected_weights), strict=True)}
    original = json.loads(ASSETS["previous_fit"].read_bytes())["weights"]
    if original != {name: bank["full"] for name, bank in banks.items()}:
        raise ValueError("The frozen base models changed when adding the nested folds")
    recalibrated, thresholds = {}, {}
    for name, bank in banks.items():
        recalibrated[name], thresholds[name] = calibrate(rows, base_folds, validation, bank)

    def weights_at(banks, fold):
        return tuple(banks[name][fold] for name in MODELS)

    results = {}
    for fold, mask in base_folds.items():
        label, _, group = fold.partition("/")
        if group:
            results.setdefault(label, []).extend(score(row, weights_at(banks, fold), weights_at(recalibrated, fold))
                                                 for row, used in zip(rows, mask, strict=True) if not used)
    results["difficult"] = [score(swap.make_example(row, prior), weights_at(banks, "full"), weights_at(recalibrated, "full"))
                            for row in held]
    reports = {split: summarize(predictions) for split, predictions in results.items()}
    output = dict(assets=frozen, training=len(battles), difficult=len(held), reports=reports, thresholds=thresholds,
                  weights={name: recalibrated[name]["full"] for name in MODELS}, timing={"ridge": timing_r, "expected": timing_e})
    Path("contact-swap-gates-index.json").write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"gated_points": reports["seed-group"]["policies"]["ridge-swap-gated"]["points"],
                      "reports": {split: entry["policies"] for split, entry in reports.items()}}), flush=True)


if __name__ == "__main__":
    main()
