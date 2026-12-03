"""Compare single-flank release policies on previously unused RTS map generations."""

import json
import os
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
release = import_module("score-meta-reactive-flanks-v1")
paired, sparse, transfer, absolute = release.paired, release.sparse, release.transfer, release.absolute
fresh = paired.fresh
ASSETS = {**release.assets("transfer"), "scorer": Path(__file__).resolve(), "release_reader": release.ASSETS["scorer"]}
SEEDS = tuple(range(20264771, 20264777))
MODES = (*fresh.MODES, *release.MODES[2:])
OUTPUT = "meta-reactive-flanks-fresh-index.json"
STATIC = "clear-lane"
LEARNED = "learned-release"


def nominate(descriptions, ranks, weights):
    previous, learned = weights
    context, controls = fresh.nominees(descriptions, ranks, previous)
    result = {}
    for key, base in controls.items():
        geometry = {a: json.loads(descriptions[(*key, a)]["candidate_features"])
                    for a in range(release.STUDY.action_count)}
        release.check_geometry(geometry)
        options, static = release.variants(dict(pairs=base), geometry)
        features = release.inputs(context[key], options, geometry)
        prediction = {i: x @ learned / absolute.VALUE_SCALE for i, x in features.items()}
        picked = release.fit.cautious(prediction, release.fit.MARGIN)
        result[key] = (*base, *(options[i] for i in static), options[picked])
    return context, result


def summarize(jobs):
    cases = [case for job in jobs for case in job["cases"]]
    groups = {name: {key: absolute.points(group, MODES)
                     for key, group in absolute.audit.grouped(cases, fields).items()}
              for name, fields in (("opponent", ("opponent",)), ("family", ("opponent", "family")),
                                   ("deployment", ("opponent", "deployment")), ("roster", ("opponent", "roster")))}
    results = {}
    for name in ("pooled", *release.OPPONENTS):
        group = [c for c in cases if name == "pooled" or c["opponent"] == name]
        states = [s for c in group for s in c["states"]]
        results[name] = {}
        for action, reference in ((STATIC, "combine-fixed-route"), (LEARNED, "combine-fixed-route"), (LEARNED, STATIC)):
            a, b = MODES.index(action), MODES.index(reference)
            results[name][f"{action}/{reference}"] = dict(
                **absolute.audit.paired(group, action, reference, MODES), bouts=len(states),
                improved=sum(s["outcomes"][a] > s["outcomes"][b] for s in states),
                regressed=sum(s["outcomes"][a] < s["outcomes"][b] for s in states),
                different_actions=sum(s["actions"][a] != s["actions"][b] for s in states),
                work={mode: sum(s["work"][i] for s in states) for i, mode in enumerate(MODES)})
    return dict(groups=groups, comparison=results)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen fresh release inputs differ from the request")
    assert set(SEEDS).isdisjoint((*release.TRAIN, *release.HOLDOUT, *sparse.fresh.SEEDS, *sparse.corpus.SEEDS))
    model = json.loads(release.MODEL.read_bytes())
    assert model["margin"] == release.fit.MARGIN and model["assets"]["labels"] == frozen["labels"]
    _, previous = fresh.held.controls()
    ranks, _ = sparse.pair.frozen_controls()
    weights = (previous[-1], np.asarray(model["weights"]))
    paths = paired.create_controls(release.STUDY.action_count)
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = list(pool.map(lambda job: fresh.measure(*job, paths, ranks, weights, partial_worker=release.WORKER,
                            action_flags=release.STUDY.flags, action_count=release.STUDY.action_count, nominate=nominate),
                            [(seed, mixed) for seed in SEEDS for mixed in (False, True)]))
    summary = summarize(jobs)
    primary = summary["comparison"]["pooled"][f"{STATIC}/combine-fixed-route"]
    assert primary["bouts"] == 40 * len(SEEDS) * len(release.OPPONENTS)
    assert summary["groups"]["opponent"]["v18"]["v18"] == 0.5
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, seeds=SEEDS, modes=MODES, jobs=jobs, summary=summary),
                                       indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=primary["delta_points"], points=summary["groups"]["opponent"],
                          primary=primary)), flush=True)


if __name__ == "__main__":
    main()
