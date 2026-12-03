"""Fit two RTS opening proposals to the result of the forecast's actual choice."""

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
pair = import_module("score-meta-opening-pair-transfer-v1")
coverage, fresh, absolute, corpus, transfer = pair.coverage, pair.fresh, pair.absolute, pair.corpus, pair.transfer
ASSETS = {**pair.ASSETS, "scorer": Path(__file__).resolve(), "pair_transfer": Path(pair.__file__).resolve()}
OUTPUT = "meta-opening-realized-pair-index.json"
MODES = ("v18", "fixed-coverage", "trained-coverage", "fixed-realized", "trained-realized", "trained-risk")
HARM_WEIGHT = 1.5


def read_states(data, tables):
    examples = []
    for seed in data["seeds"]:
        for mixed in (False, True):
            desc = tables[seed, mixed, "features"]
            opponents = {k: tables[seed, mixed, k] for k in corpus.OPPONENTS}
            for arena, side in sorted({key[:2] for key in desc}):
                deployment, family, _ = transfer.ARENA.fullmatch(arena).groups()
                keys = [(arena, side, a) for a in range(len(corpus.ACTIONS))]
                context = json.loads(opponents["v18"][keys[absolute.BASELINE]]["features"])
                descriptions = [json.loads(desc[key]["candidate_features"]) for key in keys]
                assert all(json.loads(table[key]["features"]) == context for table in opponents.values() for key in keys)
                phases = {a: json.loads(opponents["v18"][key]["phase_trace"]) for a, key in enumerate(keys)}
                available = [bool(d[0]) for d in descriptions]
                chosen = [fresh.horizon.choose(phases[absolute.BASELINE], combo, phases, fresh.LATE)[0]
                          if all(available[a] for a in combo) else absolute.BASELINE for combo in coverage.PAIRS]
                outcomes = [[int(table[key]["win"]) for key in keys] for table in opponents.values()]
                examples.append(dict(seed=seed, mixed=mixed, arena=arena, side=side, family=family,
                                     deployment="approach" if deployment == "approach" else "close",
                                     context=context, descriptors=descriptions, available=available,
                                     choices=chosen, outcomes=outcomes))
    return examples


def inputs(examples):
    available = np.asarray([row["available"] for row in examples])
    keys = [tuple(row[k] for k in ("seed", "mixed", "arena", "side")) for row in examples]
    states = {key: (row["context"], None) for key, row in zip(keys, examples, strict=True)}
    descriptors = {(*key, a): d for key, row in zip(keys, examples, strict=True)
                   for a, d in enumerate(row["descriptors"])}
    _, geometry = absolute.design_matrix(states, keys, descriptors, len(corpus.ACTIONS))
    terminal = np.asarray([row["outcomes"] for row in examples])
    baseline = terminal[:, :, absolute.BASELINE]
    branches = (terminal - baseline[:, :, None]) / 2
    design, legal, ceiling = coverage.pair_design(geometry, states, keys, available, branches)
    actions = np.asarray([row["choices"] for row in examples])
    actual = np.take_along_axis(terminal, actions[:, None, :], axis=2)
    deltas = (actual - baseline[:, :, None]) / 2
    return design, legal, deltas, ceiling, actual


def fit(design, legal, delta, folds):
    x = design.reshape(-1, design.shape[-1])
    with_cases = legal / legal.sum(axis=1, keepdims=True)
    w = (np.asarray(list(folds.values()))[:, :, None] * with_cases).reshape(len(folds), -1)
    penalty = np.eye(x.shape[1]) * 2.5
    mean_delta = delta.mean(axis=1)
    risk = (np.maximum(delta, 0) - HARM_WEIGHT * np.maximum(-delta, 0)).mean(axis=1)
    bank, timing = absolute.actor.fit.model.forecast.shortlist.fit(
        [(x, w, target.ravel(), penalty) for target in (mean_delta, risk)], True)
    return dict(zip(folds, zip(*bank, strict=True), strict=True)), dict(timing, lawful_pairs=int(legal.sum()))


def report(examples, matrices, prior, banks, folds, fold, seeds):
    design, legal, delta, ceiling, actual = matrices
    far = np.asarray([row["context"][10] >= 64 for row in examples])
    cases = {}
    for i, row in enumerate(examples):
        name = fold(row)
        fitted = banks[name]
        history = np.asarray(folds[name]) & (far == far[i])
        fixed_realized = (delta[history].mean(axis=1) * legal[history]).mean(axis=0)
        options = np.flatnonzero(legal[i])
        ranks, frozen = prior
        scores = (ranks[bool(far[i])], design[i] @ frozen, fixed_realized, *(design[i] @ w for w in fitted))
        pairs = [int(max(options, key=lambda a: (s[a], -a))) for s in scores]
        assert all(legal[i, a] for a in pairs)
        arena, side, mixed, family = (row[k] for k in ("arena", "side", "mixed", "family"))
        for j, opponent in enumerate(corpus.OPPONENTS):
            case = cases.setdefault((mixed, arena, opponent), dict(
                seed=seeds.index(row["seed"]) * len(transfer.FAMILIES) + transfer.FAMILIES.index(family),
                generation_seed=row["seed"], mixed=mixed, arena=arena, roster=absolute.ROSTERS[mixed],
                family=family, deployment=row["deployment"], opponent=opponent, states=[]))
            y = [row["outcomes"][j][absolute.BASELINE], *(int(actual[i, j, a]) for a in pairs)]
            actions = [absolute.BASELINE, *(row["choices"][a] for a in pairs)]
            case["states"].append(dict(side=side, actions=actions, outcomes=y,
                                       coverage=[float(ceiling[i, j, a]) for a in pairs]))
    cases = list(cases.values())
    summary = absolute.summarize(cases, MODES, MODES[2:])
    direct = {f"{opponent}/{arm}": absolute.audit.paired([c for c in cases if c["opponent"] == opponent],
                                                       arm, "fixed-realized", MODES)
              for opponent in corpus.OPPONENTS for arm in MODES[4:]}
    absolute.audit.adjust_holm(direct)
    summary["against-fixed-realized"] = direct
    return summary


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen realized pair inputs differ from the request")
    data = json.loads(pair.SOURCE.read_bytes())
    examples = read_states(data, pair.read_native(data))
    assert len(examples) == 80
    matrices = inputs(examples)
    splits = {key: sorted({r[key] for r in examples}) for key in ("seed", "family", "mixed")}
    folds = {"full": [True] * len(examples), **{f"{key}/{value}": [r[key] != value for r in examples]
             for key, groups in splits.items() for value in groups}}
    banks, timing = fit(*matrices[:3], folds)
    prior = pair.frozen_controls()
    reports = {key: report(examples, matrices, prior, banks, folds, lambda row: f"{key}/{row[key]}", data["seeds"])
               for key in splits}
    out = dict(assets=frozen, modes=MODES, reports=reports, timing=timing, weights=banks["full"])
    Path(OUTPUT).write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8")
    pts = reports["seed"]["groups"]["opponent"]
    print(json.dumps({"objective": pts["v18"]["trained-realized"] - pts["v18"]["fixed-realized"],
                      "points": {key: r["groups"]["opponent"] for key, r in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
