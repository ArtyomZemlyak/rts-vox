"""Verify short learned pruning and the longer conventional control on new second routes."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
distill = import_module("score-contact-followup-distill-v1")
extension, long, audit, BASE = distill.extension, distill.long, distill.audit, distill.BASE
phases, LAB = long.phases, long.LAB
SOURCE = LAB / "runs/rts-vox-slate-repair-xfer-v1/nodes/node_0/contact-slate-repair-transfer-index.json"
FITTED = LAB / "runs/rts-vox-followup-distill-v1/nodes/node_0" / distill.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "fitted": FITTED, "training": extension.SOURCE,
          "selection": distill.ASSETS["scorer"], "worker": long.WORKER, "stock": phases.ASSETS["stock"],
          "audit": distill.ASSETS["audit"], "extension": extension.ASSETS["scorer"],
          "progressive": distill.ASSETS["progressive"], "phases": long.ASSETS["phases"]}
OUTPUT = "contact-followup-distill-transfer-index.json"
MODES = ("fixed-first", "continue", *distill.MODES)


def evaluate(case, weights, fixed_index, first_index):
    raw = SOURCE.parent / case["table"]
    assert long.paired.digest(raw) == case["sha256"]
    with raw.open(newline="", encoding="utf-8") as file:
        prior = {row["side"]: row for row in csv.DictReader(file, delimiter="\t") if int(row["policy"]) == first_index}
    old = {row["side"]: row for row in case["states"]}
    first = {side: old[side]["actions"][first_index] for side in phases.SIDES}
    name = f"followup-distill-{case['family']}-{case['seed']}-{case['opponent']}"
    scout, preview, raw = (Path(f"{name}-{suffix}.tsv") for suffix in ("scout", "preview", "label"))
    menu, scout_cpu = phases.run(case, scout, first, ("--followup-features-only",), True, worker=long.WORKER)
    needed = long.select(menu)
    flags = (phases.order_flag(needed), "--followup-phases-only", "--followup-checkpoints=160,320")
    measured, preview_cpu = phases.run(case, preview, first, flags, True, worker=long.WORKER)
    trials = {}
    for side in phases.SIDES:
        assert set(measured[side]) == needed[side]
        for action, row in measured[side].items():
            assert all(row[field] == menu[side][action][field] for field in phases.IDENTITY)
        trials[side] = distill.select_trials(extension.interpret(measured[side]), weights)
    accepted = {side: {BASE, *(a for a, _, _ in picks)} for side, picks in trials.items()}
    labels, label_cpu = phases.run(case, raw, first, (phases.order_flag(accepted),), True, worker=long.WORKER)
    states = []
    for side in phases.SIDES:
        control, base = prior[side], labels[side][BASE]
        assert (base["first_tick"], base["first_action"], base["win"], base["score"]) == (
            control["tick"], control["action"], control["win"], control["score"])
        assert set(labels[side]) == accepted[side]
        for action, row in labels[side].items():
            observed = dict(measured[side][action])
            for key in ("preview_trace", "exchange", "maneuver"):
                observed[key] = json.dumps(json.loads(observed[key])[:2])
            phases.verify(observed, row)
        earlier = old[side]["work"][first_index]
        work = [old[side]["work"][fixed_index], earlier]
        work.extend([a + b for a, b in zip(earlier, cost, strict=True)] for _, cost, _ in trials[side])
        states.append(dict(side=side, actions=[BASE, BASE, *(a for a, _, _ in trials[side])], work=work,
                           outcomes=[old[side]["outcomes"][fixed_index], int(base["win"]),
                                     *(int(labels[side][a]["win"]) for a, _, _ in trials[side])]))
    cpu = dict(scout=scout_cpu, preview=preview_cpu, label=label_cpu)
    print(f"Completed {name} cpu_seconds={sum(cpu.values()):.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, cpu_seconds=cpu,
                tables={p.name: long.paired.digest(p) for p in (scout, preview, raw)})


def summary(cases):
    states = [r for case in cases for r in case["states"]]
    points = {name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)}
    work = {name: sum(sum(row["work"][i][:3]) for row in states) for i, name in enumerate(MODES)}
    comparisons = {f"{arm}/{reference}": audit.compare(cases, arm, reference, MODES)
                   for arm, reference in (("fixed-160-1", "fixed-80"), ("fixed-160-1", "all-three-320"),
                                          ("distill-80-1", "fixed-80-1"), ("distill-80-1-guard", "fixed-80-1"),
                                          ("distill-80-1-guard", "fixed-160-1"), ("distill-80-1-guard", "fixed-first"))}
    audit.adjust_holm(comparisons)
    return dict(games=len(states), points=points, ticks=work, comparisons=comparisons)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen wide-route transfer inputs differ from the request")
    source = json.loads(SOURCE.read_bytes())
    cases = [c for c in source["cases"] if 20264441 <= c["seed"] <= 20264460]
    train = {r["seed"] for r in json.loads(extension.SOURCE.read_bytes())["cases"]}
    assert len(cases) == 40 and len({c["seed"] for c in cases}) == 20
    assert not train.intersection(c["seed"] for c in cases)
    fixed, first = (source["modes"].index(mode) for mode in ("fixed-three", "ridge-slate"))
    weights = json.loads(FITTED.read_bytes())["weights"]
    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(lambda c: evaluate(c, weights, fixed, first), cases))
    audit.normalize(results, MODES)
    overall = summary(results)
    strata = {field: {str(key): summary([case for case in results if case[field] == key])
                      for key in sorted({case[field] for case in results})}
              for field in ("family", "deployment", "opponent", "mixed")}
    cpu = {name: sum(c["cpu_seconds"][name] for c in results) for name in ("scout", "preview", "label")}
    result = dict(assets=frozen, modes=MODES, overall=overall, strata=strata, cpu_seconds=cpu, cases=results)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["distill-80-1-guard"], "points": overall["points"],
                      "cpu_seconds": cpu}), flush=True)


if __name__ == "__main__":
    main()
