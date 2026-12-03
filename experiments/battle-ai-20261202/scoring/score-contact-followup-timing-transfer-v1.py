"""Verify the frozen 120-tick delay on different starts in every map family."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
timing = import_module("score-contact-followup-timing-v1")
extension = import_module("score-contact-followup-extension-fit-v1")
long, phases, BASE = timing.long, timing.phases, timing.BASE
SOURCE = extension.SOURCE
TRAIN = long.LAB / "runs/rts-vox-followup-timing-v1/nodes/node_0" / timing.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "calibration": TRAIN,
          "timing_reader": timing.ASSETS["scorer"], "extension": extension.ASSETS["scorer"],
          **{key: timing.ASSETS[key] for key in ("worker", "stock", "audit", "selection", "plan_reader")}}
OUTPUT = "contact-followup-timing-transfer-index.json"


def cases():
    archived = json.loads(SOURCE.read_bytes())["cases"]
    selected = [c for c in archived if c["cohort"] == "current"]
    trained = {c["seed"] for c in json.loads(TRAIN.read_bytes())["cases"]}
    assert len(selected) == 40 and len({c["seed"] for c in selected}) == 20
    assert trained.isdisjoint(c["seed"] for c in selected)
    for seed in {c["seed"] for c in selected}:
        assert sorted(c["opponent"] for c in selected if c["seed"] == seed) == ["rules", "v18"]
    return selected


def evaluate(case):
    observations = long.read_verified(SOURCE.parent / case["table"], case["sha256"])
    truth = long.read_verified(Path(case["original"]), case["original_sha256"])
    first = {side: json.loads(observations[side][BASE]["first_action"]) for side in phases.SIDES}
    delayed, tables, cpu = timing.later(case, first)
    states = []
    for side in phases.SIDES:
        prior = observations[side]
        control = truth[side][BASE]
        assert all(prior[BASE][key] == control[key] for key in phases.IDENTITY)
        old, old_work, _ = timing.plan.second.progressive.decide(extension.interpret(prior), 2, 2, (), False)
        expected = dict(tick=control["first_tick"], action=control["first_action"], win=control["win"], score=control["score"])
        later, work, final, points = timing.plan.fixed_result(delayed[side], expected)
        old_points = int(truth[side][old]["win"])
        ticks = [int(prior[BASE]["tick"]), int(delayed[side][BASE]["tick"])]
        if ticks[1] >= 0:
            assert ticks[1] >= int(control["first_tick"]) + timing.LATE
        states.append(dict(side=side, first_action=first[side], second_tick=ticks,
                           actions=[BASE, old, later, later if points > old_points else old],
                           work=[[0] * 5, old_work, work, work if points > old_points else old_work],
                           outcomes=[int(control["win"]), old_points, points, max(points, old_points)], finalists=final))
    print(f"Completed {case['seed']}-{case['opponent']} transfer={timing.LATE} cpu_seconds={cpu:.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, tables=tables, cpu_seconds=cpu)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen delay transfer inputs differ from the request")
    with ThreadPoolExecutor(max_workers=3) as pool:
        checked = list(pool.map(evaluate, cases()))
    summary = timing.summarize(checked)
    result = dict(assets=frozen, modes=timing.MODES, summary=summary, cases=checked,
                  cpu_seconds=sum(c["cpu_seconds"] for c in checked))
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["points"][timing.MODES[2]], "points": summary["points"],
                      "cpu_seconds": result["cpu_seconds"]}), flush=True)


if __name__ == "__main__":
    main()
