"""Verify frozen actor weights against fixed scoring at equal early budgets."""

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
held = import_module("score-contact-followup-actor-held-v1")
actor, replay, long, BASE = held.actor_fit, held.replay, held.long, held.BASE
phases, audit, progressive, extension = held.phases, actor.audit, actor.progressive, actor.extension
SOURCE = held.LAB / "runs/rts-vox-followup-actor-held-v1/nodes/node_0" / held.OUTPUT
WEIGHTS = Path(__file__).resolve().parents[1] / "evidence/self-play/contact-followup-actor-fit-summary.json"
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "frozen_weights": WEIGHTS,
          "actor_fit": actor.ASSETS["scorer"], "selection": actor.ASSETS["selection"], "features": actor.ASSETS["features"],
          "gate": actor.ASSETS["gate"], "audit": actor.ASSETS["audit"], "held_reader": held.ASSETS["scorer"],
          **{name: held.ASSETS[name] for name in ("worker", "stock", "actor_reader", "table_reader", "label_reader")},
          "archive": held.SOURCE}
OUTPUT = "contact-followup-actor-transfer-index.json"
SCOPES = ("three", "full")
SELECTORS = ("fixed", "aggregate", "actor")
MODES = tuple(f"{scope}-{method}" for scope in SCOPES for method in SELECTORS)


def models():
    frozen = json.loads(WEIGHTS.read_bytes())
    assert frozen["swap_threshold"] == actor.SWAP_THRESHOLD
    data = frozen["ridge_transfer_weights"]
    return tuple(np.asarray(data[name], dtype=np.float64) for name in ("aggregate-margin", "actor-margin"))


def read_early(rows):
    observed = {a: actor.fit.decode(row) for a, row in rows.items()}
    root = observed.pop(BASE)
    if not observed:
        return root, observed, {}, {}
    root_frames = replay.decode(rows[BASE], BASE)[1]
    decoded = {a: replay.decode(rows[a], a) for a in observed}
    aggregate = {a: progressive.vectors(root, route, 2) for a, route in observed.items()}
    actors = {a: actor.actor_inputs(root_frames, frames, roles) for a, (roles, frames) in decoded.items()}
    return root, observed, aggregate, actors


def finalists(root, routes, aggregate, actors, weights):
    if not routes or extension.resolved(root["trace"][2]) == 1:
        return [()] * len(SELECTORS)
    gains = {a: (extension.resolved(r["trace"][2]) == 1, extension.margin(root, r, 2))
             for a, r in routes.items() if progressive.eligible(root, r, 2)}
    fixed = tuple(sorted(gains, key=lambda a: (-gains[a][0], -gains[a][1], a))[:2])
    if len(fixed) < 2:
        return [fixed] * len(SELECTORS)
    first, second = fixed
    options = [a for a in gains if a not in fixed and gains[a][0] >= gains[second][0]]
    scores = [{}, {}]
    scale = actor.fit.model.forecast.phase.WEIGHT_SCALE
    for action in options:
        aggregate_delta = aggregate[action] - aggregate[second]
        gap160 = gains[action][1] - gains[second][1]
        features = np.concatenate(([1, actor.bounded(gap160, 250)], aggregate_delta[1:]))
        actor_features = np.concatenate((features, actors[action] - actors[second]))
        scores[0][action] = features @ weights[0] / scale
        scores[1][action] = actor_features @ weights[1] / scale
    output = [fixed]
    for values in scores:
        alternative = min(values, key=lambda a: (-values[a], a), default=None)
        if alternative is not None and values[alternative] >= actor.SWAP_THRESHOLD:
            output.append((first, alternative))
        else:
            output.append(fixed)
    return output


def plan(rows, weights):
    root, routes, aggregate, actors = read_early(rows)
    fixed = sorted(a for a in routes if a[0] == 1)[:3]
    scopes = [{a: routes[a] for a in fixed}, routes]
    shortlists = [finalists(root, group, aggregate, actors, weights) for group in scopes]
    return root, scopes, shortlists


def check_late(early, late):
    assert all(early[k] == late[k] for k in phases.IDENTITY)
    for key in ("preview_trace", "exchange", "maneuver"):
        assert json.loads(early[key]) == json.loads(late[key])[:3]
    trace = json.loads(late["preview_trace"])
    assert (len(trace) == 4 and trace[2][0] <= trace[3][0] <= 320) if trace else int(late["tick"]) < 0
    return trace


def select(root, candidates, shortlists, late):
    if not candidates:
        return [(BASE, [0] * 5)] * len(shortlists)
    last_root = root["trace"][2]
    if extension.resolved(last_root) == 1:
        return [(BASE, [last_root[0], 0, 0, 0, 0])] * len(shortlists)
    complete_root = {"trace": late[BASE]}
    selected = []
    for finalists in shortlists:
        complete = {a: {"trace": late[a]} for a in finalists}
        choice = progressive.pick(complete_root, complete, finalists)
        ticks = [complete_root["trace"][3][0] if finalists else last_root[0], 0,
                 sum(late[a][3][0] if a in complete else row["trace"][2][0] for a, row in candidates.items()),
                 0, len(candidates)]
        assert sum(ticks[:3]) <= (len(candidates) + 4) * 160
        selected.append((choice, ticks))
    return selected


