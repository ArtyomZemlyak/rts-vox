"""Fit two complementary RTS opening proposals using matched terminal outcomes."""

import json
import os
import sys
from importlib import import_module
from itertools import combinations
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
horizon = import_module("score-meta-opening-horizon-v1")
absolute, corpus, transfer = horizon.absolute, horizon.corpus, horizon.transfer
ASSETS = {**horizon.pairwise.ASSETS, "scorer": Path(__file__).resolve(), "horizon": horizon.ASSETS["scorer"],
          "pairwise": horizon.ASSETS["pairwise"]}
OUTPUT = "meta-opening-pair-coverage-index.json"
PAIRS = tuple(combinations((a for a in range(len(corpus.ACTIONS)) if a != absolute.BASELINE), 2))
MODES = ("fixed-orders", "fixed-pair", "independent", "joint-pair", "full-menu")


def pair_design(geometry, states, keys, available, delta):
    left, right = np.asarray(PAIRS).T
    legal = available[:, left] & available[:, right]
    context = np.asarray([states[key][0] for key in keys])[:, (8, 9, 10, 20)] / 127
    identity = np.einsum("ab,sc->sabc", np.eye(len(PAIRS)), np.column_stack((np.ones(len(keys)), context)))
    local = geometry[:, :, len(corpus.ACTIONS) * (corpus.INPUTS + 1):]
    vectors = np.concatenate(((geometry[:, left] + geometry[:, right]) / 2,
                              np.abs(local[:, left] - local[:, right]),
                              identity.reshape(len(keys), len(PAIRS), -1)), axis=2)
    target = np.maximum(0, np.maximum(delta[:, :, left], delta[:, :, right]))
    return vectors, legal, target


def fit(vectors, legal, target, folds):
    x = vectors.reshape(-1, vectors.shape[-1])
    mass = legal / legal.sum(axis=1, keepdims=True)
    weights = (np.asarray(list(folds.values()))[:, :, None] * mass).reshape(len(folds), -1)
    result, timing = absolute.actor.fit.model.forecast.shortlist.fit(
        [(x, weights, target.mean(axis=1).ravel(), np.eye(x.shape[1]) * 2.5)], True)
    return dict(zip(folds, np.asarray(result[0]), strict=True)), dict(timing, lawful_pairs=int(legal.sum()))


def compare(keys, cases, available, far, delta, vectors, legal, target, folds, banks, pairwise_banks, geometry):
    reports = {}
    for kind in ("seed", "family", "roster"):
        rows = []
        for name, mask in folds.items():
            if not name.startswith(kind + "/"):
                continue
            training = np.asarray(mask)
            for i in np.flatnonzero(~training):
                by_distance = training & (far == far[i])
                prior = (delta[by_distance].mean(axis=1) * available[by_distance]).mean(axis=0)
                options = np.flatnonzero(legal[i])
                same_distance = legal[by_distance]
                expected = (target[by_distance].mean(axis=1) * same_distance).mean(axis=0)
                ordinary = geometry[i] @ pairwise_banks[name][0]
                pair_scores = vectors[i] @ banks[name]
                retained = [a for a in np.flatnonzero(available[i]) if a != absolute.BASELINE]
                fixed = tuple(sorted(sorted(retained, key=lambda a: (-prior[a], a))[:2]))
                independent = tuple(sorted(sorted(retained, key=lambda a: (-ordinary[a], a))[:2]))
                choices = (PAIRS.index(tuple(sorted(fixed))), max(options, key=lambda a: (expected[a], -a)),
                           PAIRS.index(independent), max(options, key=lambda a: (pair_scores[a], -a)))
                assert all(legal[i, a] for a in choices)
                labels = cases[keys[i]]["outcomes"]
                outcomes = [[max(labels[opponent][absolute.BASELINE], *(labels[opponent][a] for a in PAIRS[j]))
                             for j in choices] + [max(labels[opponent][a] for a in np.flatnonzero(available[i]))]
                            for opponent in corpus.OPPONENTS]
                rows.append(dict(family=cases[keys[i]]["family"], outcomes=outcomes))
        assert len(rows) == len(keys)
        groups = {"all": rows, **{family: [r for r in rows if r["family"] == family] for family in transfer.FAMILIES}}
        reports[kind] = {group: {
            opponent: {mode: mean((row["outcomes"][k][j] + 1) / 2 for row in selected)
                       for j, mode in enumerate(MODES)}
            for k, opponent in enumerate(corpus.OPPONENTS)} for group, selected in groups.items()}
    return reports


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen opening pair coverage inputs differ from the request")
    states, descriptions, manifest = absolute.read(json.loads(horizon.SOURCE.read_bytes()))
    keys = sorted(states)
    folds = absolute.validation_folds(keys, manifest)
    pairwise_banks, _, matrices, prior_timing = horizon.pairwise.train(states, keys, descriptions, manifest)
    geometry, _, delta, available, far = matrices
    vectors, legal, target = pair_design(geometry, states, keys, available, delta)
    banks, timing = fit(vectors, legal, target, folds)
    reports = compare(keys, manifest, available, far, delta, vectors, legal, target, folds, banks, pairwise_banks, geometry)
    result = dict(assets=frozen, states=len(keys), modes=MODES, reports=reports,
                  timing=timing, independent_fit_timing=prior_timing, weights=banks["full"].tolist())
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    points = reports["seed"]["all"]["v18"]
    print(json.dumps({"objective": points["joint-pair"] - points["fixed-pair"], "points": points, "timing": timing}))


if __name__ == "__main__":
    main()
