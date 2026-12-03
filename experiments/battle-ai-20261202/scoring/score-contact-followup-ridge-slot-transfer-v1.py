"""Verify whole-slate and learned slot choices on another set of Ridge starts."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
slot = import_module("score-contact-followup-ridge-slot-fit-v1")
slate, ridge, expanded, audit, BASE, LAB = slot.slate, slot.ridge, slot.expanded, slot.audit, slot.BASE, slot.LAB
phases, long = ridge.phases, ridge.long
SOURCE = LAB / "runs/rts-vox-slate-repair-xfer-v1/nodes/node_0/contact-slate-repair-transfer-index.json"
SLOT = LAB / "runs/rts-vox-followup-ridge-slot-fit-v1/nodes/node_0" / slot.OUTPUT
SLATE = LAB / "runs/rts-vox-followup-slate-fit-v2/nodes/node_0" / slate.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "slot_weights": SLOT, "slate_weights": SLATE,
          "slot_training": slot.SOURCE, "slate_training": slate.SOURCE, "slot": Path(slot.__file__).resolve(),
          "slate": Path(slate.__file__).resolve(), "prior": expanded.PRIOR, "worker": expanded.WORKER,
          "stock": phases.ASSETS["stock"], "audit": slate.ASSETS["audit"]}
OUTPUT = "contact-followup-ridge-slot-transfer-index.json"
MODES = ("fixed-first", "continue", *slot.MODES, "whole-net", "whole-anchor")


def choose_slates(menu, prior, slot_weights, slate_weights):
    fixed = tuple(sorted(a for a in menu if a[0] == 1)[:3])
    vectors, supports = slot.nominations(menu, fixed, prior)
    replacements = slot.select(vectors, supports, slot_weights)
    slots = [(*fixed[:2], a) if a is not None else fixed for a in replacements]
    alternatives, support, fixed = slate.plan_features(menu, set(menu) - {BASE}, fixed, prior)
    all_slates = slate.choices(dict(features=alternatives, support=support, fixed=fixed), slate_weights)
    return (*slots, all_slates[slate.MODES.index("slate-net")], all_slates[slate.MODES.index("slate-anchor")])


def evaluate(case, prior, slot_weights, slate_weights, fixed_index, first_index):
    raw = SOURCE.parent / case["table"]
    assert long.paired.digest(raw) == case["sha256"]
    with raw.open(newline="", encoding="utf-8") as file:
        refs = {row["side"]: row for row in csv.DictReader(file, delimiter="\t") if int(row["policy"]) == first_index}
    old = {row["side"]: row for row in case["states"]}
    first = {side: old[side]["actions"][first_index] for side in phases.SIDES}
    name = f"ridge-slot-{case['seed']}-{case['opponent']}"
    scout, preview, label = (Path(f"{name}-{suffix}.tsv") for suffix in ("scout", "preview", "label"))
    menu, scout_cpu = phases.run(case, scout, first, ("--followup-features-only",), True, worker=expanded.WORKER)
    slates = {side: choose_slates(menu[side], prior, slot_weights, slate_weights) for side in phases.SIDES}
    needed = {side: {BASE}.union(*candidates) for side, candidates in slates.items()}
    flags = (phases.order_flag(needed), "--followup-phases-only", "--followup-checkpoints=160,320")
    measured, preview_cpu = phases.run(case, preview, first, flags, True, worker=expanded.WORKER)
    trials = {}
    for side in phases.SIDES:
        assert set(measured[side]) == needed[side]
        assert all(row[field] == menu[side][action][field] for action, row in measured[side].items() for field in phases.IDENTITY)
        root, routes = slate.snapshots(measured[side])
        trials[side] = [ridge.choose(root, routes, keys) for keys in slates[side]]
    accepted = {side: {BASE, *(a for a, _, _ in picks)} for side, picks in trials.items()}
    labels, label_cpu = phases.run(case, label, first, (phases.order_flag(accepted),), True, worker=expanded.WORKER)
    states = []
    for side in phases.SIDES:
        expected, base = refs[side], labels[side][BASE]
        assert (base["first_tick"], base["first_action"], base["win"], base["score"]) == (
            expected["tick"], expected["action"], expected["win"], expected["score"])
        assert set(labels[side]) == accepted[side]
        for action, row in labels[side].items():
            expanded.verify_extension(measured[side][action], row)
        earlier = old[side]["work"][first_index]
        work = [old[side]["work"][fixed_index], earlier]
        work.extend([a + b for a, b in zip(earlier, cost, strict=True)] for _, cost, _ in trials[side])
        states.append(dict(side=side, actions=[BASE, BASE, *(a for a, _, _ in trials[side])], work=work,
                           slates=[[], [], *slates[side]], outcomes=[old[side]["outcomes"][fixed_index], int(base["win"]),
                                    *(int(labels[side][a]["win"]) for a, _, _ in trials[side])]))
    cpu = dict(scout=scout_cpu, preview=preview_cpu, label=label_cpu)
    print(f"Completed {name} cpu_seconds={sum(cpu.values()):.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, cpu_seconds=cpu,
                tables={p.name: long.paired.digest(p) for p in (scout, preview, label)})


def summarize(results):
    states = [r for case in results for r in case["states"]]
    control = "fixed-160-2"
    comparisons = {name: audit.compare(results, name, control, MODES) for name in MODES if name != control}
    audit.adjust_holm({name: comparisons[name] for name in MODES[4:]})
    return dict(games=len(states), points={name: mean((row["outcomes"][i] + 1) / 2 for row in states)
                                          for i, name in enumerate(MODES)},
                ticks={name: sum(sum(row["work"][i][:3]) for row in states) for i, name in enumerate(MODES)},
                changed={name: sum(set(r["slates"][i]) != set(r["slates"][2]) for r in states)
                         for i, name in enumerate(MODES) if i >= 2}, comparisons=comparisons)


def cases():
    source = json.loads(SOURCE.read_bytes())
    rows = [c for c in source["cases"] if 20264461 <= c["seed"] <= 20264468]
    assert len(rows) == 16 and {c["family"] for c in rows} == {"ridge"} and len({c["seed"] for c in rows}) == 8
    for seed in range(20264461, 20264469):
        assert {c["opponent"] for c in rows if c["seed"] == seed} == {"rules", "v18"}
    return rows, tuple(source["modes"])


def models():
    a = json.loads(SLOT.read_bytes())
    b = json.loads(SLATE.read_bytes())
    assert tuple(a["margins"]) == slot.MARGINS and b["threshold"] == slate.THRESHOLD and b["harm_cost"] == slate.HARM_COST
    return a["weights"], b["weights"]


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen Ridge slot transfer inputs differ from the request")
    rows, modes = cases()
    trained = {c["seed"] for p in (slot.SOURCE, slate.SOURCE) for c in json.loads(p.read_bytes())["cases"]}
    assert not trained.intersection(c["seed"] for c in rows)
    fixed, first = (modes.index(name) for name in ("fixed-three", "ridge-slate"))
    slot_weights, slate_weights = models()
    prior = list(map(int, expanded.PRIOR.read_text(encoding="ascii").strip().split(",")))
    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(lambda c: evaluate(c, prior, slot_weights, slate_weights, fixed, first), rows))
    audit.normalize(results, MODES)
    total = summarize(results)
    cpu = {name: sum(c["cpu_seconds"][name] for c in results) for name in ("scout", "preview", "label")}
    output = dict(assets=frozen, modes=MODES, total=total, cases=results, cpu_seconds=cpu)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": total["points"]["ridge-preference"], "points": total["points"], "cpu_seconds": cpu}), flush=True)


if __name__ == "__main__":
    main()
