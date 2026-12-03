"""Fit direct opening orders as paired advantages and share left/right evidence."""

import json
import os
import sys
from importlib import import_module
from itertools import combinations
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
absolute = import_module("score-meta-opening-counterfactual-fit-v1")
corpus, transfer = absolute.corpus, absolute.transfer
from train_battle_meta_candidates import CANDIDATE_SCALES

SOURCE = absolute.SOURCE
ASSETS = {"scorer": Path(__file__).resolve(), **{
    "absolute" if key == "scorer" else key: path for key, path in absolute.ASSETS.items()
}}
OUTPUT = "meta-opening-relative-fit-index.json"
MODELS = ("pairwise-geometry", "pairwise-shared", "pairwise-shared-robust")
MODES = ("v18", "fixed-distance", *MODELS, "paired-oracle", "no-loss-oracle")
LEFT, RIGHT = (corpus.ACTIONS.index(a) for a in ("left", "right"))
# The context slopes of both flank directions share one set of coefficients.
TYPES = (0, 1, 2, 3, 3, 4, 5, 6)


def shared_basis(states, keys, descriptors, base, geometry, available):
    context = np.asarray([[*(v / 127 for v in states[key][0]), 1.0] for key in keys])
    groups = np.eye(max(TYPES) + 1)[list(TYPES)]
    pooled = np.einsum("at,sc->satc", groups, context).reshape(len(keys), len(TYPES), -1)
    observed = np.asarray([[descriptors[(*key, i)] for i in range(len(TYPES))] for key in keys])
    real = np.clip(observed / CANDIDATE_SCALES, 0, 1)
    # A flank can be judged against the other direction only if both exist.
    peers = np.zeros_like(real)
    peer_delta = (real[:, LEFT] - real[:, RIGHT]) * (available[:, LEFT] & available[:, RIGHT])[:, None]
    peers[:, LEFT], peers[:, RIGHT] = peer_delta, -peer_delta
    lateral = np.zeros((*available.shape, 1))
    lateral[:, LEFT, 0], lateral[:, RIGHT, 0] = 1, -1
    return np.concatenate((pooled, geometry[:, :, base.shape[-1]:], peers, lateral), axis=2)


def pair_inputs(available):
    sample = [(s, a, b) for s, mask in enumerate(available)
              for a, b in combinations(np.flatnonzero(mask), 2)]
    owner, left, right = np.asarray(sample, dtype=int).T
    count = np.bincount(owner, minlength=len(available))
    return owner, left, right, 1 / count[owner]


def train(states, keys, descriptors, manifest):
    base, geometry, delta, target, available = absolute.fitting_inputs(states, keys, descriptors, manifest)
    shared = shared_basis(states, keys, descriptors, base, geometry, available)
    folds = absolute.validation_folds(keys, manifest)
    owners, left, right, mass = pair_inputs(available)
    w = np.asarray(list(folds.values()))[:, owners] * mass
    y = target[owners, :, left] - target[owners, :, right]
    batches = []
    for matrix, labels in ((geometry, y.mean(axis=1)), (shared, y.mean(axis=1)),
                           (shared, y[:, 0]), (shared, y[:, 1])):
        x = matrix[owners, left] - matrix[owners, right]
        batches.append((x, w, labels, np.eye(x.shape[1]) * 2.5))
    weights, timing = absolute.actor.fit.model.forecast.shortlist.fit(batches, True)
    banks = {key: tuple(np.asarray(head[i]) for head in weights) for i, key in enumerate(folds)}
    far = np.asarray([states[k][0][10] >= 64 for k in keys])
    static = absolute.static_policies(folds, delta, available, far)
    return banks, static, (geometry, shared, delta, available, far), dict(timing, orders=len(keys), pairs=len(owners))


def evaluate(keys, manifest, matrices, banks, static, fold):
    geometry, shared, delta, valid, far = matrices
    states_by_case = {}
    for i, key in enumerate(keys):
        state = manifest[key]
        name = fold(key, state)
        geometry_mean, shared_mean, rules, v18 = banks[name]
        fixed = static[name][int(far[i])]
        fixed = fixed if valid[i, fixed] else absolute.BASELINE
        ordinary = geometry[i] @ geometry_mean / absolute.VALUE_SCALE
        pooled = shared[i] @ shared_mean / absolute.VALUE_SCALE
        limits = shared[i] @ np.asarray([rules, v18]).T / absolute.VALUE_SCALE
        robust = np.min(limits - limits[absolute.BASELINE], axis=1)
        mean_delta = delta[i].mean(axis=0)
        safe = valid[i] & np.all(delta[i] >= 0, axis=0)
        best = int(np.argmax(np.where(valid[i], mean_delta, -np.inf)))
        no_loss = int(np.argmax(np.where(safe, mean_delta, -np.inf)))
        actions = (absolute.BASELINE, fixed, absolute.selected(ordinary, valid[i]), absolute.selected(pooled, valid[i]),
                   absolute.selected(robust, valid[i]), best, no_loss)
        seed, mixed, arena, side = key
        family, distance = state["family"], state["deployment"]
        cluster = corpus.SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(family)
        for opponent in corpus.OPPONENTS:
            identity = seed, mixed, arena, opponent
            record = states_by_case.setdefault(identity, dict(seed=cluster, generation_seed=seed, mixed=mixed,
                                                              arena=arena, roster=absolute.ROSTERS[mixed],
                                                              deployment=distance, family=family,
                                                              opponent=opponent, states=[]))
            y = state["outcomes"][opponent]
            record["states"].append(dict(side=side, outcomes=[y[action] for action in actions], actions=actions))
    return list(states_by_case.values())


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen pairwise opening fit inputs differ from the request")
    states, desc, manifest = absolute.read(json.loads(SOURCE.read_bytes()))
    keys = sorted(states)
    assert len(keys) == 120
    banks, static, matrices, timing = train(states, keys, desc, manifest)
    splits = {"seed": lambda key, _: f"seed/{key[0]}", "family": lambda _, state: f"family/{state['family']}",
              "roster": lambda key, _: f"roster/{absolute.ROSTERS[key[1]]}"}
    reports = {name: absolute.summarize(evaluate(keys, manifest, matrices, banks, static, fold), MODES, MODELS)
               for name, fold in splits.items()}
    result = dict(assets=frozen, modes=MODES, reports=reports, timing=timing, margin=absolute.MARGIN,
                  weights=[coef.tolist() for coef in banks["full"]])
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["groups"]["opponent"]["v18"]["pairwise-shared-robust"],
                      "points": {k: v["groups"]["opponent"] for k, v in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
