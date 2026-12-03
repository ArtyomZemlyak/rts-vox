"""Compare matched aggregate and actor-level second-order finalist selectors."""

import json
import os
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
replay = import_module("score-contact-followup-actor-replay-v1")
progressive = replay.ridge.progressive
extension, fit, audit = progressive.extension, progressive.fit, progressive.audit
LAB, long, BASE = replay.long.LAB, replay.long, replay.BASE
SOURCE = LAB / "runs/rts-vox-followup-actor-replay-v1/nodes/node_0" / replay.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "replay": replay.ASSETS["scorer"],
          "selection": Path(progressive.__file__).resolve(), "features": fit.ASSETS["scorer"],
          "gate": extension.ASSETS["scorer"], "solver": fit.ASSETS["solver"], "audit": fit.ASSETS["audit"],
          **replay.SOURCES}
OUTPUT = "contact-followup-actor-fit-index.json"
MODES = ("fixed-160-2", "aggregate-outcome", "actor-outcome", "aggregate-margin", "actor-margin")
SWAP_THRESHOLD = 0.02
# Match the native FireGate discriminants in the offline replay schema.
APPROACH, FIRED, BURST_QUEUE = 3, 12, 13
ACTOR_FEATURES = 26


def bounded(value, scale):
    return min(1.0, max(-1.0, value / scale))


def distance(a, b):
    return sum(abs(x - y) for x, y in zip(a[2:5], b[2:5], strict=True))


def actor_vector(early, late, base_early, base_late):
    alive, armed, _, _, _, moving, remaining, blocked, partial, shots, reload, target, reach, gate, enabled = late
    _, base_armed, _, _, _, base_moving, base_remaining, base_blocked, _, base_shots, base_reload, base_target, base_reach, base_gate, _ = base_late
    return [
        alive - base_late[0], armed - base_armed, moving - base_moving, blocked - base_blocked,
        moving, blocked, partial, enabled,
        bounded(remaining, 256), bounded(remaining - base_remaining, 128),
        bounded(early[6] - remaining, 128), bounded(distance(early, late), 128),
        bounded(distance(late, base_late), 128),
        bounded(shots - base_shots, 8), bounded(shots - early[9], 8),
        bounded((shots - early[9]) - (base_shots - base_early[9]), 8),
        bounded(max(0, reload) - max(0, base_reload), 80),
        int(target >= 0), int(target >= 0 and target != base_target),
        int(target >= 0 and target == early[11]),
        bounded(reach - base_reach, 256) if target >= 0 and target == base_target else 0,
        bounded(early[12] - reach, 256) if target >= 0 and target == early[11] else 0,
        int(gate == APPROACH), int(gate == APPROACH) - int(base_gate == APPROACH),
        int(gate in (FIRED, BURST_QUEUE)),
    ]


def actor_inputs(root_frames, branch_frames, roles):
    r80, r160 = root_frames[1:3]
    b80, b160 = branch_frames[1:3]
    observations = [[1, *actor_vector(b80[actor], b160[actor], r80[actor], r160[actor])]
                    if actor >= 0 else [0] * ACTOR_FEATURES for actor in roles]
    return np.asarray(observations).reshape(len(roles) * ACTOR_FEATURES)


def read_states():
    measured = json.loads(SOURCE.read_bytes())
    archived = {name: {c["table"]: c for c in json.loads(index.read_bytes())["cases"]}
                for name, index in replay.SOURCES.items()}
    for case in measured["cases"]:
        dataset = case["dataset"]
        record = archived[dataset][case["archive_table"]]
        assert case["archive_sha256"] == record["sha256"]
        old = long.read_verified(replay.SOURCES[dataset].parent / record["table"], record["sha256"])
        observed = long.read_verified(SOURCE.parent / case["table"], case["sha256"])
        labels = (old if dataset == "ridge"
                  else long.read_verified(Path(record["original"]), record["original_sha256"]))
        for side in replay.phases.SIDES:
            assert set(old[side]) == set(observed[side])
            points, routes, inputs = {}, {}, {}
            for action, row in observed[side].items():
                route = fit.decode(row)
                roles, frames = replay.decode(row, action)
                trace = json.loads(old[side][action]["preview_trace"])
                route["trace"] = [*route["trace"], trace[-1]] if trace else []
                points[action] = int(labels[side][action]["win"])
                routes[action], inputs[action] = route, (roles, frames)
            root = routes.pop(BASE)
            aggregate = {a: progressive.vectors(root, route, 2) for a, route in routes.items()}
            actors = {a: actor_inputs(inputs[BASE][1], inputs[a][1], inputs[a][0]) for a in routes}
            yield dict(**{k: case[k] for k in replay.phases.KEYS}, dataset=dataset,
                       cohort=record.get("cohort", dataset), side=side, points=points, root=root,
                       routes=routes, aggregate=aggregate, actors=actors)


