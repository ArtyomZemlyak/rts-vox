"""Measure and learn which of two RTS flank directions to forecast."""

import json
import os
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
release = import_module("score-meta-reactive-flanks-v1")
paired, fresh, fit, transfer, absolute = release.paired, release.paired.fresh, release.fit, release.transfer, release.absolute
LAB = paired.LAB
TRAIN_ARCHIVE = paired.SOURCE
HELD_ARCHIVE = LAB / "runs/rts-vox-meta-reactive-flanks-fresh-v1/nodes/node_0/meta-reactive-flanks-fresh-index.json"
AUXILIARY = (release.SOURCE, LAB / "runs/rts-vox-meta-reactive-flanks-transfer-v1/nodes/node_0" / release.OUTPUT["transfer"])
SOURCE = LAB / "runs/rts-vox-meta-directional-flanks-v1/nodes/node_0/meta-directional-flanks-index.json"
MODEL = LAB / "runs/rts-vox-meta-directional-flanks-fit-v1/nodes/node_0/meta-directional-flanks-fit-index.json"
OUTPUT = {"labels": SOURCE.name, "fit": MODEL.name, "transfer": "meta-directional-flanks-transfer-index.json"}
TRAIN = fresh.SEEDS
HOLDOUT = tuple(range(20264771, 20264777))
FRESH = tuple(range(20264781, 20264787))
ARRIVAL = release.PARENTS
LOADED = release.LOADED
ROUTES = (*ARRIVAL, *LOADED)
MODES = ("fixed-320", "combine-fixed-route", "left-loaded", "right-loaded", "geometry-loaded", "both-directions",
         "learned-direction")
OPPONENTS = release.OPPONENTS
ASSETS = {**release.ASSETS, "scorer": Path(__file__).resolve(), "release_reader": release.ASSETS["scorer"],
          "train_base": TRAIN_ARCHIVE, "held_base": HELD_ARCHIVE, "train_flank_labels": AUXILIARY[0],
          "held_flank_labels": AUXILIARY[1]}


def variants(state, geo):
    fixed = tuple(state["pairs"][1])
    pairs = [fixed]
    incumbent = next((a for a in fixed if a in ARRIVAL), None)
    if incumbent is None:
        return pairs, [0, 0, 0, 0]
    anchor, = set(fixed) - {incumbent}
    for action in ROUTES:
        new = tuple(sorted((anchor, action)))
        if action != anchor and geo[action][0] and new not in pairs:
            pairs.append(new)
    available = [a for a in LOADED if geo[a][0]]
    best = min(available, key=lambda a: (-geo[a][4], geo[a][3], geo[a][2], release.REPLACES[a] != incumbent, a), default=None)
    both = tuple(available)
    if len(both) == 2:
        pairs.append(both)
    options = {pair: i for i, pair in enumerate(pairs)}
    fixed_options = [options.get(tuple(sorted((anchor, a))), 0) if a is not None else 0 for a in (*LOADED, best)]
    fixed_options.append(options.get(both, 0))
    return pairs, fixed_options


def inputs(context, pairs, geometry):
    state = np.asarray(context) / 127
    scale = release.sparse.fresh.horizon.pairwise.CANDIDATE_SCALES
    descriptions = {a: np.clip(v / scale, 0, 1) for a, v in geometry.items()}
    original = next((a for a in pairs[0] if a in ARRIVAL), None)
    if original is None:
        return {}
    reference = descriptions[original]
    window = state[[8, 9, 10, 18, 19, 20, 21]]
    result = {}
    for i, pair in enumerate(pairs[1:], 1):
        routes = [a for a in pair if a in ROUTES]
        current = np.mean([descriptions[a] for a in routes], axis=0)
        delta = current - reference
        release_fraction = mean(a in LOADED for a in routes)
        same = float(any(release.REPLACES.get(a, a) == original for a in routes))
        result[i] = np.concatenate(([1, same, release_fraction, len(routes) - 1], state, current, delta,
                                    np.outer(window, delta[2:5]).ravel(), window * release_fraction))
    return result


STUDY = paired.OpeningStudy(release.WORKER, release.STUDY.flags, release.STUDY.new_actions, variants, inputs,
                           release.check_geometry)


def assets(phase):
    if phase == "labels":
        return ASSETS
    if phase == "fit":
        return {**ASSETS, "direction_labels": SOURCE}
    return {**ASSETS, "direction_labels": SOURCE, "direction_model": MODEL}


