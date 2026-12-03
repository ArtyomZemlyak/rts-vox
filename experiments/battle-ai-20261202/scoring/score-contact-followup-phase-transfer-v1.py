"""Verify second-route phase gates on disjoint native battles."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
fit = import_module("score-contact-followup-phase-fit-v1")
phases, model, audit, BASE = fit.phases, fit.model, fit.audit, fit.BASE
LAB = phases.LAB
SOURCE = LAB / "runs/rts-vox-long-confirm-xfer-v1/nodes/node_0/contact-long-confirm-transfer-index.json"
FITTED = LAB / "runs/rts-vox-followup-phase-fit-v1/nodes/node_0" / fit.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "phases": phases.ASSETS["scorer"], "stock": phases.ASSETS["stock"],
          "worker": phases.WORKER, "source": SOURCE, "fitted": FITTED, "fit_scorer": fit.ASSETS["scorer"],
          "training": fit.SOURCE, "prior": fit.PRIOR, "audit": fit.ASSETS["audit"]}
OUTPUT = "contact-followup-phase-transfer-index.json"
MODES = ("fixed-first", *fit.MODES)


def preselect(menu, bank, prior):
    features = {key: model.forecast.interactions.expand(json.loads(row["features"]) + json.loads(row["context"]))
                for key, row in menu.items() if key != BASE}
    routing = {key: dict(static=x, inputs=(np.concatenate(([1], np.asarray(x) / model.SCALE)),))
               for key, x in features.items()}
    return fit.nominate({"routes": routing}, bank, prior)


def source_scores(case, indices):
    raw = SOURCE.parent / case["table"]
    assert model.paired.digest(raw) == case["sha256"]
    with raw.open(newline="", encoding="utf-8") as file:
        return {(row["side"], int(row["policy"])): row for row in csv.DictReader(file, delimiter="\t")
                if int(row["policy"]) in indices}


def choose_routes(menu, observations, bank, prior):
    menus = phases.requested(menu)
    nominees = {side: preselect(menus[side], bank, prior) for side in phases.SIDES}
    choices = {}
    for side in phases.SIDES:
        assert set(observations[side]) == set(nominees[side]) | {BASE}
        for action, row in observations[side].items():
            assert all(row[field] == menus[side][action][field] for field in phases.IDENTITY)
        choices[side] = fit.choose(fit.observe(observations[side]), nominees[side], bank)
    return choices


def verify_results(case, labels, observations, choices, fixed_index, first_index):
    first_scores = source_scores(case, (fixed_index, first_index))
    sources = {state["side"]: state for state in case["states"]}
    states = []
    for side in phases.SIDES:
        assert set(labels[side]) == set(choices[side][1])
        for action, row in labels[side].items():
            phases.verify(observations[side][action], row)
        old, base = first_scores[side, first_index], labels[side][BASE]
        assert (base["first_tick"], base["first_action"], base["win"], base["score"]) == (
            old["tick"], old["action"], old["win"], old["score"])
        nominated, actions, work = choices[side]
        state = sources[side]
        costs = [state["work"][fixed_index], *[[a + b for a, b in zip(state["work"][first_index], w, strict=True)] for w in work]]
        states.append(dict(side=side, nominated=[BASE, *nominated], actions=[BASE, *actions], work=costs,
                           outcomes=[state["outcomes"][fixed_index], *(int(labels[side][a]["win"]) for a in actions)]))
    return states


def case_name(case):
    return f"followup-phase-transfer-{case['family']}-{case['seed']}-{case['opponent']}"


def evaluate(case, bank, prior, fixed_index, first_index):
    first = {state["side"]: state["actions"][first_index] for state in case["states"]}
    name = case_name(case)
    scout, short, full = (Path(f"{name}-{suffix}.tsv") for suffix in ("scout", "phase", "label"))
    menu, scout_cpu = phases.run(case, scout, first, ("--followup-features-only",), True)
    nominees = {side: preselect(scope, bank, prior) for side, scope in phases.requested(menu).items()}
    needed = {side: set(nominees[side]) | {BASE} for side in phases.SIDES}
    observations, preview_cpu = phases.run(case, short, first, (phases.order_flag(needed), "--followup-phases-only"), True)
    choices = choose_routes(menu, observations, bank, prior)
    accepted = {side: set(choices[side][1]) for side in phases.SIDES}
    labels, label_cpu = phases.run(case, full, first, (phases.order_flag(accepted),), True)
    states = verify_results(case, labels, observations, choices, fixed_index, first_index)
    cpu_seconds = dict(scout=scout_cpu, preview=preview_cpu, label=label_cpu)
    print(f"Completed {name} cpu_seconds={sum(cpu_seconds.values()):.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, cpu_seconds=cpu_seconds,
                tables={p.name: model.paired.digest(p) for p in (scout, short, full)})


def summarize(cases):
    states = [state for case in cases for state in case["states"]]
    points = {name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)}
    comparisons = {f"{name}/{control}": audit.compare(cases, name, control, MODES)
                   for name in MODES[4:] for control in ("fixed-first", "prior-80")}
    audit.adjust_holm(comparisons)
    return dict(games=len(states), points=points, comparisons=comparisons)


def inputs():
    source = json.loads(SOURCE.read_bytes())
    candidates = [case for case in source["cases"] if 20264501 <= case["seed"] <= 20264520]
    training = {c["seed"] for c in json.loads(fit.SOURCE.read_bytes())["cases"]}
    assert len(candidates) == 40 and len({c["seed"] for c in candidates}) == 20
    assert not training.intersection(c["seed"] for c in candidates)
    mode = tuple(source["modes"])
    fixed, first = (mode.index(name) for name in ("fixed-three", "ridge-slate"))
    prior = list(map(int, fit.PRIOR.read_text(encoding="ascii").strip().split(",")))
    trained = json.loads(FITTED.read_bytes())
    assert trained["margin"] == fit.MARGIN and trained["harm_cost"] == fit.HARM_COST
    return candidates, trained["weights"], prior, fixed, first


def report(cases):
    audit.normalize(cases, MODES)
    strata = {}
    for field in ("family", "deployment", "opponent", "mixed"):
        strata[field] = {str(key): summarize([case for case in cases if case[field] == key])
                         for key in sorted({case[field] for case in cases})}
    return dict(modes=MODES, overall=summarize(cases), strata=strata, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: model.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen second-route phase transfer inputs differ from the request")
    candidates, bank, prior, fixed, first = inputs()
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda c: evaluate(c, bank, prior, fixed, first), candidates))
    cpu = {name: sum(c["cpu_seconds"][name] for c in cases) for name in ("scout", "preview", "label")}
    result = dict(assets=frozen, cpu_seconds=cpu, **report(cases))
    overall = result["overall"]
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["phase-80"], "points": overall["points"], "cpu_seconds": cpu}), flush=True)


if __name__ == "__main__":
    main()
