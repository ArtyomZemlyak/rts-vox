"""Compare a two-candidate forecast with the frozen model on fresh battles."""

import csv
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
phase = import_module("score-contact-phase-split-v1")
contact = phase.contact
WORKER = contact.LAB / "scoring/train_battle_contact_forecast_v1.exe"
WEIGHTS = phase.WEIGHTS["shared"]
MODES = ("control", "shared", "forecast")
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "weights": WEIGHTS,
          "scorer": Path(__file__).resolve(), "phase": phase.ASSETS["scorer"],
          "reader": contact.ASSETS["scorer"], "trainer": contact.ASSETS["trainer"],
          "moves": contact.ASSETS["moves"]}
START = 20262681


def scopes():
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = START + 5 * approach + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (index + approach) % 2 == 0, opponent


def play(case, weight_paths, forecast):
    family, seed, deployment, mixed, opponent = case
    name = f"{family}-{seed}-{opponent}-{'forecast' if forecast else 'controls'}"
    path = Path(f"live-{name}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--after-first-shot",
               *[f"--weights={weight}" for weight in weight_paths]]
    if forecast:
        command.append("--forecast-ticks=80")
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, name)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {2 * len(weight_paths)}"
    prefix = "approach" if deployment == "approach" else "generated"
    groups = {"Allied": {}, "Enemy": {}}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            assert row["arena"] == f"{prefix}_{family}_{seed}_00"
            policy = int(row.get("policy", "0"))
            side = groups[row["side"]]
            assert policy not in side
            side[policy] = row
    assert all(set(rows) == set(range(len(weight_paths))) for rows in groups.values())
    return groups, cpu


def compare(case, zero):
    family, seed, deployment, mixed, opponent = case
    controls, control_cpu = play(case, (zero, WEIGHTS), False)
    selected, forecast_cpu = play(case, (WEIGHTS,), True)
    rows = []
    for side in sorted(controls):
        baseline, direct, forecast = controls[side][0], controls[side][1], selected[side][0]
        choices = [tuple(json.loads(row["action"])) for row in (baseline, direct, forecast)]
        outcomes = [int(row["win"]) for row in (baseline, direct, forecast)]
        tick = int(baseline["tick"])
        assert baseline["tick"] == direct["tick"] == forecast["tick"] and choices[0] == contact.BASE
        assert all(win in (-1, 0, 1) for win in outcomes)
        for row, choice in zip((direct, forecast), choices[1:], strict=True):
            assert choice == contact.BASE or (len(choice) == 3 and choice[0] in range(len(contact.ACTIONS)))
            if choice == contact.BASE:
                assert row["win"] == baseline["win"] and row["score"] == baseline["score"]
        if choices[1] == choices[2]:
            assert direct["win"] == forecast["win"] and direct["score"] == forecast["score"]
        rows.append(dict(side=side, tick=tick, actions=choices, outcomes=outcomes))
    result = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent,
                  cpu_seconds=[control_cpu, forecast_cpu], states=rows)
    Path(f"result-{family}-{seed}-{opponent}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {family}-{seed}-{opponent} cpu_seconds={control_cpu:.2f}/{forecast_cpu:.2f}", flush=True)
    return result


def summarize(cases):
    states = [row for case in cases for row in case["states"]]
    return {name: phase.summarize(states, index) for index, name in enumerate(MODES)}


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * contact.FEATURE_COUNT), encoding="ascii")
    cases = [compare(case, zero) for case in scopes()]
    policies = summarize(cases)
    strata = {name: summarize([case for case in cases if case[key] == name])
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    report = dict(states=2 * len(cases), policies=policies, forecast_points=policies["forecast"]["points"],
                  cpu_seconds=[sum(case["cpu_seconds"][i] for case in cases) for i in range(2)])
    Path("select-forecast-index.json").write_text(json.dumps(dict(**report, strata=strata, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
