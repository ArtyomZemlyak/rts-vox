"""Fit harm penalties to paired RTS outcomes against the same opponent."""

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
held = import_module("score-meta-opening-combined-transfer-v1")
fit, combined, sparse, transfer, absolute = held.fit, held.combined, held.sparse, held.transfer, held.absolute
ASSETS = {**held.ASSETS, "scorer": Path(__file__).resolve(), "held_reader": held.ASSETS["scorer"]}
OUTPUT = "meta-opening-combined-paired-fit-index.json"
MODES = ("fixed-320", "combine-fixed-route", "existing-risk", "paired-risk")


def model_choices(row, weights):
    return [fit.cautious({i: x @ coef / absolute.VALUE_SCALE for i, x in row["inputs"].items()}, fit.MARGIN)
            for coef in weights]


def evaluate(rows, bank, split):
    cases = {}
    for row in rows:
        generation, family, mixed, arena, side = (row[k] for k in ("seed", "family", "mixed", "arena", "side"))
        choices = [0, row["direct"], *model_choices(row, bank[f"{split}/{row[split]}"])]
        for opponent, truth in zip(sparse.OPPONENTS, row["targets"], strict=True):
            case = cases.setdefault((opponent, mixed, arena), dict(seed=generation, opponent=opponent, family=family,
                                    roster=absolute.ROSTERS[mixed], deployment="approach" if arena.startswith("approach")
                                    else "close", states=[]))
            case["states"].append(dict(side=side, outcomes=[int(truth[i]) for i in choices],
                                      actions=[row["chosen"][i][0] for i in choices],
                                      work=[row["chosen"][i][1] for i in choices]))
    cases = list(cases.values())
    groups = {name: {key: absolute.points(group, MODES)
                     for key, group in absolute.audit.grouped(cases, fields).items()}
              for name, fields in (("opponent", ("opponent",)), ("family", ("opponent", "family")),
                                   ("deployment", ("opponent", "deployment")), ("roster", ("opponent", "roster")))}
    paired = {}
    for name in ("pooled", *sparse.OPPONENTS):
        group = [c for c in cases if name == "pooled" or c["opponent"] == name]
        states = [s for c in group for s in c["states"]]
        for base in (1, 2):
            paired[f"{name}/{MODES[base]}"] = dict(
                **absolute.audit.paired(group, "paired-risk", MODES[base], MODES),
                improved=sum(s["outcomes"][3] > s["outcomes"][base] for s in states),
                regressed=sum(s["outcomes"][3] < s["outcomes"][base] for s in states),
                changed_orders=sum(s["actions"][3] != s["actions"][base] for s in states))
    return dict(groups=groups, paired=paired)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen paired-fit inputs differ from the request")
    rows = fit.read_states()
    paired_rows = [dict(r, delta=(r["targets"] - r["targets"][:, :1]) / 2) for r in rows]
    splits = {key: sorted({r[key] for r in rows}) for key in ("seed", "family", "mixed")}
    folds = {"full": [True] * len(rows), **{f"{key}/{value}": [r[key] != value for r in rows]
             for key, groups in splits.items() for value in groups}}
    previous, original_timing = fit.fit(rows, folds)
    _, original_weights = held.controls()
    assert np.array_equal(previous["full"], original_weights)
    corrected, corrected_timing = fit.fit(paired_rows, folds)
    models = {name: (previous[name][1], corrected[name][1]) for name in folds}
    reports = {key: evaluate(paired_rows, models, key) for key in splits}
    offsets = {"different_baseline": sum(bool(r["targets"][0, 0] != r["targets"][1, 0]) for r in rows),
               "opposite_sign_scenario": sum(any(np.prod(r["delta"][:, i]) < 0 for i in r["inputs"])
                                             for r in paired_rows)}
    timing = dict(original=original_timing, paired=corrected_timing)
    output = dict(assets=frozen, modes=MODES, reports=reports, timing=timing, diagnostics=offsets,
                  weights=models["full"], margin=fit.MARGIN)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=reports["seed"]["paired"]["pooled/existing-risk"]["delta_points"],
                          points={name: report["groups"]["opponent"] for name, report in reports.items()},
                          diagnostics=offsets, timing=timing)), flush=True)


if __name__ == "__main__":
    main()
