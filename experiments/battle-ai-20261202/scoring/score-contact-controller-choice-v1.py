"""Audit and learn a pre-forecast choice among frozen RTS contact controllers."""

import hashlib
import json
import os
import sys
from collections import defaultdict
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts"))
audit = import_module("score-contact-forecast-transfer-summary-v1")
shortlist = import_module("train_contact_shortlist")

RUNS = Path("D:/rts-vox-ml/runs")
SOURCES = {
    "native": ("rts-vox-slate-native-v1", "contact-slate-transfer-index.json"),
    "replication": ("rts-vox-slate-replication-v1", "contact-slate-replication-index.json"),
    "anchor": ("rts-vox-contact-slate-anchor-transfer-v1", "contact-slate-anchor-transfer-index.json"),
    "held": ("rts-vox-contact-near-tie-transfer-v1", "contact-near-tie-transfer-index.json"),
}
ASSETS = {
    "scorer": Path(__file__).resolve(),
    "audit": Path(audit.__file__).resolve(),
    "fit": Path(shortlist.__file__).resolve(),
    "solver": Path(shortlist.phase.__file__).resolve(),
    **{key: RUNS / run / "nodes/node_0" / file for key, (run, file) in SOURCES.items()},
}
OUTPUT = "contact-controller-choice-index.json"
POLICIES = ("ridge-slate", "fixed-three", "ordinary-three")
FAMILIES = ("open", "crossing", "ridge", "shield", "spider")
OPPONENTS = ("rules", "v18")
OBJECTIVES = ("mean-selector", "worst-opponent-selector")
MIN_GAIN = 0.05


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def load():
    seen = set()
    starts = []
    for source in SOURCES:
        index = ASSETS[source]
        data = json.loads(index.read_bytes())
        modes = tuple(data["policies"]) if source != "held" else tuple(data["overall"]["points"])
        slots = [modes.index(name) for name in POLICIES]
        cases = data["cases"]
        audit.normalize(cases, modes)
        seeds = defaultdict(dict)
        for case in cases:
            if source == "held" and digest(index.parent / case["table"]) != case["sha256"]:
                raise ValueError(f"Native table hash differs for {case['table']}")
            seeds[case["seed"]][case["opponent"]] = case
        if len(seeds) != 20 or seen.intersection(seeds):
            raise ValueError(f"Unexpected start count or duplicate starts in {source}")
        seen.update(seeds)
        for seed, pair in sorted(seeds.items()):
            if set(pair) != set(OPPONENTS):
                raise ValueError(f"Both opponents are required for start {seed}")
            first = pair[OPPONENTS[0]]
            points = []
            for opponent in OPPONENTS:
                rows = pair[opponent]["states"]
                if any(row["work"][slot][4] > 3 for row in rows for slot in slots):
                    raise ValueError(f"Branch budget exceeded for start {seed}")
                points.append([mean((row["outcomes"][slot] + 1) / 2 for row in rows) for slot in slots])
            starts.append(dict(source=source, seed=seed, family=first["family"], deployment=first["deployment"],
                               mixed=first["mixed"], cases=list(pair.values()), slots=slots, points=points))
    return starts


def oracle(start):
    rules, v18 = np.asarray(start["points"])
    rules_pick, v18_pick = int(rules.argmax()), int(v18.argmax())
    mean_pick = int(((rules + v18) / 2).argmax())
    return {
        "common-oracle": (mean_pick, mean_pick),
        "per-opponent-oracle": (rules_pick, v18_pick),
        "rules-leader-on-both": (rules_pick, rules_pick),
        "v18-leader-on-both": (v18_pick, v18_pick),
    }


def features(start):
    return [1, *[int(start["family"] == f) for f in FAMILIES],
            int(start["deployment"] == "approach"), int(start["mixed"])]


def fit(starts):
    source = np.asarray([start["source"] for start in starts])
    training = tuple(name for name in SOURCES if name != "held")
    masks = np.asarray([source != "held", *(~np.isin(source, ("held", name)) for name in training)])
    points = np.asarray([start["points"] for start in starts])
    averages = points.mean(axis=1)
    objectives = (averages, (averages + points.min(axis=1)) / 2)
    inputs = np.asarray([features(start) for start in starts], dtype=float)
    penalty = np.diag([2.0] + [4.0] * (inputs.shape[1] - 1))
    batches = [(inputs, masks, target[:, i] - target[:, 0], penalty)
               for target in objectives for i in range(1, len(POLICIES))]
    banks, timing = shortlist.fit(batches, True)
    weights = np.asarray(banks).reshape(len(OBJECTIVES), len(POLICIES) - 1, len(masks), inputs.shape[1])
    best_static = [int(averages[mask].mean(axis=0).argmax()) for mask in masks]
    return dict(zip(training, range(1, len(masks)), strict=True)), weights, best_static, timing


