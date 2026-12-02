"""Measure forecast-aware training and early stopping in new RTS Vox matches."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
budget = import_module("score-contact-forecast-budget-v1")
contact, phase, compare = budget.contact, budget.phase, budget.compare
WORKER = contact.LAB / "scoring/train_battle_contact_budget_v2.exe"
GATED = contact.LAB / "close-opening/contact-abc-shortlist-v1/forecast-gated.txt"
NEW_ARM = ("--forecast-limit=2", f"--weights={GATED}")
FORECASTS = {"static-two": budget.FORECASTS["static-two"], "gated-two": NEW_ARM,
             "early-stop-two": (*budget.FORECASTS["static-two"], "--forecast-stop-gain=24")}
MODES = ("control", "legacy", *FORECASTS)
ASSETS = {**budget.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "budget": Path(budget.__file__).resolve(), "gated": GATED}


def scopes():
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = 20262941 + 5 * approach + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (index + approach + 1) % 2 == 0, opponent


def evaluate(scope, zero, forecasts=FORECASTS, *, worker=WORKER, horizons=None, threads=1):
    reference = compare.evaluate(*scope, zero, worker=worker, weights={"legacy": budget.LEGACY}, threads=threads)
    cpu = {"control+legacy": reference.pop("cpu_seconds")}
    for row in reference["states"]:
        row["menus"] = ["standard", "standard"]
        row["work"] = [[0] * 5, [0] * 5]
        row["extended"] = [0, 0]
    for mode, flags in forecasts.items():
        horizon = 160 if horizons is None else horizons.get(mode, 160)
        arms, cpu[mode] = budget.forecast(scope, mode, flags, worker=worker, statistics=True, horizon=horizon, threads=threads)
        for row in reference["states"]:
            candidate = arms[row["side"]]
            assert row["tick"] == candidate["tick"] and candidate["outcome"] in (-1, 0, 1)
            work = candidate["work"]
            assert work[1] == work[3] == 0 and work[4] <= 2
            if candidate["action"] == contact.BASE:
                assert candidate["outcome"] == row["outcomes"][0]
            row["actions"].append(candidate["action"])
            row["outcomes"].append(candidate["outcome"])
            row["menus"].append(candidate["menu"])
            row["work"].append(work)
            row["extended"].append(candidate["extended"])
    case = dict(reference, cpu_seconds=cpu)
    path = Path(f"early-stop-{scope[0]}-{scope[1]}-{scope[4]}.json")
    path.write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {path.stem} cpu_seconds={sum(cpu.values()):.2f}", flush=True)
    return case


def summarize(cases, modes=MODES):
    rows = [row for case in cases for row in case["states"]]
    return {name: {**phase.summarize(rows, index),
                   "forecast_ticks": sum(sum(row["work"][index][:3]) for row in rows),
                   "branches": sum(row["work"][index][4] for row in rows),
                   "extended_branches": sum(row["extended"][index] for row in rows),
                   "extra": sum(row["menus"][index] == "expanded" for row in rows)}
            for index, name in enumerate(modes)}


def paired(cases, candidate, reference, modes=MODES):
    old, new = modes.index(reference), modes.index(candidate)
    pairs = [{**case, "states": [{"outcomes": [row["outcomes"][old], row["outcomes"][new]]} for row in case["states"]]}
             for case in cases]
    return phase.paired_by_seed(pairs, 1)


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + compare.export.EXTRA)), encoding="ascii")
    cases = [evaluate(scope, zero) for scope in scopes()]
    policies = summarize(cases)
    strata = {name: summarize([case for case in cases if case[key] == name])
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    cpu = {name: sum(case["cpu_seconds"][name] for case in cases) for name in cases[0]["cpu_seconds"]}
    comparisons = {candidate: {reference: paired(cases, candidate, reference) for reference in ("control", "static-two")}
                   for candidate in ("gated-two", "early-stop-two")}
    report = dict(states=2 * len(cases), policies=policies, early_stop_points=policies["early-stop-two"]["points"], cpu_seconds=cpu)
    Path("forecast-early-stop-index.json").write_text(json.dumps(dict(**report, strata=strata, paired=comparisons,
                                                                   cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
