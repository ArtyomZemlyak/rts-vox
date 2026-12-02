"""Compare before-shot and after-shot contact decisions on the same starts."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
common = import_module("score-adaptive-contact-v1")
WORKER = common.LAB / "scoring/train_battle_contact_first_shot_v3.exe"
ASSETS = {"worker": WORKER, "stock": common.MODEL, "scorer": Path(__file__).resolve(),
          "reader": common.ASSETS["scorer"], "trainer": common.ASSETS["trainer"], "moves": common.ASSETS["moves"]}
CASES = [(family, 20262521 + index, "close" if index % 2 == 0 else "approach")
         for index, family in enumerate(common.FAMILIES)]


def match_table(family, seed, deployment, after_shot):
    tag = f"{family}-{seed}-{'after' if after_shot else 'first'}"
    path = Path(f"timing-{tag}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(common.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--mixed-armies", "--self-play"]
    if after_shot:
        command.append("--after-first-shot")
    stdout, cpu = common.run_worker(command, tag)
    prefix = "approach" if deployment == "approach" else "generated"
    rows = common.load_trials(path, f"{prefix}_{family}_{seed}_00")
    assert int(stdout.strip().removeprefix("ADAPTIVE_CONTACT 2 ")) == sum(map(len, rows.values()))
    print(f"Completed {tag} {sum(map(len, rows.values()))} outcomes cpu_seconds={cpu:.2f}", flush=True)
    return rows, cpu


def compare(family, seed, deployment):
    first, first_cpu = match_table(family, seed, deployment, False)
    after, after_cpu = match_table(family, seed, deployment, True)
    states = []
    for side in sorted(first):
        start = first[side][common.BASE]
        later = after[side][common.BASE]
        assert start[1:] == later[1:], (family, seed, side, start, later)
        assert later[0] == -1 or later[0] >= max(1, start[0])
        before_best = max(row[1] for row in first[side].values())
        after_best = max(row[1] for row in after[side].values())
        states.append(dict(side=side, baseline=start[1], ticks=[start[0], later[0]],
                           alternatives=[len(first[side]) - 1, len(after[side]) - 1],
                           best=[before_best, after_best]))
    case = dict(family=family, seed=seed, deployment=deployment, cpu_seconds=[first_cpu, after_cpu], states=states)
    Path(f"result-{family}-{seed}.json").write_text(json.dumps(case, indent=2), encoding="utf-8")
    return case


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    cases = [compare(*case) for case in CASES]
    states = [state for case in cases for state in case["states"]]
    points = lambda outcomes: mean((outcome + 1) / 2 for outcome in outcomes)
    report = dict(states=len(states), base_points=points(state["baseline"] for state in states),
                  first_ceiling=points(state["best"][0] for state in states),
                  after_ceiling=points(state["best"][1] for state in states),
                  combined_ceiling=points(max(state["best"]) for state in states),
                  eligible_after=sum(state["alternatives"][1] > 0 for state in states),
                  only_after=sum(state["best"][1] > state["best"][0] for state in states))
    Path("timing-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
