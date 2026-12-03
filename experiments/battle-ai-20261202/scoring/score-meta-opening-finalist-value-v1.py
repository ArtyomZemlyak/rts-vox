"""Learn to choose an RTS opening from the fixed pair at the same forecast budget."""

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
labels = import_module("score-meta-opening-finalist-labels-v1")
sparse = labels.sparse
absolute, transfer, fresh = sparse.absolute, sparse.transfer, sparse.fresh
SOURCE = sparse.fresh.LAB / "runs/rts-vox-meta-finalist-labels-v1/nodes/node_0" / labels.OUTPUT
ASSETS = {**labels.ASSETS, "scorer": Path(__file__).resolve(), "label_reader": labels.ASSETS["scorer"],
          "completed_labels": SOURCE}
OUTPUT = "meta-opening-finalist-value-index.json"
INDICES = (2, 3)
MODES = ("scalar-320", "scalar-160", "learned-320", "learned-160", "oracle")
BASELINE = sparse.absolute.BASELINE
REPLACE_MARGIN = 0.075


def frame_vector(frame, cap):
    elapsed, _, own_alive, opp_alive, own_armed, opp_armed, own_damage, opp_damage, score = frame
    return np.asarray([elapsed / cap, own_alive / 8, opp_alive / 8, own_armed / 8, opp_armed / 8,
                       own_damage, opp_damage, np.clip(score / 600, -1, 1)])


def features(context, descriptors, traces, index):
    state = np.asarray(context) / 127
    limits = fresh.horizon.HORIZONS[:index + 1]
    root = [frame_vector(frame, horizon) for frame, horizon in zip(traces[BASELINE], limits)]
    result = {}
    for action, series in traces.items():
        if fresh.extension.resolved(series[index]) is not None:
            continue
        own = [frame_vector(frame, horizon) for frame, horizon in zip(series, limits)]
        change = [a - b for a, b in zip(own, root, strict=True)]
        descriptor = np.clip(np.asarray(descriptors[action]) / fresh.horizon.pairwise.CANDIDATE_SCALES, 0, 1)
        kind = np.eye(len(sparse.corpus.ACTIONS))[action]
        result[action] = np.concatenate(([1], kind, state, descriptor, *own, *change))
    return result


def read_states():
    expanded = json.loads(SOURCE.read_bytes())
    old = {(d["seed"], d["mixed"]): d for d in json.loads(labels.SOURCE.read_bytes())["jobs"]}
    examples = []
    for job in expanded["jobs"]:
        seed, mixed = job["seed"], job["mixed"]
        known = old[seed, mixed]
        previews, descriptors = (labels.recorded(known, kind) for kind in ("preview", "features"))
        inherited = {opp: {(c["arena"], s["side"]): s for c in known["cases"] if c["opponent"] == opp
                           for s in c["states"]} for opp in sparse.OPPONENTS}
        for state in job["states"]:
            arena, side, actions = (state[k] for k in ("arena", "side", "actions"))
            deployment, family, _ = transfer.ARENA.fullmatch(arena).groups()
            trace = {a: json.loads(previews[arena, side, a]["phase_trace"]) for a in actions}
            context = json.loads(previews[arena, side, BASELINE]["features"])
            geometry = {a: json.loads(descriptors[arena, side, a]["candidate_features"]) for a in actions}
            actual = {opp: dict(zip(actions, state["outcomes"][opp], strict=True)) for opp in sparse.OPPONENTS}
            fixed = tuple(state["candidates"][0])
            best, work = fresh.horizon.choose(trace[BASELINE], fixed, trace, fresh.LATE)
            for opponent, truth in actual.items():
                control = inherited[opponent][arena, side]
                assert (best, work) == (control["actions"][1], control["work"][1])
                assert truth[best] == control["outcomes"][1]
            examples.append(dict(seed=seed, mixed=mixed, arena=arena, side=side, family=family,
                                 deployment="approach" if deployment == "approach" else "close",
                                 fixed=fixed, traces=trace, actual=actual,
                                 features={i: features(context, geometry, trace, i) for i in INDICES}))
    assert len(examples) == 240
    return examples


def samples(examples, index):
    for owner, row in enumerate(examples):
        x = row["features"][index]
        y = row["actual"]["v18"]
        if x:
            for a, inputs in x.items():
                yield owner, inputs, y[a] / 2, 0.5 / len(x)
        pairs = tuple(combinations(sorted(x), 2))
        for a, b in pairs:
            yield owner, x[a] - x[b], (y[a] - y[b]) / 2, 0.5 / len(pairs)