def run_missing(case, first, previous, needed, suffix, flags):
    missing = {side: needed[side] - previous[side].keys() for side in phases.SIDES}
    if not any(missing.values()):
        return previous, {}, 0, 0.0
    path = Path(f"actor-transfer-{case['seed']}-{case['opponent']}-{suffix}.tsv")
    measured, cpu = phases.run(case, path, first, (phases.order_flag(missing), *flags), True, worker=replay.WORKER)
    for side in phases.SIDES:
        assert set(measured[side]) == {BASE, *missing[side]}
        if BASE in previous[side]:
            assert measured[side][BASE] == previous[side][BASE]
    tables = {side: {**previous[side], **measured[side]} for side in phases.SIDES}
    return tables, {path.name: long.paired.digest(path)}, sum(map(len, missing.values())), cpu


def evaluate(job, weights):
    case, old = job
    current = long.read_verified(SOURCE.parent / case["table"], case["sha256"])
    prior, labels = (held.previous(old, suffix) for suffix in ("preview", "label"))
    first = {side: json.loads(current[side][BASE]["first_action"]) for side in phases.SIDES}
    plans = {side: plan(current[side], weights) for side in phases.SIDES}
    needed = {side: {BASE}.union(*(slate for scope in args[2] for slate in scope)) for side, args in plans.items()}
    late, preview_files, new_previews, preview_cpu = run_missing(
        case, first, prior, needed, "preview", ("--followup-phases-only", "--followup-checkpoints=160,320"))
    choices = {}
    for side, (root, scopes, shortlists) in plans.items():
        traced = {a: check_late(current[side][a], late[side][a]) for a in needed[side]}
        choices[side] = [result for scope, slates in zip(scopes, shortlists, strict=True)
                         for result in select(root, scope, slates, traced)]
    required = {side: {a for a, _ in picks} for side, picks in choices.items()}
    outcomes, label_files, new_labels, label_cpu = run_missing(case, first, labels, required, "label", ())
    states = []
    for side, picks in choices.items():
        for action in required[side]:
            held.old_transfer.expanded.verify_extension(late[side][action], outcomes[side][action])
        initial = next(row for row in old["states"] if row["side"] == side)
        fixed = held.old_transfer.MODES.index("fixed-160-2")
        before = initial["work"][held.old_transfer.MODES.index("continue")]
        actions, work = zip(*picks, strict=True)
        points = [int(outcomes[side][a]["win"]) for a in actions]
        assert actions[0] == tuple(initial["actions"][fixed]) and points[0] == initial["outcomes"][fixed]
        assert [a + b for a, b in zip(before, work[0], strict=True)] == initial["work"][fixed]
        states.append(dict(side=side, actions=actions, work=work, outcomes=points, first_work=before,
                           finalists=[slate for group in plans[side][2] for slate in group]))
    print(f"Completed {case['seed']}-{case['opponent']} preview={new_previews} label={new_labels}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, tables={**preview_files, **label_files},
                new_previews=new_previews, new_labels=new_labels, preview_cpu=preview_cpu, label_cpu=label_cpu)


def summarize(results):
    audit.normalize(results, MODES)
    states = [state for case in results for state in case["states"]]
    comparisons = {}
    for scope in SCOPES:
        for kind, control in (("actor", "fixed"), ("actor", "aggregate"), ("aggregate", "fixed")):
            name, baseline = f"{scope}-{kind}", f"{scope}-{control}"
            comparisons[f"{name}/{baseline}"] = audit.compare(results, name, baseline, MODES)
    audit.adjust_holm(comparisons)
    return dict(games=len(states), points={name: mean((row["outcomes"][i] + 1) / 2 for row in states)
                                          for i, name in enumerate(MODES)},
                forecast_ticks={name: sum(sum(row["work"][i][:3]) for row in states) for i, name in enumerate(MODES)},
                finalized_changes={name: sum(row["finalists"][i] != row["finalists"][i // 3 * 3] for row in states)
                                   for i, name in enumerate(MODES)},
                distance={k: {name: audit.compare(rows, name, MODES[0], MODES)["points"][name] for name in MODES}
                          for k, rows in audit.grouped(results, ("deployment",)).items()},
                comparisons=comparisons)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen actor transfer inputs differ from the request")
    weights = models()
    current = json.loads(SOURCE.read_bytes())["cases"]
    previous = held.cases()
    assert [long.paired.case_key(c) for c in current] == [long.paired.case_key(c) for c in previous]
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda job: evaluate(job, weights), zip(current, previous, strict=True)))
    summary = summarize(cases)
    work = {key: sum(c[key] for c in cases) for key in ("new_previews", "new_labels", "preview_cpu", "label_cpu")}
    result = dict(assets=frozen, modes=MODES, summary=summary, work=work, cases=cases)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["points"]["three-actor"], "points": summary["points"], **work}), flush=True)


if __name__ == "__main__":
    main()
