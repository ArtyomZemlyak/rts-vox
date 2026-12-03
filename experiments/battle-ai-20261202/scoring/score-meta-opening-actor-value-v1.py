"""Compare aggregate and per-unit opening forecasts on the same legal branches."""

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
baseline = import_module("score-meta-opening-decision-bottlenecks-v1")
direction, paired, sparse = baseline.direction, baseline.paired, baseline.sparse
absolute, transfer, horizon = baseline.absolute, baseline.transfer, baseline.horizon
OPPONENTS, ROOT = baseline.OPPONENTS, baseline.BASELINE
SOURCE = direction.LAB / "runs/rts-vox-meta-decision-bottlenecks-v1/nodes/node_0" / baseline.OUTPUT
WORKER = direction.LAB / "scoring/train_battle_meta_actor_value_v1.exe"
OUTPUT = "meta-opening-actor-value-index.json"
ASSETS = {**baseline.ASSETS, "scorer": Path(__file__).resolve(), "baseline_scorer": baseline.ASSETS["scorer"],
          "outcomes": SOURCE, "actor_worker": WORKER}
MODES = ("fixed-320", "aggregate", "actors", "aggregate-and-actors")
FEATURE_SETS = MODES[1:]
APPROACH_GATE = 3


def datasets():
    staged = baseline.staged
    expected = json.loads(SOURCE.read_bytes())
    assert expected["assets"] == {k: transfer.digest(p) for k, p in baseline.ASSETS.items()}
    tables = {}
    for info in expected["tables"]:
        file = SOURCE.parent / info["table"]
        assert transfer.digest(file) == info["sha256"]
        if file.name.startswith("sparse-opening-"):
            tables[file.name] = sparse.load_rows(file)
    datasets = [baseline.balanced_sample(states) for states in
                (baseline.load(staged.SOURCE, direction.TRAIN_ARCHIVE, direction.AUXILIARY),
                 baseline.load(staged.HELD, direction.HELD_ARCHIVE))]
    for groups in datasets:
        for group in groups:
            for row in group:
                key, context = row["key"], row["original"]["context"]
                other = key[0], "Allied" if key[1] == "Enemy" else "Enemy"
                for opp in OPPONENTS:
                    known = row["known"][opp]
                    for action in row["fixed"]:
                        if action in known:
                            continue
                        trace = row["traces"][action][baseline.LATE]
                        if opp == "v18" and (exact := horizon.extension.resolved(trace)) is not None:
                            known[action] = exact
                        elif opp == OPPONENTS[-1] and row["opponent_contexts"][other][10] < paired.fresh.PRESSURE_DISTANCE:
                            known[action] = row["known"]["salvo"][action]
                        else:
                            table = f"sparse-opening-{row['seed']}-{row['roster']}-decision-bottlenecks-{opp}.tsv"
                            record = tables[table][(*key, action)]
                            assert json.loads(record["features"]) == context
                            known[action] = int(record["win"])
                row["points"] = {a: np.asarray([(row["known"][opp][a] + 1) / 2 for opp in OPPONENTS])
                                 for a in row["fixed"]}
    return datasets, expected


def aggregate_frame(branch, reference, initial_moves, initial_attacks):
    features = []
    for group, ref in zip(branch, reference, strict=True):
        related = {unit[0]: unit for unit in ref}
        assert len(related) == len(group) and related.keys() == {unit[0] for unit in group}
        count = max(1, len(group))
        target_counts = Counter()
        totals = np.zeros(15)
        for unit in group:
            actor, alive, armed, x, _, z, moving, remaining, blocked, partial, fired, reload, target, distance, gate, _ = unit
            previous = related[actor]
            mx, mz = initial_moves.get(actor, (x, z))
            remaining_to_order = min(1, (abs(x - mx) + abs(z - mz)) / 500)
            can_fire = armed and reload == 0 and target >= 0 and gate != APPROACH_GATE
            if armed and target >= 0:
                target_counts[target] += 1
            totals += [armed - previous[2], (fired > previous[10]) - (fired < previous[10]),
                       (target != previous[12]) * armed, can_fire, armed * moving, armed * blocked,
                       armed * partial, armed * (gate == APPROACH_GATE),
                       min(1, remaining / 500) * alive, min(1, abs(distance - previous[13]) / 500) * armed,
                       (actor in initial_moves) * remaining_to_order * alive, (actor in initial_moves) * can_fire,
                       armed * (target >= 0), armed * (initial_attacks.get(actor, -2) == target),
                       armed * (actor in initial_attacks and initial_attacks[actor] != target)]
        most_focused = max(target_counts.values(), default=0) / count
        features.extend((*(totals / count), most_focused, len(target_counts) / count))
    return np.asarray(features)