def summarize(jobs, model):
    summary = paired.summarize(jobs, model=model, modes=MODES, new_actions=ROUTES)
    modes = MODES if model else MODES[:-1]
    cases = []
    for job in jobs:
        for state in job["states"]:
            selected = (*state["fixed"], state["learned"]) if model else state["fixed"]
            for opponent, truth in state["outcomes"].items():
                outcomes = [state["old_outcomes"][opponent][1], truth[0], *(truth[i] for i in selected)]
                cases.append(dict(seed=job["seed"], opponent=opponent, states=[dict(outcomes=outcomes)]))
    candidate = MODES[-1] if model else "geometry-loaded"
    references = ("fixed-320", "combine-fixed-route")
    if model:
        references += ("geometry-loaded", "both-directions")
    summary["strong_controls"] = {}
    for key in ("pooled", *OPPONENTS):
        rows = [case for case in cases if key == "pooled" or case["opponent"] == key]
        summary["strong_controls"][key] = {reference: absolute.audit.paired(rows, candidate, reference, modes)
                                           for reference in references}
    return summary


def collect(source, seeds, weights=None, auxiliary=None):
    data = json.loads(source.read_bytes())
    originals = [job for job in data["jobs"] if job["seed"] in seeds]
    extra = {} if auxiliary is None else {(job["seed"], job["mixed"]): (job, path.parent) for path in auxiliary
                                          for job in json.loads(path.read_bytes())["jobs"]}
    controls = paired.create_controls(STUDY.action_count)
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = list(pool.map(lambda job: paired.collect(job, controls, weights, study=STUDY, archive_root=source.parent,
                             auxiliary=extra.get((job["seed"], job["mixed"]))), originals))
    assert sum(len(job["states"]) for job in jobs) == 40 * len(seeds)
    summary = summarize(jobs, weights is not None)
    if weights is None:
        score = mean(summary["ceiling"][opp] - summary["groups"]["opponent"][opp]["combine-fixed-route"] for opp in OPPONENTS)
    else:
        score = summary["strong_controls"]["pooled"]["fixed-320"]["delta_points"]
    return dict(seeds=seeds, modes=MODES if weights is not None else MODES[:-1], jobs=jobs, summary=summary), score


def train():
    labels = json.loads(SOURCE.read_bytes())
    assert set(labels["seeds"]) == set(TRAIN)
    jobs = labels["jobs"]
    rows = []
    for job in jobs:
        for info in job["tables"].values():
            assert transfer.digest(SOURCE.parent / info["table"]) == info["sha256"]
        for state in job["states"]:
            geometry = {int(key): v for key, v in state["geometry"].items()}
            truth = np.asarray([state["outcomes"][opp] for opp in OPPONENTS])
            rows.append(dict(seed=job["seed"], mixed=job["mixed"], family=state["family"],
                             inputs=inputs(state["context"], state["pairs"], geometry), delta=(truth - truth[:, :1]) / 2))
    assert len(rows) == 40 * len(TRAIN)
    splits = {key: sorted({r[key] for r in rows}) for key in ("seed", "family", "mixed")}
    folds = {"full": [True] * len(rows), **{f"{key}/{value}": [r[key] != value for r in rows]
             for key, groups in splits.items() for value in groups}}
    weights, timing = fit.fit(rows, folds)
    reports = {}
    for split in splits:
        decisions = iter(fit.cautious({i: x @ weights[f"{split}/{r[split]}"][1] / absolute.VALUE_SCALE
                                       for i, x in r["inputs"].items()}, fit.MARGIN) for r in rows)
        decided = [dict(job, states=[dict(state, learned=next(decisions)) for state in job["states"]]) for job in jobs]
        reports[split] = summarize(decided, True)
    score = reports["seed"]["strong_controls"]["pooled"]["fixed-320"]["delta_points"]
    return dict(weights=weights["full"][1], margin=fit.MARGIN, reports=reports, timing=timing, modes=MODES), score


def main():
    phase = sys.argv[2]
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in assets(phase).items()}:
        raise ValueError("Frozen flank-direction inputs differ from the request")
    assert set(TRAIN).isdisjoint(HOLDOUT) and set(FRESH).isdisjoint((*TRAIN, *HOLDOUT))
    if phase == "labels":
        result, score = collect(TRAIN_ARCHIVE, TRAIN, auxiliary=AUXILIARY)
    elif phase == "fit":
        result, score = train()
    else:
        assert phase == "transfer"
        model = json.loads(MODEL.read_bytes())
        assert model["margin"] == fit.MARGIN and model["assets"]["direction_labels"] == frozen["direction_labels"]
        result, score = collect(HELD_ARCHIVE, HOLDOUT, np.asarray(model["weights"]))
    Path(OUTPUT[phase]).write_text(json.dumps(dict(assets=frozen, **result), indent=2) + "\n", encoding="utf-8")
    summary = result["reports"]["seed"] if phase == "fit" else result["summary"]
    print(json.dumps(dict(objective=score, points=summary["groups"]["opponent"], actions=summary["paired_action_counts"],
                          matched=summary["strong_controls"]["pooled"], timing=result.get("timing"))), flush=True)


if __name__ == "__main__":
    main()