def model_choices(start, splits, weights, best_static):
    fold = splits.get(start["source"], 0)
    x = features(start)
    choices = {"best-static-from-fit": (best_static[fold],) * 2}
    for name, coefficients in zip(OBJECTIVES, weights, strict=True):
        prediction = coefficients[:, fold, :] @ x
        challenger = int(prediction.argmax())
        pick = challenger + 1 if prediction[challenger] >= MIN_GAIN * shortlist.phase.WEIGHT_SCALE else 0
        choices[name] = (pick, pick)
    return choices


def reconstruct(starts, choices):
    for start in starts:
        for case in start["cases"]:
            index = OPPONENTS.index(case["opponent"])
            slots = [start["slots"][pick[index]] for pick in choices[start["seed"]].values()]
            states = [dict(side=row["side"], outcomes=[row["outcomes"][slot] for slot in slots],
                           work=[row["work"][slot] for slot in slots]) for row in case["states"]]
            yield dict(case, states=states)


def compare(cases, candidate, reference, modes):
    results = audit.compare(cases, candidate, reference, modes)
    new, old = modes.index(candidate), modes.index(reference)
    deltas = defaultdict(list)
    for case in cases:
        deltas[case["seed"]].extend((row["outcomes"][new] - row["outcomes"][old]) / 2 for row in case["states"])
    starts = np.asarray([mean(deltas[seed]) for seed in sorted(deltas)])
    sample = np.random.default_rng(20261203).integers(len(starts), size=(4096, len(starts)))
    results["bootstrap_ci95"] = np.percentile(starts[sample].mean(axis=1), [2.5, 97.5]).tolist()
    return results


def summarize(starts, choices, *, slices=True):
    modes = tuple(choices[starts[0]["seed"]])
    cases = list(reconstruct(starts, choices))
    points = np.asarray([start["points"] for start in starts])
    crossed = ((points[:, 0, :, None] - points[:, 0, None, :]) *
               (points[:, 1, :, None] - points[:, 1, None, :]) < 0).any(axis=(1, 2))
    worst = {name: mean(min(start["points"][o][i] for o, i in enumerate(choices[start["seed"]][name]))
                        for start in starts) for name in modes}
    overall = {name: compare(cases, name, POLICIES[0], modes) for name in modes}
    if "best-static-from-fit" in modes:
        comparisons = {name: compare(cases, name, "best-static-from-fit", modes) for name in OBJECTIVES}
        audit.adjust_holm(comparisons)
    else:
        comparisons = {}
    strata = {}
    if slices:
        for field in ("family", "mixed", "deployment"):
            strata[field] = {
                str(key): summarize([s for s in starts if s[field] == key], choices, slices=False)
                for key in sorted({s[field] for s in starts})
            }
        strata["opponent"] = {
            opponent: {name: compare([c for c in cases if c["opponent"] == opponent], name, POLICIES[0], modes)
                       for name in modes}
            for opponent in OPPONENTS
        }
    return dict(starts=len(starts), crossed_ranks=int(crossed.sum()), worst_opponent_points=worst,
                overall=overall, against_best_static=comparisons, strata=strata)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen["assets"] != {key: digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen controller-choice assets differ from the request")
    mode = frozen["mode"]
    assert mode in ("audit", "fit")
    starts = load()
    choices = {s["seed"]: {**{name: (i, i) for i, name in enumerate(POLICIES)}, **oracle(s)} for s in starts}
    timing, weights, splits = None, None, None
    if mode == "fit":
        splits, weights, best_static, timing = fit(starts)
        for start in starts:
            choices[start["seed"]].update(model_choices(start, splits, weights, best_static))
        groups = {"cross-cohort": [s for s in starts if s["source"] != "held"]}
    else:
        groups = {"all": starts}
    groups.update({name: [s for s in starts if s["source"] == name] for name in SOURCES})
    reports = {name: summarize(group, choices) for name, group in groups.items()}
    result = dict(assets=frozen["assets"], mode=mode, reports=reports, timing=timing, folds=splits,
                  weights=None if weights is None else weights.tolist(),
                  choices={seed: {name: [POLICIES[i] for i in picks] for name, picks in selections.items()}
                           for seed, selections in choices.items()}, change_margin=MIN_GAIN)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    scored = "common-oracle" if mode == "audit" else OBJECTIVES[0]
    print(json.dumps({"objective": reports["held"]["overall"][scored]["points"][scored],
                      "held": {name: reports["held"]["overall"][name]["points"][name] for name in reports["held"]["overall"]},
                      "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
