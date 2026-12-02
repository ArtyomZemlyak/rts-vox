"""Measure learned waiting between two late-contact decision windows."""

import csv
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
phase = import_module("score-contact-phase-split-v1")
contact = phase.contact
WORKER = contact.LAB / "scoring/train_battle_contact_staged_v1.exe"
FIT = contact.LAB / "close-opening/contact-staged-fit-v1"
WEIGHTS = {name: FIT / f"{name}.txt" for name in ("early", "late", "staged")}
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(),
          "phase": phase.ASSETS["scorer"], "reader": contact.ASSETS["scorer"],
          "trainer": contact.SCRIPTS / "train_contact_timing.py", "fit": FIT / "fit-index.json", **WEIGHTS}
MODES = ("control", "early", "retry", "staged")
START = 20262811
DELAY = 40


def scopes():
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = START + 5 * approach + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (index + approach) % 2 != 0, opponent


def play(case, weight_paths, after, label):
    family, seed, deployment, mixed, opponent = case
    name = f"{family}-{seed}-{opponent}-{label}"
    path = Path(f"live-{name}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--after-first-shot",
               *[f"--weights={weight}" for weight in weight_paths]]
    if after:
        command.append(f"--late-weights={after}")
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, name)
    expected_arms = set(range(len(weight_paths)))
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {2 * len(expected_arms)}"
    prefix = "approach" if deployment == "approach" else "generated"
    sides = {"Allied": {}, "Enemy": {}}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            policy = int(row.get("policy", "0"))
            assert row["arena"] == f"{prefix}_{family}_{seed}_00"
            assert policy not in sides[row["side"]]
            sides[row["side"]][policy] = row
    assert all(set(rows) == expected_arms for rows in sides.values())
    return sides, cpu


def evaluate(case, zero):
    family, seed, deployment, mixed, opponent = case
    initial, initial_cpu = play(case, (zero, WEIGHTS["early"]), None, "initial")
    retry, retry_cpu = play(case, (WEIGHTS["early"],), WEIGHTS["late"], "retry")
    staged, staged_cpu = play(case, (WEIGHTS["staged"],), WEIGHTS["late"], "staged")
    rows = []
    for side in sorted(initial):
        control, early = initial[side][0], initial[side][1]
        arms = control, early, retry[side][0], staged[side][0]
        actions = [tuple(json.loads(row["action"])) for row in arms]
        outcomes = [int(row["win"]) for row in arms]
        ticks = [int(row["tick"]) for row in arms]
        first = ticks[0]
        assert actions[0] == contact.BASE and ticks[1] == first
        assert all(win in (-1, 0, 1) for win in outcomes)
        final = {}
        for action, tick, win, row in zip(actions, ticks, outcomes, arms, strict=True):
            assert action == contact.BASE or (len(action) == 3 and action[0] in range(len(contact.ACTIONS)))
            assert tick == first or (first > 0 and tick >= first + DELAY and action != contact.BASE)
            assert (win, row["score"]) == final.setdefault((tick, action), (win, row["score"]))
        if actions[1] != contact.BASE:
            assert ticks[2] == ticks[1] and actions[2] == actions[1]
        rows.append(dict(side=side, tick=first, ticks=ticks, actions=actions, outcomes=outcomes))
    result = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent,
                  cpu_seconds=[initial_cpu, retry_cpu, staged_cpu], states=rows)
    Path(f"result-{family}-{seed}-{opponent}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {family}-{seed}-{opponent} cpu_seconds={initial_cpu:.2f}/{retry_cpu:.2f}/{staged_cpu:.2f}", flush=True)
    return result


def summarize(cases):
    rows = [row for case in cases for row in case["states"]]
    return {name: phase.summarize(rows, index) for index, name in enumerate(MODES)}


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * contact.FEATURE_COUNT), encoding="ascii")
    cases = [evaluate(case, zero) for case in scopes()]
    policies = summarize(cases)
    strata = {name: summarize([case for case in cases if case[key] == name])
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    rows = [row for case in cases for row in case["states"]]
    report = dict(states=len(rows), policies=policies, staged_points=policies["staged"]["points"],
                  delayed={mode: sum(row["ticks"][i] > row["tick"] for row in rows) for i, mode in enumerate(MODES)},
                  cpu_seconds=[sum(case["cpu_seconds"][i] for case in cases) for i in range(3)])
    Path("staged-index.json").write_text(json.dumps(dict(**report, strata=strata, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
