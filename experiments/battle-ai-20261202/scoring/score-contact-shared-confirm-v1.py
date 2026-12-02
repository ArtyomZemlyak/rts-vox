"""Replicate the selected late-contact policy on fresh matched starts."""

import csv
import hashlib
import json
import sys
from collections import Counter
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
phase = import_module("score-contact-phase-split-v1")
contact = phase.contact
MODEL = phase.WEIGHTS["shared"]
ASSETS = {"worker": phase.WORKER, "stock": contact.MODEL, "weights": MODEL,
          "scorer": Path(__file__).resolve(), "phase": phase.ASSETS["scorer"],
          "reader": contact.ASSETS["scorer"], "trainer": contact.ASSETS["trainer"],
          "moves": contact.ASSETS["moves"]}
START = 20262641


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = START + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + approach + index) % 2 == 0, opponent


def evaluate(family, seed, deployment, mixed, opponent, baseline):
    tag = f"{family}-{seed}-{opponent}"
    path = Path(f"confirmation-{tag}.tsv")
    command = [str(phase.WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--after-first-shot", f"--weights={baseline}", f"--weights={MODEL}"]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, tag)
    assert stdout.strip() == "ADAPTIVE_CONTACT 2 4"
    expected_prefix = "approach" if deployment == "approach" else "generated"
    groups = {"Allied": {}, "Enemy": {}}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            side = groups[row["side"]]
            arm = int(row["policy"])
            assert arm in (0, 1) and arm not in side
            assert row["arena"] == f"{expected_prefix}_{family}_{seed}_00"
            side[arm] = row
    rows = []
    for side, arms in groups.items():
        assert set(arms) == {0, 1}
        control, model = arms[0], arms[1]
        actions = tuple(json.loads(control["action"])), tuple(json.loads(model["action"]))
        outcomes = int(control["win"]), int(model["win"])
        tick = int(control["tick"])
        assert control["tick"] == model["tick"] and actions[0] == contact.BASE
        assert actions[1] == contact.BASE or (len(actions[1]) == 3 and actions[1][0] in range(len(contact.ACTIONS)))
        assert all(win in (-1, 0, 1) for win in outcomes)
        assert tick > 0 or (tick == -1 and actions[1] == contact.BASE)
        if actions[1] == contact.BASE:
            assert control["score"] == model["score"] and outcomes[0] == outcomes[1]
        rows.append(dict(side=side, tick=tick, actions=actions, outcomes=outcomes))
    result = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent,
                  cpu_seconds=cpu, table=path.name, states=rows)
    Path(f"result-{tag}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {tag} cpu_seconds={cpu:.2f}", flush=True)
    return result


def paired_test(cases):
    seeds = Counter()
    for case in cases:
        seeds[case["seed"]] += sum(row["outcomes"][1] - row["outcomes"][0] for row in case["states"])
    distribution = {0: 1}
    for delta in seeds.values():
        next_distribution = Counter()
        for value, count in distribution.items():
            next_distribution[value + delta] += count
            next_distribution[value - delta] += count
        distribution = next_distribution
    observed = sum(seeds.values())
    return sum(count for value, count in distribution.items() if value >= observed) / 2 ** len(seeds)


def stats(cases):
    rows = [row for case in cases for row in case["states"]]
    return dict(control=phase.summarize(rows, 0), model=phase.summarize(rows, 1))


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    baseline = Path("zero.txt")
    baseline.write_text(",".join(["0"] * contact.FEATURE_COUNT), encoding="ascii")
    cases = [evaluate(*case, baseline) for case in scopes()]
    strata = {name: stats([case for case in cases if case[key] == name])
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    summary = stats(cases)
    report = dict(states=2 * len(cases), base_points=summary["control"]["points"], model_points=summary["model"]["points"],
                  exact_one_sided_p=paired_test(cases), summary=summary, strata=strata)
    Path("confirmation-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps({key: report[key] for key in ("states", "base_points", "model_points", "exact_one_sided_p")}), flush=True)


if __name__ == "__main__":
    main()
