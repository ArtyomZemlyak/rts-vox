"""Verify two-finalist budgets with saved shortlists and selective outcome replays."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-followup-distill-transfer-v1")
progressive = transfer.distill.progressive
extension, audit, BASE = transfer.extension, transfer.audit, transfer.BASE
phases, long, LAB = transfer.phases, transfer.long, transfer.LAB
SOURCE = LAB / "runs/rts-vox-followup-distill-xfer-v1/nodes/node_0" / transfer.OUTPUT
FITTED = LAB / "runs/rts-vox-followup-progressive-v1/nodes/node_0" / progressive.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "fitted": FITTED,
          "selection": Path(progressive.__file__).resolve(), "reader": Path(transfer.__file__).resolve(),
          "worker": long.WORKER, "stock": phases.ASSETS["stock"], "audit": transfer.ASSETS["audit"]}
OUTPUT = "contact-followup-two-finalists-index.json"
ARMS = ((False, 1), (False, 2), (True, 1), (True, 2))
MODES = (*transfer.MODES, "fixed-80-2", "fixed-160-2", "learned-80-2", "learned-160-2")


def files(case):
    paths = {}
    for kind in ("scout", "preview", "label"):
        filename, = (name for name in case["tables"] if name.endswith(f"-{kind}.tsv"))
        path = SOURCE.parent / filename
        paths[kind] = long.read_verified(path, case["tables"][filename])
    return paths


def verify_observations(side, observations, labels):
    for action, row in labels.items():
        old = observations[action]
        assert all(old[field] == row[field] for field in phases.IDENTITY), (side, action)
        first = dict(old)
        for key in ("preview_trace", "exchange", "maneuver"):
            first[key] = json.dumps(json.loads(old[key])[:2])
        phases.verify(first, row)


def evaluate(case, bank):
    old = files(case)
    trials = {}
    missing = {}
    for side in phases.SIDES:
        controls = old["scout"][side]
        shortlist = old["preview"][side]
        assert set(shortlist) == long.select(old["scout"])[side]
        assert all(row[field] == controls[a][field] for a, row in shortlist.items() for field in phases.IDENTITY)
        verify_observations(side, shortlist, old["label"][side])
        row = extension.interpret(shortlist)
        trials[side] = [progressive.decide(row, i, 2, bank, learned) for learned, i in ARMS]
        missing[side] = {a for a, _, _ in trials[side]} - set(old["label"][side])
    hashes = {}
    elapsed = 0.0
    labels = old["label"]
    if any(missing.values()):
        first = {side: json.loads(labels[side][BASE]["first_action"]) for side in phases.SIDES}
        name = f"two-finalists-{case['family']}-{case['seed']}-{case['opponent']}.tsv"
        path = Path(name)
        rows, elapsed = phases.run(case, path, first, (phases.order_flag(missing),), True, worker=long.WORKER)
        for side in phases.SIDES:
            assert set(rows[side]) == missing[side] | {BASE}
            assert rows[side][BASE] == labels[side][BASE]
            verify_observations(side, old["preview"][side], rows[side])
            labels[side].update(rows[side])
        hashes[name] = long.paired.digest(path)
    output = []
    for state in case["states"]:
        side = state["side"]
        picked = trials[side]
        earlier = state["work"][MODES.index("continue")]
        work = [*state["work"], *([a + b for a, b in zip(earlier, cost, strict=True)] for _, cost, _ in picked)]
        outcomes = [*state["outcomes"], *(int(labels[side][a]["win"]) for a, _, _ in picked)]
        output.append(dict(side=side, actions=[*state["actions"], *(a for a, _, _ in picked)], work=work,
                           outcomes=outcomes, finalists=[keys for _, _, keys in picked]))
    return dict(**{k: case[k] for k in phases.KEYS}, states=output, new_tables=hashes, cpu_seconds=elapsed,
                new_branches=sum(map(len, missing.values())))


def summarize(cases):
    states = [state for case in cases for state in case["states"]]
    points = {name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)}
    work = {name: sum(sum(row["work"][i][:3]) for row in states) for i, name in enumerate(MODES)}
    comparisons = {f"{arm}/{reference}": audit.compare(cases, arm, reference, MODES)
                   for arm, reference in (("fixed-80-2", "all-three-320"), ("fixed-160-2", "all-three-320"),
                                          ("fixed-80-2", "fixed-80-1"), ("fixed-160-2", "fixed-160-1"),
                                          ("learned-80-2", "fixed-80-2"), ("learned-160-2", "fixed-160-2"))}
    audit.adjust_holm(comparisons)
    return dict(points=points, ticks=work, comparisons=comparisons)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen two-finalist replays differ from the request")
    source = json.loads(SOURCE.read_bytes())
    assert tuple(source["modes"]) == transfer.MODES and len(source["cases"]) == 40
    bank = json.loads(FITTED.read_bytes())["weights"]
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda c: evaluate(c, bank), source["cases"]))
    audit.normalize(cases, MODES)
    overall = summarize(cases)
    summary = {field: sum(c[field] for c in cases) for field in ("new_branches", "cpu_seconds")}
    output = dict(assets=frozen, modes=MODES, overall=overall, cases=cases, **summary)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["learned-80-2"], "points": overall["points"], **summary}), flush=True)


if __name__ == "__main__":
    main()
