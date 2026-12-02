"""Compare visible-context scores with the earlier action ratings on fresh battles."""

import csv
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
phase = import_module("score-contact-phase-split-v1")
export = import_module("score-contact-context-export-v1")
contact = phase.contact
FIT = contact.LAB / "close-opening/contact-context-fit-v1"
WEIGHTS = {"legacy": phase.WEIGHTS["shared"], "context": FIT / "shared.txt", "context-split": FIT / "split.txt"}
ASSETS = {"worker": export.WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(),
          "phase": phase.ASSETS["scorer"], "export": export.ASSETS["scorer"], "reader": contact.ASSETS["scorer"],
          "trainer": phase.ASSETS["trainer"], "fit": FIT / "fit-index.json", **WEIGHTS}
MODES = ("control", *WEIGHTS)
START = 20262721


def scopes():
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = START + 5 * approach + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (index + approach) % 2 == 0, opponent


def evaluate(family, seed, deployment, mixed, opponent, baseline, *, worker=export.WORKER, weights=WEIGHTS,
             expanded=False, threads=1):
    name = f"{'expanded-' if expanded else ''}{family}-{seed}-{opponent}"
    output = Path(f"live-{name}.tsv")
    arms = (baseline, *weights.values())
    command = [str(worker), "--probe-adaptive-contact", str(contact.MODEL), str(output), str(seed), "1",
               deployment, "--family", family, "--after-first-shot",
               *[f"--weights={weight}" for weight in arms]]
    if expanded:
        command.append("--expanded-menu")
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, name, threads=threads)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {2 * len(arms)}"
    prefix = "approach" if deployment == "approach" else "generated"
    groups = {"Allied": {}, "Enemy": {}}
    with output.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            assert row["arena"] == f"{prefix}_{family}_{seed}_00"
            values = json.loads(row["context"])
            assert len(values) == export.EXTRA and all(type(v) is int and abs(v) <= contact.FEATURE_SCALE for v in values)
            side = groups[row["side"]]
            policy = int(row["policy"])
            assert policy not in side
            side[policy] = row
    rows = []
    for side, policies in groups.items():
        assert set(policies) == set(range(len(arms)))
        outcomes = [int(policies[i]["win"]) for i in range(len(arms))]
        actions = [tuple(json.loads(policies[i]["action"])) for i in range(len(arms))]
        tick = int(policies[0]["tick"])
        assert actions[0] == contact.BASE and all(win in (-1, 0, 1) for win in outcomes)
        matches = {}
        for policy, action in enumerate(actions):
            row = policies[policy]
            assert int(row["tick"]) == tick and (tick > 0 or action == contact.BASE)
            stats = outcomes[policy], row["score"], row["features"], row["context"]
            assert matches.setdefault(action, stats) == stats
        results = dict(side=side, tick=tick, actions=actions, outcomes=outcomes)
        if expanded:
            menus = [policies[i]["menu"] for i in range(len(arms))]
            assert menus[0] == "standard" and set(menus) <= {"standard", "expanded"}
            results["menus"] = menus
        rows.append(results)
    case = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent,
                cpu_seconds=cpu, table=output.name, states=rows)
    Path(f"result-{name}.json").write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {name} cpu_seconds={cpu:.2f}", flush=True)
    return case


def summarize(cases):
    rows = [row for case in cases for row in case["states"]]
    return {name: phase.summarize(rows, index) for index, name in enumerate(MODES)}


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    baseline = Path("zero.txt")
    baseline.write_text(",".join(["0"] * contact.FEATURE_COUNT), encoding="ascii")
    cases = [evaluate(*case, baseline) for case in scopes()]
    policies = summarize(cases)
    strata = {name: summarize([case for case in cases if case[key] == name])
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    paired = {name: phase.paired_by_seed(cases, index) for index, name in enumerate(MODES) if index}
    report = dict(states=2 * len(cases), policies=policies, context_points=policies["context"]["points"],
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    Path("context-live-index.json").write_text(json.dumps(dict(**report, strata=strata, paired=paired, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
