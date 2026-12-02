"""Compare a frozen policy at first sight and after the first shot on fresh games."""

import hashlib
import json
import sys
from csv import DictReader
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
live = import_module("score-adaptive-contact-live-v1")
common = live.common
ASSETS = {**{key: path for key, path in live.ASSETS.items() if key != "scorer"},
          "scorer": Path(__file__).resolve(), "live_scorer": live.ASSETS["scorer"]}
CASES = [(family, 20262561 + index + 5 * approach, deployment, (index + approach) % 2 == 0)
         for approach, deployment in enumerate(("close", "approach"))
         for index, family in enumerate(common.FAMILIES)]


def after_first_shot(params):
    family, seed, deployment, mixed, opponent = params
    name = f"{family}-{seed}-{opponent}-after"
    path = Path(f"live-{name}.tsv")
    cmd = [str(live.WORKER), "--probe-adaptive-contact", str(common.MODEL), str(path), str(seed), "1",
           deployment, "--family", family, f"--weights={live.WEIGHTS}", "--after-first-shot"]
    if mixed:
        cmd.append("--mixed-armies")
    if opponent == "v18":
        cmd.append("--self-play")
    stdout, cpu = common.run_worker(cmd, name)
    assert stdout.strip() == "ADAPTIVE_CONTACT 2 2"
    with path.open(newline="", encoding="utf-8") as file:
        rows = list(DictReader(file, delimiter="\t"))
    assert len(rows) == 2 and {row["side"] for row in rows} == {"Allied", "Enemy"}
    print(f"Completed {name} cpu_seconds={cpu:.2f}", flush=True)
    return {row["side"]: row for row in rows}, cpu


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * common.FEATURE_COUNT), encoding="ascii")
    cases = []
    for family, seed, deployment, mixed in CASES:
        opponent = "v18" if mixed else "rules"
        params = family, seed, deployment, mixed, opponent
        baseline, base_cpu = live.evaluate(*params, zero, "control")
        early, early_cpu = live.evaluate(*params, live.WEIGHTS, "first")
        late, late_cpu = after_first_shot(params)
        states = []
        for side in sorted(baseline):
            rows = [arm[side] for arm in (baseline, early, late)]
            assert len({row["arena"] for row in rows}) == 1
            assert rows[0]["tick"] == rows[1]["tick"]
            ticks = [int(row["tick"]) for row in rows]
            assert ticks[-1] == -1 or ticks[-1] >= max(1, ticks[0])
            outcomes = [int(row["win"]) for row in rows]
            assert all(win in (-1, 0, 1) for win in outcomes)
            actions = [json.loads(row["action"]) for row in rows]
            assert tuple(actions[0]) == common.BASE
            for row, action in zip(rows[1:], actions[1:], strict=True):
                if tuple(action) == common.BASE:
                    assert row["win"] == rows[0]["win"] and row["score"] == rows[0]["score"]
            states.append(dict(side=side, ticks=ticks, outcomes=outcomes, actions=actions))
        case = dict(family=family, seed=seed, deployment=deployment, opponent=opponent, mixed=mixed,
                    cpu_seconds=[base_cpu, early_cpu, late_cpu], states=states)
        Path(f"result-{family}-{seed}.json").write_text(json.dumps(case, indent=2), encoding="utf-8")
        cases.append(case)
    states = [state for case in cases for state in case["states"]]
    scores = [mean((state["outcomes"][index] + 1) / 2 for state in states) for index in range(3)]
    report = dict(states=len(states), base_points=scores[0], first_points=scores[1], after_points=scores[2],
                  gains=sum(state["outcomes"][2] > state["outcomes"][1] for state in states),
                  losses=sum(state["outcomes"][2] < state["outcomes"][1] for state in states))
    Path("trial-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
