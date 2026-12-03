"""Test learned direct role changes against a staged RTS fallback."""

import json
import os
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
roles = import_module("score-meta-opening-role-variants-v1")
sparse, transfer, absolute = roles.sparse, roles.transfer, roles.absolute
OPPONENTS, FACTORS = roles.OPPONENTS, roles.FACTORS
ASSETS = {**roles.ASSETS, "scorer": Path(__file__).resolve(), "role_reader": roles.ASSETS["scorer"],
          "role_labels": roles.LABELS}
OUTPUT = "meta-opening-role-direct-index.json"
CONTROL = "fixed-160-400"
MODES = ("fixed-320", CONTROL, "geometry-direct", "learned-direct")
MARGIN = 0.05


def train(rows):
    examples = [(i, vector, (row["raw_v18"][kind] - row["outcomes"][CONTROL][0]) / 2, 1 / len(row["features"]))
                for i, row in enumerate(rows) for kind, vector in row["features"].items()]
    owners, x, target, mass = map(np.asarray, zip(*examples, strict=True))
    folds = ["full", *roles.direction.TRAIN]
    weights = np.asarray([[key != r["seed"] for r in rows] for key in folds])[:, owners] * mass
    regularization = np.eye(x.shape[1]) * 6
    regularization[0, 0] = 4
    solver = absolute.actor.fit.model.forecast.shortlist
    banks, timing = solver.fit([(x, weights, target, regularization)], True)
    return dict(zip(folds, banks[0], strict=True)), dict(timing, examples=len(examples))


def pick(row, weights):
    scores = {kind: float(vector @ np.asarray(weights) / absolute.VALUE_SCALE)
              for kind, vector in row["features"].items()}
    best = min(scores, key=lambda a: (-scores[a], a), default=CONTROL)
    learned = best if scores.get(best, 0) >= MARGIN else CONTROL
    geometry = roles.pick(row, weights)[-3]
    heuristic = geometry if geometry in FACTORS else CONTROL
    return ("fixed-320", CONTROL, heuristic, learned)


def complete(job, controls, contexts):
    rows = job["rows"]
    seed, mixed = rows[0]["seed"], rows[0]["roster"] == absolute.ROSTERS[True]
    artifacts, counts = [], Counter()
    for i, opp in enumerate(OPPONENTS):
        requests = {}
        for r in rows:
            known = {mode: r["raw_v18"][mode] for mode in FACTORS if mode in r["raw_v18"]} if i == 0 else {
                name: r["outcomes"][name][i] for name, a in r["options"].items() if r["decisions"][name][0] == a}
            values = {}
            other = r["key"][0], "Allied" if r["key"][1] == "Enemy" else "Enemy"
            for mode in sorted(set(r["choices"])):
                if mode in MODES[:2]:
                    values[mode] = r["outcomes"][mode][i]
                elif mode in known:
                    values[mode] = known[mode]
                    counts[f"{opp}/prior"] += 1
                elif opp == OPPONENTS[-1] and contexts[seed, r["roster"], *other][10] < roles.paired.fresh.PRESSURE_DISTANCE:
                    values[mode] = r["direct"]["salvo"][mode]
                    counts[f"{opp}/same-policy"] += 1
                else:
                    requests.setdefault(tuple(r["key"]), set()).add(r["options"][mode])
                    counts[f"{opp}/simulated"] += 1
            r["direct"][opp] = values
        if not requests:
            continue
        name = f"role-direct-{opp}"
        plan = sparse.plan(Path(f"{name}-{seed}-{absolute.ROSTERS[mixed]}.tsv"), requests)
        measured, info = sparse.execute(seed, mixed, controls, name,
                                        ("--meta-combined-orders", *roles.FLAGS, "--meta-action-table",
                                         "--meta-order-plan-partial", f"--meta-order-plan={plan}"),
                                        opp, worker=roles.WORKER, action_count=roles.COUNT)
        assert measured.keys() == {(*key, a) for key, actions in requests.items() for a in actions}
        artifacts.extend((dict(table=plan.name, sha256=transfer.digest(plan)), info))
        for r in rows:
            for mode in sorted(set(r["choices"]) - r["direct"][opp].keys()):
                record = measured[*r["key"], r["options"][mode]]
                assert json.loads(record["features"]) == r["context"]
                r["direct"][opp][mode] = int(record["win"])
    return artifacts, counts