def alternatives(row):
    root, routes = row["root"], row["routes"]
    baseline, work, final = progressive.decide(row, 2, 2, (), False)
    if len(final) < 2:
        return baseline, work, final, {}
    first, second = final
    win_at_160 = extension.resolved(routes[second]["trace"][2]) == 1
    choices = {}
    for action, route in routes.items():
        if action in final or not progressive.eligible(root, route, 2):
            continue
        if win_at_160 and extension.resolved(route["trace"][2]) != 1:
            continue
        chosen = progressive.pick(root, routes, (first, action))
        revised = work.copy()
        revised[2] += route["trace"][3][0] - route["trace"][2][0]
        revised[2] -= routes[second]["trace"][3][0] - routes[second]["trace"][2][0]
        y = (row["points"][chosen] - row["points"][baseline]) / 2
        gap160 = extension.margin(root, route, 2) - extension.margin(root, routes[second], 2)
        gap320 = extension.margin(root, route, 3) - extension.margin(root, routes[second], 3)
        aggregate = row["aggregate"][action] - row["aggregate"][second]
        actors = row["actors"][action] - row["actors"][second]
        # Both selectors see the same scalar gap at the time of the decision.
        x = np.concatenate(([1, bounded(gap160, 250)], aggregate[1:]))
        choices[action] = (chosen, revised, y, bounded(gap320, 250), x, np.concatenate((x, actors)))
    return baseline, work, final, choices


def train(rows):
    folds = {"full": [True] * len(rows), "broad": [r["dataset"] == "broad" for r in rows]}
    for group in range(4):
        folds[f"broad/{group}"] = [r["dataset"] == "broad"
                                   and (r["cohort"] != "current" or r["seed"] % 4 != group) for r in rows]
    for seed in sorted({r["seed"] for r in rows if r["dataset"] == "ridge"}):
        folds[f"ridge/{seed}"] = [r["seed"] != seed for r in rows]
    samples = [(i, *option[2:], 1 / len(row["options"])) for i, row in enumerate(rows)
               for option in row["options"].values()]
    owners, outcome, margin, aggregate, actors, mass = zip(*samples, strict=True)
    outcome, margin = np.asarray(outcome), np.asarray(margin)
    w = np.asarray(list(folds.values()))[:, owners] * mass
    batches = []
    for target in (np.where(outcome < 0, 1.5 * outcome, outcome), margin):
        for inputs in (aggregate, actors):
            x = np.asarray(inputs)
            penalty = np.eye(x.shape[1]) * 12
            penalty[0, 0] = 4
            batches.append((x, w, target, penalty))
    bank, timing = fit.model.forecast.shortlist.fit(batches, True)
    return {name: tuple(head[i] for head in bank) for i, name in enumerate(folds)}, dict(
        timing=timing, examples=len(outcome), improve=int((outcome > 0).sum()), harm=int((outcome < 0).sum()))


