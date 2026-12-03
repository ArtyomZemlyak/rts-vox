"""Learn where one delayed follow-up rollout pays for itself."""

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
long = import_module("score-contact-followup-route-extension-v1")
fit = import_module("score-contact-followup-phase-fit-v1")
LAB, BASE, audit = long.LAB, long.BASE, fit.audit
SOURCE = LAB / "runs/rts-vox-followup-route-extend-v1/nodes/node_0" / long.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "reader": long.ASSETS["scorer"],
          "features": fit.ASSETS["scorer"], "solver": fit.ASSETS["solver"], "audit": fit.ASSETS["audit"]}
OUTPUT = "contact-followup-extension-fit-index.json"
BUDGETS = (40, 80)
METHODS = ("conventional", "learned")
MODES = ("continue", "fixed-80", *(f"{name}-{budget}" for name in METHODS for budget in BUDGETS), "all-three-320")


def resolved(frame):
    return int(frame[1]) if min(frame[4:6]) == 0 else None


def margin(root, route, index):
    return round(route["trace"][index][-1] - root["trace"][index][-1], 6)


def late_gate(root, route, index=3):
    a, b = (resolved(x["trace"][index]) for x in (root, route))
    if a is not None and b is not None:
        return b > a
    return a != 1 and b != -1 and margin(root, route, index) >= fit.ph.MARGIN


def features(root, first, candidate, reuse):
    r40, r80 = root["trace"][:2]
    a40, a80 = first["trace"][:2]
    telemetry = first["telemetry"][1] - root["telemetry"][1]
    static = np.asarray(candidate["static"]) / fit.model.SCALE
    return np.array([1, int(reuse), *static, *fit.old_fit.observation(r80, a80),
                     *fit.old_fit.observation(r40, a40), *telemetry])


def interpret(table):
    observations = {a: fit.decode(row) for a, row in table.items()}
    root = observations.pop(BASE)
    if not observations:
        return dict(root=root, routes=observations, fast=BASE, first=BASE, ticks80=(0, 0), options={})
    first = min(observations)
    stock = observations[first]
    fast = first if margin(root, stock, 1) >= fit.ph.MARGIN else BASE
    ticks80 = root["trace"][1][0], stock["trace"][1][0]
    can_extend = fast == BASE and resolved(root["trace"][1]) != 1
    options = {a: features(root, stock, option, a == first) for a, option in observations.items()} if can_extend else {}
    return dict(root=root, routes=observations, fast=fast, first=first, ticks80=ticks80, options=options)


def load():
    source = json.loads(SOURCE.read_bytes())
    assert tuple(source["checkpoints"]) == long.SAMPLES
    for case in source["cases"]:
        old = long.read_verified(Path(case["original"]), case["original_sha256"])
        early = long.read_verified(long.SOURCE.parent / case["phase_table"], case["phase_sha256"])
        measured = long.read_verified(SOURCE.parent / case["table"], case["sha256"])
        assert {k: set(v) for k, v in measured.items()} == long.select(early)
        for side, entries in measured.items():
            for action, row in entries.items():
                long.verify(row, early[side][action], old[side][action], None)
            points = {action: int(old[side][action]["win"]) for action in entries}
            yield dict(**{k: case[k] for k in (*long.phases.KEYS, "cohort")}, side=side, points=points, **interpret(entries))


def train(rows):
    folds = {"full": [True] * len(rows), "cohort/recorded": [row["cohort"] == "recorded" for row in rows]}
    folds.update({f"seed/{i}": [row["cohort"] == "recorded" or row["seed"] % 4 != i for row in rows] for i in range(4)})
    for family in sorted({row["family"] for row in rows}):
        folds[f"family/{family}"] = [row["family"] != family for row in rows]
    samples = [(i, inputs, (row["points"][a] - row["points"][BASE]) / 2 if late_gate(row["root"], row["routes"][a]) else 0,
                (1 if row["cohort"] == "current" else 0.6) / len(row["options"]))
               for i, row in enumerate(rows) for a, inputs in row["options"].items()]
    owners, x, y, masses = zip(*samples, strict=True)
    x, y = np.asarray(x), np.asarray(y)
    w = np.asarray(list(folds.values()))[:, owners] * masses
    penalty = np.eye(x.shape[1]) * 8
    penalty[0, 0] = 2
    weights, timing = fit.model.forecast.shortlist.fit([(x, w, np.maximum(0, y), penalty),
                                                         (x, w, np.maximum(0, -y), penalty)], True)
    return folds, dict(zip(folds, zip(*weights, strict=True), strict=True)), dict(
        timing, examples=len(y), improved=int((y > 0).sum()), harmed=int((y < 0).sum()))


def estimated_cost(row, candidate):
    root, first = row["ticks80"]
    return 320 - root + 320 - (first if candidate == row["first"] else 0)


def nominate(row, bank, learned):
    if not row["options"]:
        return None
    first = row["first"]
    if learned:
        value = {a: fit.risk(x, bank) for a, x in row["options"].items()}
        key = min(value, key=lambda a: (-value[a] / estimated_cost(row, a), a))
        if value[key] < 0.025:
            return None
        return value[key] / estimated_cost(row, key), key
    return margin(row["root"], row["routes"][first], 1), first