def summarize(rows, opponents):
    cases, totals, choices, changes, headroom = [], Counter(), Counter(), Counter(), Counter()
    for row in rows:
        for mode, choice in zip(MODES, row["choices"], strict=True):
            choices[f"{mode}/{choice}"] += 1
            totals[mode] += row["forecast_ticks"].get(choice, 0) if choice in MODES[:2] else 0
        for opp in opponents:
            points = [row["direct"][opp][mode] for mode in row["choices"]]
            changes[f"{opp}/{(points[-1] > points[1]) - (points[-1] < points[1]):+d}"] += 1
            cases.append(dict(seed=row["seed"], family=row["family"], opponent=opp, states=[dict(outcomes=points)]))
        ceiling = max(row["outcomes"][CONTROL][0], *(row["raw_v18"].values() or (-1,)))
        headroom["v18_points_gain_twice"] += ceiling - row["outcomes"][CONTROL][0]
        headroom["v18_starts"] += ceiling > row["outcomes"][CONTROL][0]
    groups = {field: {key: absolute.points(group, MODES) for key, group in absolute.audit.grouped(cases, (field,)).items()}
              for field in ("family", "opponent")}
    comparisons = {key: {control: absolute.audit.paired(group, "learned-direct", control, MODES) for control in MODES[:-1]}
                   for key, group in [("pooled", cases), *absolute.audit.grouped(cases, ("family",)).items()]}
    return dict(groups=groups, comparison=comparisons, forecast_ticks=dict(totals), selected=dict(choices),
                changed_outcomes=dict(changes), raw_v18_ceiling=dict(headroom), points=absolute.points(cases, MODES))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(p) for key, p in ASSETS.items()}:
        raise ValueError("Frozen direct role inputs differ from the request")
    data = json.loads(roles.LABELS.read_bytes())
    assert data["assets"] == {key: transfer.digest(p) for key, p in roles.ASSETS.items()}
    jobs = data["jobs"]
    samples = [r for job in jobs for r in job["rows"]]
    for r in samples:
        r["features"] = roles.inputs(r)
        r["direct"] = {}
    training = [r for r in samples if r["seed"] in roles.direction.TRAIN]
    held = [r for r in samples if r["seed"] in roles.direction.HOLDOUT]
    assert len(training) == len(held) == 60
    weights, timing = train(training)
    for r in training:
        r["choices"] = pick(r, weights[r["seed"]])
        r["direct"]["v18"] = {mode: r["outcomes"][mode][0] if mode in MODES[:2] else r["raw_v18"][mode]
                              for mode in r["choices"]}
    for r in held:
        r["choices"] = pick(r, weights["full"])
    source, _ = roles.source_groups()
    contexts = {(row["seed"], row["roster"], *key): value for job in source for row in job[:1]
                for key, value in row["opponent_contexts"].items()}
    controls = roles.paired.create_controls(roles.COUNT)
    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(lambda job: complete(job, controls, contexts),
                                (job for job in jobs if job["rows"][0]["seed"] in roles.direction.HOLDOUT)))
    artifacts = [a for tables, _ in results for a in tables]
    counts = Counter()
    for _, values in results:
        counts.update(values)
    result = summarize(held, OPPONENTS)
    output = dict(assets=frozen, training_v18=summarize(training, ("v18",)), transfer=result, timing=timing,
                  weights=weights["full"], tables=artifacts, coverage=dict(counts),
                  cpu_seconds=sum(t.get("cpu_seconds", 0) for t in artifacts))
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=result["comparison"]["pooled"][CONTROL]["delta_points"],
                          matches=result["comparison"]["pooled"], points=result["points"], timing=timing)), flush=True)


if __name__ == "__main__":
    main()
