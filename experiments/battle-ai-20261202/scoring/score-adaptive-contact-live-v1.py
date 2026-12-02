"""Run a frozen learned contact policy on fresh maps using the live engine."""

import hashlib
import json
import sys
from csv import DictReader
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
common = import_module("score-adaptive-contact-v1")
WORKER = common.LAB / "scoring/train_battle_contact_first_shot_v3.exe"
WEIGHTS = common.LAB / "close-opening/adaptive-contact-live-v1.txt"
ASSETS = {"worker": WORKER, "stock": common.MODEL, "weights": WEIGHTS,
          "training": WEIGHTS.with_name("adaptive-contact-live-v1-training.json"),
          "scorer": Path(__file__).resolve(), "reader": common.ASSETS["scorer"],
          "trainer": common.ASSETS["trainer"], "moves": common.ASSETS["moves"]}
CASES = [(family, 20262541 + index + 5 * approach, deployment, (index + approach) % 2 == 0)
         for approach, deployment in enumerate(("close", "approach"))
         for index, family in enumerate(common.FAMILIES)]


def evaluate(family, seed, deployment, mixed, opponent, weight_path, label):
    tag = f"{family}-{seed}-{opponent}-{label}"
    output = Path(f"live-{tag}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(common.MODEL), str(output), str(seed), "1",
               deployment, "--family", family, f"--weights={weight_path}"]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = common.run_worker(command, tag)
    assert stdout.strip() == "ADAPTIVE_CONTACT 2 2"
    # The shared table reader requires a continuation row. Live mode returns one
    # action per side, so read those rows directly and compare them below.
    with output.open(newline="", encoding="utf-8") as file:
        rows = list(DictReader(file, delimiter="\t"))
    expected_prefix = "approach" if deployment == "approach" else "generated"
    assert {row["arena"] for row in rows} == {f"{expected_prefix}_{family}_{seed}_00"}
    assert len(rows) == 2 and {row["side"] for row in rows} == {"Allied", "Enemy"}
    print(f"Completed {tag} cpu_seconds={cpu:.2f}", flush=True)
    return {row["side"]: row for row in rows}, cpu


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * common.FEATURE_COUNT), encoding="ascii")
    results = []
    cpu_seconds = [0.0, 0.0]
    for family, seed, deployment, mixed in CASES:
        opponent = "v18" if mixed else "rules"
        params = family, seed, deployment, mixed, opponent
        control, control_cpu = evaluate(*params, zero, "control")
        model, model_cpu = evaluate(*params, WEIGHTS, "model")
        cpu_seconds[0] += control_cpu
        cpu_seconds[1] += model_cpu
        changes = []
        for side in sorted(model):
            a, b = control[side], model[side]
            assert a["arena"] == b["arena"] and a["tick"] == b["tick"]
            action = json.loads(b["action"])
            assert len(action) == 3 and action[0] in range(4)
            assert tuple(json.loads(a["action"])) == common.BASE
            first, second = int(a["win"]), int(b["win"])
            assert first in (-1, 0, 1) and second in (-1, 0, 1)
            if tuple(action) == common.BASE:
                assert a == b
            changes.append(dict(side=side, tick=int(b["tick"]), action=action, control=first, model=second))
        result = dict(family=family, seed=seed, deployment=deployment, opponent=opponent, mixed=mixed, states=changes)
        results.append(result)
        Path(f"result-{family}-{seed}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    states = [state for result in results for state in result["states"]]
    report = dict(states=len(states), base_points=mean((state["control"] + 1) / 2 for state in states),
                  model_points=mean((state["model"] + 1) / 2 for state in states),
                  gains=sum(state["model"] > state["control"] for state in states),
                  losses=sum(state["model"] < state["control"] for state in states),
                  applied=sum(state["action"][0] != 3 for state in states), cpu_seconds=cpu_seconds)
    Path("live-index.json").write_text(json.dumps(dict(**report, cases=results), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
