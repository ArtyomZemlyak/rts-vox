"""Locate late decision changes in matched Ridge and Open game forecasts."""

import json
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
actors = import_module("score-meta-opening-actor-value-v1")
baseline, direction, sparse, transfer = actors.baseline, actors.direction, actors.sparse, actors.transfer
absolute, gate = actors.absolute, actors.horizon.extension
ROOT, OPPONENTS = actors.ROOT, actors.OPPONENTS
OUTPUT = "meta-opening-ridge-horizon-index.json"
ASSETS = {**actors.ASSETS, "scorer": Path(__file__).resolve(), "actor_reader": actors.ASSETS["scorer"]}
FAMILIES = ("ridge", "open")
CHECKPOINTS = (40, 80, 160, 320, 400, 480, 640)
MODES = ("fixed-320", "staged-160-400", "fixed-480", "fixed-640")


def select(traces, candidates, i):
    root = {"trace": traces[ROOT]}
    passing = [a for a in candidates if gate.late_gate(root, {"trace": traces[a]}, i)]
    return min(passing, key=lambda a: (-(gate.resolved(traces[a][i]) == 1),
                                      -gate.margin(root, {"trace": traces[a]}, i), a), default=ROOT)


def evaluate(row):
    traces = row["long_traces"]
    _, *candidates = row["fixed"]
    stage, confirm, later, late = (CHECKPOINTS.index(i) for i in (160, 400, 480, 640))
    best = min(candidates, key=lambda a: (-(gate.resolved(traces[a][stage]) == 1),
                                        -gate.margin({"trace": traces[ROOT]}, {"trace": traces[a]}, stage), a))
    choices = (row["incumbent"], select(traces, (best,), confirm), select(traces, candidates, later),
               select(traces, candidates, late))
    assert choices[0] == select(traces, candidates, baseline.LATE)
    work = (row["work"], traces[ROOT][confirm][0] + traces[best][confirm][0]
            + sum(traces[a][stage][0] for a in candidates if a != best),
            *(sum(traces[a][i][0] for a in row["fixed"]) for i in (later, late)))
    assert work[1] <= 960
    regret = max(row["points"][a].mean() for a in row["fixed"]) - row["points"][choices[0]].mean()
    best_actual = [a for a in row["fixed"]
                   if row["points"][a].mean() > row["points"][choices[0]].mean() + 1e-12]
    return dict(seed=row["seed"], family=row["family"], roster=row["roster"], arena=row["key"][0], side=row["key"][1],
                decisions=choices, work=work, regret=float(regret), best_actual=best_actual,
                better_orders_passing={str(t): [a for a in best_actual if a != ROOT and
                                                gate.late_gate({"trace": traces[ROOT]}, {"trace": traces[a]}, i)]
                                       for i, t in enumerate(CHECKPOINTS) if t >= 320},
                points={opp: [int(2 * row["points"][a][i] - 1) for a in choices] for i, opp in enumerate(OPPONENTS)},
                full_traces=traces)


def measure(group, controls):
    seed, mixed = group[0]["seed"], group[0]["mixed"]
    requests = {row["key"]: row["fixed"] for row in group}
    name = "ridge-horizon"
    plan = sparse.plan(Path(f"{name}-{seed}-{absolute.ROSTERS[mixed]}.tsv"), requests)
    checkpoints = ",".join(map(str, CHECKPOINTS))
    measured, info = sparse.execute(seed, mixed, controls, name,
                                    ("--meta-combined-orders", *direction.STUDY.flags, "--meta-action-table",
                                     f"--meta-order-plan={plan}", "--meta-order-plan-partial", "--meta-order-preview",
                                     f"--meta-order-checkpoints={checkpoints}"),
                                    worker=actors.WORKER, action_count=direction.STUDY.action_count)
    assert measured.keys() == {(*key, a) for key, actions in requests.items() for a in actions}
    for row in group:
        traces = {}
        for a in row["fixed"]:
            native = measured[(*row["key"], a)]
            assert json.loads(native["features"]) == row["original"]["context"]
            trace = json.loads(native["phase_trace"])
            assert trace[:baseline.LATE + 1] == row["traces"][a]
            traces[a] = trace
        row["long_traces"] = traces
    return [evaluate(row) for row in group], [dict(table=plan.name, sha256=transfer.digest(plan)), info]


def summarize(rows):
    groups = {}
    for family in FAMILIES:
        selected = [r for r in rows if r["family"] == family]
        assert len(selected) == 12
        cases = [dict(seed=r["seed"], states=[dict(outcomes=values)]) for r in selected for values in r["points"].values()]
        scores = absolute.points(cases, MODES)
        work = {mode: sum(r["work"][i] for r in selected) for i, mode in enumerate(MODES)}
        counts = Counter()
        for r in selected:
            if not r["best_actual"]:
                continue
            counts["recoverable"] += 1
            counts["better_to_keep"] += ROOT in r["best_actual"]
            for tick, passing in r["better_orders_passing"].items():
                counts[f"pass/{tick}"] += bool(passing)
            for mode, chosen in zip(MODES, r["decisions"], strict=True):
                counts[f"recovered/{mode}"] += chosen in r["best_actual"]
        groups[family] = dict(points=scores, forecast_ticks=work, counts=dict(counts),
                              comparisons={mode: absolute.audit.paired(cases, mode, MODES[0], MODES) for mode in MODES[1:]})
    return groups


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late forecast inputs differ from the request")
    (train, held), _ = actors.datasets()
    jobs = [[r for r in group if r["family"] in FAMILIES] for group in [*train, *held]]
    controls = actors.paired.create_controls(direction.STUDY.action_count)
    with ThreadPoolExecutor(max_workers=2) as pool:
        measured = list(pool.map(lambda group: measure(group, controls), jobs))
    cases = [row for rows, _ in measured for row in rows]
    tables = [t for _, files in measured for t in files]
    training = summarize([row for row in cases if row["seed"] in direction.TRAIN])
    test = summarize([row for row in cases if row["seed"] in direction.HOLDOUT])
    data = dict(assets=frozen, checkpoints=CHECKPOINTS, training=training, transfer=test, cases=cases, tables=tables,
                native_cpu_seconds=sum(t.get("cpu_seconds", 0) for t in tables))
    Path(OUTPUT).write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=test["ridge"]["comparisons"][MODES[1]]["delta_points"],
                          matches=test, cpu_seconds=data["native_cpu_seconds"])), flush=True)


if __name__ == "__main__":
    main()
