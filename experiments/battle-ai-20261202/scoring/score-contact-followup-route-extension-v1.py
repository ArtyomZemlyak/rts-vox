"""Replay a complete fixed follow-up slate to 320 ticks using recorded outcomes."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
phases = import_module("score-contact-followup-phases-v1")
BASE, paired, LAB = phases.BASE, phases.paired, phases.LAB
SOURCE = LAB / "runs/rts-vox-followup-phases-v1/nodes/node_0" / phases.OUTPUT
OVERLAP = LAB / "runs/rts-vox-followup-horizon-v1/nodes/node_0" / phases.horizons.OUTPUT
WORKER = LAB / "scoring/train_battle_contact_route_extension_v1.exe"
ASSETS = {"scorer": Path(__file__).resolve(), "phases": Path(phases.__file__).resolve(),
          "source": SOURCE, "long_overlap": OVERLAP, "worker": WORKER, "stock": phases.ASSETS["stock"]}
OUTPUT = "contact-followup-route-extension-index.json"
SAMPLES = (40, 80, 160, 320)


def sources():
    cases = json.loads(SOURCE.read_bytes())["cases"]
    longer = {paired.case_key(c): c for c in json.loads(OVERLAP.read_bytes())["cases"]}
    assert len(cases) == 80 and sum(c["cohort"] == "current" for c in cases) == len(longer) == 40
    for case in cases:
        yield case, longer.get(paired.case_key(case)) if case["cohort"] == "current" else None


def select(rows):
    return {side: {BASE, *sorted(a for a in rows[side] if a[0] == 1)[:3]} for side in phases.SIDES}


def read_verified(path, sha256):
    assert paired.digest(path) == sha256, path
    return phases.horizons.load_table(path)


def verify(observation, prefix, label, overlap):
    assert set(observation) == set(prefix)
    trace = json.loads(observation["preview_trace"])
    for key in ("preview_trace", "exchange", "maneuver"):
        recent = json.loads(observation[key])
        initial = json.loads(prefix[key])
        assert recent[:2] == initial
        assert len(recent) == (4 if initial else 0)
    for key in phases.IDENTITY:
        assert observation[key] == prefix[key] == label[key]
    phases.verify(prefix, label)
    if overlap is not None:
        assert trace[1:] == json.loads(overlap["preview_trace"])
    if trace:
        assert all(len(entry) == 9 and 0 <= entry[0] <= cap for entry, cap in zip(trace, SAMPLES, strict=True))
        assert all(a[0] <= b[0] for a, b in zip(trace, trace[1:]))
        for sample in trace:
            if min(sample[4:6]) == 0:
                assert sample[1] == int(label["win"])


def evaluate(job):
    case, long_case = job
    original = SOURCE.parent / case["table"]
    earlier = read_verified(original, case["sha256"])
    labels = read_verified(Path(case["original"]), case["original_sha256"])
    first = {side: json.loads(earlier[side][BASE]["first_action"]) for side in phases.SIDES}
    needed = select(earlier)
    path = Path(f"extended-{case['table']}")
    flags = (phases.order_flag(needed), "--followup-phases-only", "--followup-checkpoints=160,320")
    measured, elapsed = phases.run(case, path, first, flags, after_continue=case["cohort"] == "current", worker=WORKER)
    overlap = read_verified(OVERLAP.parent / long_case["table"], long_case["sha256"]) if long_case else {}
    states = []
    for side in phases.SIDES:
        assert set(measured[side]) == needed[side]
        for action, row in measured[side].items():
            verify(row, earlier[side][action], labels[side][action], overlap.get(side, {}).get(action))
        values = {a: int(labels[side][a]["win"]) for a in needed[side]}
        states.append(dict(side=side, routes=len(values) - 1, overlaps=len(needed[side].intersection(overlap.get(side, {}))),
                           baseline=values[BASE], improved=sum(p > values[BASE] for p in values.values()),
                           worsened=sum(p < values[BASE] for p in values.values()), best=max(values.values())))
    print(f"Completed {path.stem} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(case, **{"phase_table": case["table"], "phase_sha256": case["sha256"],
                        "table": path.name, "sha256": paired.digest(path), "cpu_seconds": elapsed, "states": states})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {name: paired.digest(path) for name, path in ASSETS.items()}:
        raise ValueError("Frozen wide-route extension inputs differ from the request")
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(evaluate, sources()))
    states = [state for case in cases for state in case["states"]]
    summary = {field: sum(row[field] for row in states) for field in ("routes", "overlaps", "improved", "worsened")}
    summary.update(tables=len(cases), states=len(states), cpu_seconds=sum(c["cpu_seconds"] for c in cases))
    result = dict(assets=frozen, checkpoints=SAMPLES, summary=summary, cases=cases)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["routes"], **summary}), flush=True)


if __name__ == "__main__":
    main()
