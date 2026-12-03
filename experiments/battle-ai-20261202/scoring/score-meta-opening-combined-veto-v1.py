"""Learn when to keep the original route instead of applying the fixed combined order."""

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
fit = import_module("score-meta-opening-combined-fit-v1")
combined, sparse, transfer, absolute = fit.combined, fit.sparse, fit.transfer, fit.absolute
ASSETS = {**fit.ASSETS, "scorer": Path(__file__).resolve(), "fit_reader": fit.ASSETS["scorer"]}
OUTPUT = "meta-opening-combined-veto-index.json"
MODES = ("fixed-320", "combine-fixed-route", "learned-veto")


def train(rows, folds):
    examples = [(i, r["inputs"][r["direct"]], -r["delta"][:, r["direct"]])
                for i, r in enumerate(rows) if r["direct"]]
    owners, x, gain = map(np.asarray, zip(*examples, strict=True))
    penalty = np.eye(x.shape[1]) * 6
    penalty[0, 0] = 2
    selected = np.asarray(list(folds.values()))[:, owners]
    labels = [np.maximum(0, effect).mean(axis=1) for effect in (gain, -gain)]
    heads, timing = absolute.actor.fit.model.forecast.shortlist.fit([(x, selected, y, penalty) for y in labels], True)
    return dict(zip(folds, zip(*heads, strict=True), strict=True)), dict(
        timing, examples=len(examples), return_to_route_would_gain=int(sum(gain.mean(axis=1) > 0)),
        return_to_route_would_harm=int(sum(gain.mean(axis=1) < 0)))


def veto(features, weights):
    gain, harm = np.maximum(0, np.asarray(weights) @ features / absolute.VALUE_SCALE)
    return bool(gain - fit.HARM_COST * harm >= fit.MARGIN)


def summarize(cases):
    comparisons, overall = {}, {}
    for opponent in sparse.OPPONENTS:
        group = [c for c in cases if c["opponent"] == opponent]
        states = [s for c in group for s in c["states"]]
        comparisons[opponent] = dict(
            **absolute.audit.paired(group, MODES[2], MODES[1], MODES),
            improved=sum(r["outcomes"][2] > r["outcomes"][1] for r in states),
            regressed=sum(r["outcomes"][2] < r["outcomes"][1] for r in states))
        overall[opponent] = dict(points=absolute.points(group, MODES),
                                work={m: sum(r["work"][i] for r in states) for i, m in enumerate(MODES)})
    absolute.audit.adjust_holm(comparisons)
    return dict(overall=overall, comparisons=comparisons,
                vetoes=sum(s["veto"] for c in cases if c["opponent"] == "v18" for s in c["states"]))


def report(rows, bank, fold):
    results = {}
    for row in rows:
        seed, mixed, arena, family, side, direct = (row[k] for k in ("seed", "mixed", "arena", "family", "side", "direct"))
        cluster = combined.SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(family)
        override = bool(direct) and veto(row["inputs"][direct], bank[fold(row)])
        choices = (0, direct, 0 if override else direct)
        for opponent, truth in zip(sparse.OPPONENTS, row["targets"], strict=True):
            case = results.setdefault((mixed, arena, opponent), dict(
                seed=cluster, generation_seed=seed, mixed=mixed, roster=absolute.ROSTERS[mixed], family=family,
                deployment="approach" if row["far"] else "close", arena=arena, opponent=opponent, states=[]))
            case["states"].append(dict(side=side, outcomes=[int(truth[i]) for i in choices],
                                        work=[row["chosen"][i][1] for i in choices], veto=override))
    return summarize(list(results.values()))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen combined veto inputs differ from the request")
    rows = fit.read_states()
    splits = {key: sorted({r[key] for r in rows}) for key in ("seed", "family", "mixed")}
    folds = {"full": [True] * len(rows), **{f"{key}/{value}": [r[key] != value for r in rows]
             for key, groups in splits.items() for value in groups}}
    bank, timing = train(rows, folds)
    reports = {key: report(rows, bank, lambda row: f"{key}/{row[key]}") for key in splits}
    out = dict(assets=frozen, modes=MODES, reports=reports, timing=timing, weights=bank["full"])
    Path(OUTPUT).write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8")
    pts = reports["seed"]["overall"]
    print(json.dumps({"objective": pts["v18"]["points"]["learned-veto"] - pts["v18"]["points"]["combine-fixed-route"],
                      "points": {k: v["points"] for k, v in pts.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