def fit(examples, folds):
    batches = []
    counts = {}
    selected = np.asarray(list(folds.values()))
    for index in INDICES:
        rows = list(samples(examples, index))
        owners, features, values, mass = zip(*rows, strict=True)
        x = np.asarray(features)
        penalty = np.eye(x.shape[1]) * 4
        penalty[0, 0] = 2
        batches.append((x, selected[:, owners] * mass, np.asarray(values), penalty))
        counts[str(index)] = len(rows)
    weights, timing = absolute.actor.fit.model.forecast.shortlist.fit(batches, True)
    return dict(zip(folds, zip(*weights, strict=True), strict=True)), dict(timing, examples=counts)


def choose(row, index, weights, incumbent):
    traces, candidates = row["traces"], (BASELINE, *row["fixed"])
    known = {a: fresh.extension.resolved(traces[a][index]) for a in candidates}
    winners = [a for a in candidates if known[a] == 1]
    if winners:
        return incumbent if incumbent in winners else min(winners)
    scale = absolute.VALUE_SCALE
    values = {a: known[a] / 2 if known[a] is not None
              else float(np.clip(row["features"][index][a] @ weights / scale, -0.5, 0.5)) for a in candidates}
    candidate = min(candidates, key=lambda a: (-values[a], a != incumbent, a))
    return candidate if values[candidate] - values[incumbent] >= REPLACE_MARGIN else incumbent


def report(examples, weights, fold):
    cases, work = {}, dict.fromkeys(MODES[:-1], 0)
    for row in examples:
        upcoming = row["traces"]
        scalar = {i: fresh.horizon.choose(upcoming[BASELINE], row["fixed"], upcoming, i) for i in INDICES}
        model = {i: choose(row, i, w, scalar[i][0]) for i, w in zip(INDICES, weights[fold(row)], strict=True)}
        actions = [scalar[3][0], scalar[2][0], model[3], model[2]]
        for name, i in zip(work, (3, 2, 3, 2), strict=True):
            work[name] += scalar[i][1]
        seed, mixed, arena, family, side = (row[k] for k in ("seed", "mixed", "arena", "family", "side"))
        cluster = sparse.SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(family)
        for opp, y in row["actual"].items():
            case = cases.setdefault((mixed, arena, opp), dict(
                seed=cluster, generation_seed=seed, mixed=mixed, arena=arena, roster=absolute.ROSTERS[mixed],
                deployment=row["deployment"], family=family, opponent=opp, states=[]))
            oracle = max((BASELINE, *row["fixed"]), key=lambda a: (y[a], a == actions[0]))
            chosen = [*actions, oracle]
            case["states"].append(dict(side=side, actions=chosen, outcomes=[y[a] for a in chosen]))
    case_list = list(cases.values())
    summary = {}
    for opp in sparse.OPPONENTS:
        group = [c for c in case_list if c["opponent"] == opp]
        stats = {f"{arm}/{reference}": absolute.audit.paired(group, arm, reference, MODES)
                 for arm, reference in (("learned-320", "scalar-320"), ("learned-160", "scalar-160"),
                                        ("learned-160", "scalar-320"))}
        absolute.audit.adjust_holm(stats)
        points = {name: {key: absolute.points(rows, MODES) for key, rows in absolute.audit.grouped(group, fields).items()}
                  for name, fields in (("overall", ("opponent",)), ("family", ("family",)),
                                       ("deployment", ("deployment",)), ("roster", ("roster",)))}
        changed = {}
        states = [r for case in group for r in case["states"]]
        for new, old in ((2, 0), (3, 1), (3, 0)):
            changed[f"{MODES[new]}/{MODES[old]}"] = {
                "improved": sum(r["outcomes"][new] > r["outcomes"][old] for r in states),
                "regressed": sum(r["outcomes"][new] < r["outcomes"][old] for r in states),
                "decisions": sum(r["actions"][new] != r["actions"][old] for r in states)}
        summary[opp] = dict(points=points, comparison=stats, changed=changed)
    return dict(report=summary, work=work)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen opening finalist value inputs differ from the request")
    examples = read_states()
    splits = {key: sorted({r[key] for r in examples}) for key in ("seed", "family", "mixed")}
    folds = {"full": [True] * len(examples), **{f"{key}/{value}": [r[key] != value for r in examples]
             for key, groups in splits.items() for value in groups}}
    weights, timing = fit(examples, folds)
    reports = {key: report(examples, weights, lambda row: f"{key}/{row[key]}") for key in splits}
    result = dict(assets=frozen, modes=MODES, reports=reports, timing=timing, margin=REPLACE_MARGIN,
                  weights=weights["full"])
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    pts = reports["seed"]["report"]["v18"]["points"]["overall"]["v18"]
    print(json.dumps({"objective": pts["learned-320"] - pts["scalar-320"],
                      "point_groups": {key: {opp: r["points"]["overall"][opp] for opp, r in split["report"].items()}
                                       for key, split in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