def actor_vectors(row, observations):
    orders = {a: {actor: (x, z) for actor, x, z in value[0][0]} for a, value in observations.items()}
    attacks = {a: dict(value[0][1]) for a, value in observations.items()}
    trace = {a: value[1] for a, value in observations.items()}
    result = {}
    for a in row["fixed"]:
        sample = np.stack([aggregate_frame(frame, ref, orders[a], attacks[a])
                           for frame, ref in zip(trace[a], trace[ROOT], strict=True)])
        result[a] = np.concatenate((sample[:2].mean(axis=0), sample[-1], sample[-1] - sample[1]))
    incumbent = result[row["incumbent"]]
    return {a: np.concatenate(([1], incumbent, value - incumbent))
            for a, value in result.items() if a != row["incumbent"]}


def read_forecast(group, paths):
    seed, mixed = group[0]["seed"], group[0]["mixed"]
    requests = {row["key"]: set(row["fixed"]) for row in group}
    name = "actor-value"
    plan = sparse.plan(Path(f"{name}-{seed}-{absolute.ROSTERS[mixed]}.tsv"), requests)
    checkpoints = ",".join(map(str, sparse.CHECKPOINTS))
    measured, info = sparse.execute(seed, mixed, paths, name,
                                    ("--meta-combined-orders", *direction.STUDY.flags, "--meta-action-table",
                                     f"--meta-order-plan={plan}", "--meta-order-plan-partial", "--meta-order-preview",
                                     f"--meta-order-checkpoints={checkpoints}", "--meta-order-actor-trace"),
                                    worker=WORKER, action_count=direction.STUDY.action_count)
    assert measured.keys() == {(*key, a) for key, actions in requests.items() for a in actions}
    for row in group:
        actor_observations = {}
        for action in row["fixed"]:
            raw = measured[(*row["key"], action)]
            assert json.loads(raw["features"]) == row["original"]["context"]
            assert json.loads(raw["phase_trace"]) == row["traces"][action]
            orders, frames = (json.loads(raw[k]) for k in ("opening_orders", "actor_frames"))
            assert len(orders) == 2 and len(frames) == len(sparse.CHECKPOINTS)
            assert all(len(sides) == 2 and all(len(unit) == 16 for units in sides for unit in units) for sides in frames)
            assert any(unit[14] >= 0 for sides in frames for units in sides for unit in units)
            actor_observations[action] = orders, frames
        aggregate, actors = baseline.vectors(row), actor_vectors(row, actor_observations)
        row["modes"] = dict(zip(FEATURE_SETS, (aggregate, actors,
                                               {a: np.concatenate((aggregate[a], actors[a][1:])) for a in actors}), strict=True))
    return [dict(table=plan.name, sha256=transfer.digest(plan)), info]


