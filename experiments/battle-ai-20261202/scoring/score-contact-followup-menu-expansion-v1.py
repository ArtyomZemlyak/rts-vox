"""Replay extra legal second orders against the same three-route shortlist budget."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
swaps = import_module("score-contact-followup-finalist-swaps-v1")
extension, phases, long, progressive = swaps.extension, swaps.phases, swaps.long, swaps.progressive
BASE, LAB, model = long.BASE, long.LAB, phases.model
SOURCE = extension.SOURCE
PRIOR = extension.fit.PRIOR
WORKER = LAB / "scoring/train_battle_contact_route_scout_v1.exe"
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "reader": long.ASSETS["scorer"],
          "scout": long.ASSETS["phases"], "selection": Path(progressive.__file__).resolve(),
          "model": Path(model.__file__).resolve(), "prior": PRIOR, "worker": WORKER, "stock": phases.ASSETS["stock"]}
OUTPUT = "contact-followup-menu-expansion-index.json"
GROUPS = {"route": (1,), "target": (0, 2), "pair": (4,)}
KINDS = (0, 1, 2, 4)


def static_features(row):
    features, context = (json.loads(row[name]) for name in ("features", "context"))
    return model.forecast.interactions.expand(features + context)


def components(action):
    kind, left, right = action
    return ((1, 0, left), (1, 0, right)) if kind == 4 else (action,)


def prior_score(action, static, prior):
    inputs = [model.value(static[key], prior) for key in components(action)]
    return sum(inputs) * (2 // len(inputs))


def propose(menu, fixed, prior):
    if len(fixed) != 3:
        return {}
    static = {action: static_features(value) for action, value in menu.items() if action[0] in (0, 1, 2)}
    remaining = set(menu) - {BASE, *fixed}
    nominated = {}
    for group, kinds in GROUPS.items():
        candidates = [action for action in remaining if action[0] in kinds]
        if candidates:
            nominated[group] = min(candidates, key=lambda a: (-prior_score(a, static, prior), a))
    return nominated


def choices(observations, fixed, expanded):
    reference = choose_slate(observations, fixed)
    alternatives = {name: choose_slate(observations, [*fixed[:2], action]) for name, action in expanded.items()}
    return reference, alternatives


def choose_slate(observations, slate):
    assert len(set(slate)) == len(slate) <= 3
    row = extension.interpret({key: observations[key] for key in (BASE, *slate)})
    return progressive.decide(row, swaps.INDEX, 2, (), False)


def verify_extension(observation, label):
    compact = dict(observation)
    for key in ("preview_trace", "exchange", "maneuver"):
        compact[key] = json.dumps(json.loads(observation[key])[:2])
    phases.verify(compact, label)


def evaluate(case, prior):
    original = long.read_verified(Path(case["original"]), case["original_sha256"])
    baseline = long.read_verified(SOURCE.parent / case["table"], case["sha256"])
    fixed = {side: sorted(set(baseline[side]) - {BASE}) for side in phases.SIDES}
    proposed = {side: propose(original[side], fixed[side], prior) for side in phases.SIDES}
    requested = {side: set(proposed[side].values()) for side in phases.SIDES}
    cpu, new_table = 0.0, {}
    if any(requested.values()):
        first = {side: json.loads(original[side][BASE]["first_action"]) for side in phases.SIDES}
        path = Path(f"expanded-{case['table']}")
        flags = (phases.order_flag(requested), "--followup-phases-only", "--followup-checkpoints=160,320")
        observed, cpu = phases.run(case, path, first, flags, case["cohort"] == "current", worker=WORKER)
        for side in phases.SIDES:
            assert set(observed[side]) == requested[side] | {BASE}
            assert observed[side][BASE] == baseline[side][BASE]
            for action, row in observed[side].items():
                verify_extension(row, original[side][action])
            baseline[side].update(observed[side])
        new_table[path.name] = long.paired.digest(path)
    states = []
    for side in phases.SIDES:
        points = {action: int(row["win"]) for action, row in original[side].items()}
        ref, arms = choices(baseline[side], fixed[side], proposed[side])
        label = dict(action=ref[0], work=ref[1], finalists=ref[2], outcome=points[ref[0]])
        options = {name: dict(added=proposed[side][name], action=a, work=work, finalists=final,
                              outcome=points[a]) for name, (a, work, final) in arms.items()}
        by_kind = {kind: max([points[BASE], *(value for a, value in points.items() if a[0] == kind)])
                   for kind in KINDS}
        states.append(dict(side=side, fixed=fixed[side], baseline=label, options=options,
                           fixed_max=max(points[a] for a in (BASE, *fixed[side])),
                           by_kind=by_kind, all_orders_max=max(points.values())))
    print(f"Completed {case['table']} cpu_seconds={cpu:.2f}", flush=True)
    return dict(case, states=states, new_table=new_table, cpu_seconds=cpu)


def summarize(cases):
    games = [row for c in cases for row in c["states"]]
    points = {name: mean((row[name] + 1) / 2 for row in games) for name in ("fixed_max", "all_orders_max")}
    points.update(baseline=mean((row["baseline"]["outcome"] + 1) / 2 for row in games),
                  oracle=mean((1 + max([row["baseline"]["outcome"], *(a["outcome"] for a in row["options"].values())])) / 2
                              for row in games))
    proposals = {name: [(r["baseline"]["outcome"], r["options"][name]["outcome"])
                        for r in games if name in r["options"]] for name in GROUPS}
    return dict(games=len(games), points=points,
                groups={name: dict(proposed=len(pairs), improved=sum(b > a for a, b in pairs), harmed=sum(b < a for a, b in pairs))
                        for name, pairs in proposals.items()},
                oracle_improved=sum(any(a["outcome"] > r["baseline"]["outcome"] for a in r["options"].values())
                                    for r in games), cpu_seconds=sum(c["cpu_seconds"] for c in cases))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen expanded-menu inputs differ from the request")
    prior = list(map(int, PRIOR.read_text(encoding="ascii").strip().split(",")))
    source = json.loads(SOURCE.read_bytes())
    assert tuple(source["checkpoints"]) == long.SAMPLES and len(source["cases"]) == 80
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda c: evaluate(c, prior), source["cases"]))
    reports = {name: summarize([c for c in cases if c["cohort"] == name]) for name in ("current", "recorded")}
    overall = summarize(cases)
    result = dict(assets=frozen, overall=overall, reports=reports, cases=cases)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["current"]["points"]["oracle"], **overall}), flush=True)


if __name__ == "__main__":
    main()