def shortlist(row, weights):
    baseline, work, final = row["fixed"]
    options = row["options"]
    selected = [(baseline, work, final)]
    scale = fit.model.forecast.phase.WEIGHT_SCALE
    errors = {}
    labels = ({a: y if y >= 0 else 1.5 * y for a, (_, _, y, _, _, _) in options.items()},
              {a: option[3] for a, option in options.items()})
    for i, coefficients in enumerate(weights):
        scores = {a: option[4 + i % 2] @ coefficients / scale for a, option in options.items()}
        if scores:
            errors[MODES[i + 1]] = mean(abs(value - labels[i // 2][a]) for a, value in scores.items())
        key = min(scores, key=lambda a: (-scores[a], a), default=None)
        if key is not None and scores[key] >= SWAP_THRESHOLD:
            played, revised = options[key][:2]
            assert len(final) == 2 and sum(revised[:3]) <= (len(row["routes"]) + 4) * 160
            selected.append((played, revised, [final[0], key]))
        else:
            selected.append(selected[0])
    return dict(side=row["side"], outcomes=[row["points"][action] for action, _, _ in selected],
                actions=[action for action, _, _ in selected], work=[ticks for _, ticks, _ in selected],
                finalist=[finalists for _, _, finalists in selected], errors=errors)


def summarize(rows, banks, fold):
    groups = {}
    for row in rows:
        key = row["seed"], row["opponent"]
        case = groups.setdefault(key, {**{k: row[k] for k in replay.phases.KEYS}, "states": []})
        case["states"].append(shortlist(row, banks[fold(row)]))
    cases = list(groups.values())
    audit.normalize(cases, MODES)
    states = [state for case in cases for state in case["states"]]
    comparisons = {f"{arm}/{MODES[0]}": audit.compare(cases, arm, MODES[0], MODES) for arm in MODES[1:]}
    for actor, aggregate in (("actor-outcome", "aggregate-outcome"), ("actor-margin", "aggregate-margin")):
        comparisons[f"{actor}/{aggregate}"] = audit.compare(cases, actor, aggregate, MODES)
    audit.adjust_holm(comparisons)
    alternatives = [a for row in rows for a in row["options"].values()]
    errors = [r["errors"] for r in states if r["errors"]]
    return dict(states=len(states), points={name: mean((r["outcomes"][i] + 1) / 2 for r in states)
                                           for i, name in enumerate(MODES)},
                ticks={name: sum(sum(r["work"][i][:3]) for r in states) for i, name in enumerate(MODES)},
                changed={name: sum(r["finalist"][i] != r["finalist"][0] for r in states)
                         for i, name in enumerate(MODES)},
                oracle=mean((max([r["points"][r["fixed"][0]], *(r["points"][a[0]] for a in r["options"].values())]) + 1) / 2
                            for r in rows),
                alternatives=dict(total=len(alternatives), improved=sum(a[2] > 0 for a in alternatives),
                                  harmed=sum(a[2] < 0 for a in alternatives)),
                mean_absolute_error={arm: mean(r[arm] for r in errors) for arm in MODES[1:]} if errors else {},
                family={kind: {arm: audit.compare(group, arm, MODES[0], MODES)["points"][arm] for arm in MODES}
                        for kind, group in audit.grouped(cases, ("family",)).items()},
                comparisons=comparisons, cases=cases)


def prepare(row):
    baseline, work, final, options = alternatives(row)
    return dict(row, fixed=(baseline, work, final), options=options)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen actor-training inputs differ from the request")
    rows = [prepare(row) for row in read_states()]
    broad = [row for row in rows if row["cohort"] == "current"]
    ridge = [row for row in rows if row["dataset"] == "ridge"]
    assert len(broad) == 80 and len(ridge) == 32 and not {r["seed"] for r in ridge} & {r["seed"] for r in broad}
    banks, timing = train(rows)
    reports = {"broad_seed": summarize(broad, banks, lambda r: f"broad/{r['seed'] % 4}"),
               "ridge_seed": summarize(ridge, banks, lambda r: f"ridge/{r['seed']}"),
               "ridge_transfer": summarize(ridge, banks, lambda _: "broad")}
    result = dict(assets=frozen, modes=MODES, reports=reports, weights=banks["full"], timing=timing,
                  swap_threshold=SWAP_THRESHOLD)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["ridge_transfer"]["points"]["actor-outcome"],
                      "points": {name: report["points"] for name, report in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