def fit(train):
    seeds = [row["seed"] for row in train]
    folds = ["full", *sorted(set(seeds))]
    selected = np.asarray([[key != seed for seed in seeds] for key in folds])
    batches = []
    for mode in FEATURE_SETS:
        samples = [(i, vector, row["points"][a] - row["points"][row["incumbent"]], 1 / len(row["modes"][mode]))
                   for i, row in enumerate(train) for a, vector in row["modes"][mode].items()]
        owners, x, delta, mass = map(np.asarray, zip(*samples, strict=True))
        mask = selected[:, owners] * mass
        penalty = np.eye(x.shape[1]) * 4
        penalty[0, 0] = 2
        batches.extend((x, mask, target, penalty) for target in delta.T)
    solver = absolute.actor.fit.model.forecast.shortlist
    weights, timing = solver.fit(batches, True)
    by_mode = {mode: dict(zip(folds, zip(*weights[i:i + len(OPPONENTS)], strict=True), strict=True))
               for i, mode in zip(range(0, len(weights), len(OPPONENTS)), FEATURE_SETS, strict=True)}
    return by_mode, timing


def choose(row, features, weights):
    scores = {a: float(np.clip(weights @ vector / absolute.VALUE_SCALE, -1, 1).mean())
              for a, vector in features.items()}
    action = min(scores, key=lambda a: (-scores[a], a), default=row["incumbent"])
    return action if scores.get(action, 0) >= baseline.REPLACE_MARGIN else row["incumbent"]


def report(rows, weights, fold):
    cases, changed, changed_outcomes = [], Counter(), Counter()
    for row in rows:
        picks = [row["incumbent"], *(choose(row, row["modes"][mode], np.asarray(weights[mode][fold(row)]))
                                    for mode in FEATURE_SETS)]
        for mode, a in zip(MODES, picks, strict=True):
            changed[mode] += a != row["incumbent"]
        for i, opp in enumerate(OPPONENTS):
            outcomes = [int(2 * row["points"][a][i] - 1) for a in picks]
            for mode, result in zip(FEATURE_SETS, outcomes[1:], strict=True):
                sign = (result > outcomes[0]) - (result < outcomes[0])
                changed_outcomes[f"{mode}/{opp}/{sign:+d}"] += 1
            cases.append(dict(seed=row["seed"], family=row["family"], opponent=opp, states=[dict(outcomes=outcomes)]))
    groups = {name: {key: absolute.points(group, MODES) for key, group in absolute.audit.grouped(cases, fields).items()}
              for name, fields in (("opponent", ("opponent",)), ("family", ("family",)))}
    ridge = [case for case in cases if case["family"] == "ridge"]
    comparisons = {key: {mode: absolute.audit.paired(group, mode, MODES[0], MODES) for mode in FEATURE_SETS}
                   for key, group in (("pooled", cases), ("ridge", ridge))}
    return dict(groups=groups, comparison=comparisons, forecast_ticks=sum(r["work"] for r in rows),
                changed_orders=dict(changed), changed_outcomes=dict(changed_outcomes))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen actor telemetry inputs differ from the request")
    (train_groups, hold_groups), expected = datasets()
    paths = paired.create_controls(direction.STUDY.action_count)
    with ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(lambda group: read_forecast(group, paths), [*train_groups, *hold_groups]))
    train, held = ([row for group in groups for row in group] for groups in (train_groups, hold_groups))
    assert len(train) == len(held) == 60
    weights, timing = fit(train)
    training = report(train, weights, lambda row: row["seed"])
    test = report(held, weights, lambda _: "full")
    for prior, current in ((expected["training"], training), (expected["transfer"], test)):
        assert current["forecast_ticks"] == prior["forecast_ticks"]
        assert current["comparison"]["pooled"]["aggregate"] == prior["comparison"]["pooled"]["mean-value"]
        assert current["changed_orders"]["aggregate"] == prior["changed_orders"]["mean-value"]
    tables = [t for result in results for t in result]
    output = dict(assets=frozen, training=training, transfer=test,
                  weights={mode: bank["full"] for mode, bank in weights.items()}, timing=timing,
                  tables=tables, cpu_seconds=sum(t.get("cpu_seconds", 0) for t in tables))
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=test["comparison"]["pooled"][FEATURE_SETS[-1]]["delta_points"],
                          matches=test["comparison"], modes=test["groups"]["opponent"],
                          cpu_seconds=output["cpu_seconds"], timing=timing)), flush=True)


if __name__ == "__main__":
    main()
