"""Verify wider RTS shortlists with early stopping on new map seeds."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
equal = import_module("score-contact-forecast-equal-horizon-v1")
early, contact = equal.early, equal.contact
budget = early.budget
WORKER = equal.WORKER
STOP = "--forecast-stop-gain=24"
EXTENSION = equal.EXTENSION
WEIGHTS = f"--weights={early.GATED}"
ARMS = {
    "gated-two": (2, (WEIGHTS, EXTENSION)),
    "fixed-three-stop": (3, (STOP, EXTENSION)),
    "gated-three-stop": (3, (WEIGHTS, STOP, EXTENSION)),
    "gated-four-stop": (4, (WEIGHTS, STOP, EXTENSION)),
}
MODES = ("control", "legacy", *ARMS)
ASSETS = {**equal.ASSETS, "scorer": Path(__file__).resolve(), "equal": Path(equal.__file__).resolve()}


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = 20263081 + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + index + approach) % 2 == 0, opponent


def evaluate(scope, zero, arms=ARMS, *, worker=WORKER, prefix="adaptive-cap"):
    reference = early.compare.evaluate(*scope, zero, worker=worker, weights={"legacy": budget.LEGACY}, threads=2)
    cpu = {"control+legacy": reference.pop("cpu_seconds")}
    for row in reference["states"]:
        row.update(menus=["standard", "standard"], work=[[0] * 5, [0] * 5], extended=[0, 0])
    for mode, (limit, flags) in arms.items():
        sides, cpu[mode] = budget.forecast(scope, mode, (f"--forecast-limit={limit}", *flags),
                                          worker=worker, statistics=True, threads=2)
        for row in reference["states"]:
            candidate = sides[row["side"]]
            assert row["tick"] == candidate["tick"] and candidate["outcome"] in (-1, 0, 1)
            work = candidate["work"]
            assert work[1] == work[3] == 0 and work[4] <= limit
            if candidate["action"] == contact.BASE:
                assert candidate["outcome"] == row["outcomes"][0]
            for source, target in (("action", "actions"), ("outcome", "outcomes"), ("menu", "menus"),
                                   ("work", "work"), ("extended", "extended")):
                row[target].append(candidate[source])
    case = dict(reference, cpu_seconds=cpu)
    path = Path(f"{prefix}-{scope[0]}-{scope[1]}-{scope[4]}.json")
    path.write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {path.stem} cpu_seconds={sum(cpu.values()):.2f}", flush=True)
    return case


def write_report(cases, modes, comparisons, champion, metric, index):
    policies = early.summarize(cases, modes)
    strata = {name: early.summarize([case for case in cases if case[key] == name], modes)
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    cpu = {name: sum(case["cpu_seconds"][name] for case in cases) for name in cases[0]["cpu_seconds"]}
    paired = {model: {reference: equal.paired(cases, model, reference, modes)
                      for reference in references}
              for model, references in comparisons.items()}
    report = dict(states=2 * len(cases), policies=policies, cpu_seconds=cpu)
    report[metric] = policies[champion]["points"]
    Path(index).write_text(json.dumps(dict(**report, strata=strata, paired=paired, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + early.compare.export.EXTRA)), encoding="ascii")
    cases = [evaluate(scope, zero) for scope in scopes()]
    comparisons = dict.fromkeys(("gated-three-stop", "gated-four-stop"),
                                ("control", "gated-two", "fixed-three-stop"))
    write_report(cases, MODES, comparisons, "gated-three-stop", "adaptive_points", "forecast-adaptive-cap-index.json")


if __name__ == "__main__":
    main()