def calibrate(rows, bank, seen):
    cutoffs = {}
    n = sum(seen)
    for name in METHODS:
        proposals = {}
        for row, used in zip(rows, seen, strict=True):
            proposal = nominate(row, bank, name == "learned") if used else None
            if proposal:
                score, action = proposal
                proposals[score] = proposals.get(score, 0) + estimated_cost(row, action)
        for budget in BUDGETS:
            cutoff, total = None, 0
            for score, cost in sorted(proposals.items(), reverse=True):
                if total + cost > budget * n:
                    break
                total += cost
                cutoff = score
            cutoffs[f"{name}-{budget}"] = cutoff
    return cutoffs


def choose(row, bank, cutoffs):
    root = row["root"]
    routes = row["routes"]
    root80, branch80 = row["ticks80"]
    fixed = [root80, 0, branch80, 0, int(row["first"] != BASE)]
    decisions, work = [BASE, row["fast"]], [[0] * 5, fixed]
    saved = [0, 0]
    for name in METHODS:
        proposal = nominate(row, bank, name == "learned")
        for budget in BUDGETS:
            action, cost = row["fast"], fixed
            cutoff = cutoffs[f"{name}-{budget}"]
            unneeded_ticks = 0
            if proposal is not None and cutoff is not None and proposal[0] >= cutoff:
                key = proposal[1]
                option = routes[key]
                action = key if late_gate(root, option) else BASE
                stop = resolved(root["trace"][2]) == 1 or resolved(option["trace"][2]) == -1
                index = 2 if stop else 3
                assert not stop or action == BASE
                total = option["trace"][index][0] + (branch80 if key != row["first"] else 0)
                cost = [root["trace"][index][0], 0, total, 0, 1 + (key != row["first"])]
                unneeded_ticks = sum(path["trace"][3][0] - path["trace"][index][0] for path in (root, option))
                assert sum(cost[:3]) - sum(fixed[:3]) <= estimated_cost(row, key)
            decisions.append(action)
            work.append(cost)
            saved.append(unneeded_ticks)
    screened = {a: margin(root, route, 3) for a, route in routes.items() if late_gate(root, route)}
    decisions.append(min(screened, key=lambda a: (-screened[a], a), default=BASE))
    work.append([root["trace"][3][0], 0, sum(r["trace"][3][0] for r in routes.values()), 0, len(routes)]
                if routes else [0] * 5)
    return decisions, work, [*saved, 0]


def assess(rows, banks, cutoffs, split):
    cases = {}
    for row in rows:
        if row["cohort"] != "current":
            continue
        group = {"cohort": "recorded", "family": row["family"], "seed": row["seed"] % 4}[split]
        fold = f"{split}/{group}"
        actions, work, saved = choose(row, banks[fold], cutoffs[fold])
        points = row["points"]
        record = dict(side=row["side"], actions=actions, work=work, saved=saved, outcomes=[points[a] for a in actions],
                      oracle=max([points[row["fast"]], *(points[a] for a in row["options"] if late_gate(row["root"], row["routes"][a]))]))
        case = cases.setdefault((row["seed"], row["opponent"]), {**{k: row[k] for k in long.phases.KEYS}, "states": []})
        case["states"].append(record)
    cases = list(cases.values())
    audit.normalize(cases, MODES)
    comparisons = {name: audit.compare(cases, name, "fixed-80", MODES) for name in MODES if name != "fixed-80"}
    audit.adjust_holm({name: comparisons[name] for name in MODES[2:]})
    states = [r for case in cases for r in case["states"]]
    points = {name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)}
    timing = {name: sum(sum(row["work"][i][:3]) for row in states) for i, name in enumerate(MODES)}
    saved = {name: sum(row["saved"][i] for row in states) for i, name in enumerate(MODES)}
    return dict(summary=dict(points=points, ticks=timing, ticks_saved_at_160=saved, comparisons=comparisons,
                             extension_oracle=mean((r["oracle"] + 1) / 2 for r in states)),
                family={key: {name: audit.compare(group, name, "fixed-80", MODES)["points"][name] for name in MODES}
                        for key, group in audit.grouped(cases, ("family",)).items()}, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen wide-route fit inputs differ from the request")
    rows = list(load())
    folds, banks, timing = train(rows)
    cutoffs = {name: calibrate(rows, banks[name], mask) for name, mask in folds.items()}
    reports = {split: assess(rows, banks, cutoffs, split) for split in ("seed", "family", "cohort")}
    output = dict(assets=frozen, modes=MODES, timing=timing, reports=reports,
                  weights=banks["full"], cutoffs=cutoffs["full"])
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    keys = ("points", "ticks", "extension_oracle")
    print(json.dumps({"objective": reports["seed"]["summary"]["points"]["learned-80"],
                      "reports": {name: {k: r["summary"][k] for k in keys} for name, r in reports.items()},
                      "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
