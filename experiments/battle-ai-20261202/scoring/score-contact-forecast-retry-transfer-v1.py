"""Verify delayed RTS contact ranking on maps outside the training cohort."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
caps = import_module("score-contact-forecast-adaptive-cap-v1")
contact = caps.contact
budget = caps.budget
WORKER = caps.WORKER
DELAYED = contact.LAB / "contact-delay-rank-v1/delayed-weights.txt"
BASE = contact.BASE
DELAY = "--contact-delay=40"
EARLY = ("--forecast-limit=3", caps.EXTENSION)
LATE = (*EARLY, DELAY)
MODES = ("control", "legacy", "fixed-first", "gated-first", "fixed-retry",
         "gated-retry", "gated-fixed-retry", "gated-delayed-model")
ASSETS = {**caps.ASSETS, "scorer": Path(__file__).resolve(), "caps": Path(caps.__file__).resolve(), "delayed": DELAYED}


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = 20263201 + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + index + approach + 1) % 2 == 0, opponent


def retry(first, later):
    if first["action"] != BASE:
        return first
    work = [a + b for a, b in zip(first["work"], later["work"], strict=True)]
    return dict(later, work=work, extended=first["extended"] + later["extended"])


def evaluate(scope, zero):
    reference = caps.early.compare.evaluate(*scope, zero, worker=WORKER, weights={"legacy": budget.LEGACY}, threads=2)
    cpu = {"control+legacy": reference.pop("cpu_seconds")}
    runs = {"fixed-first": EARLY, "gated-first": (*EARLY, caps.WEIGHTS),
            "fixed-delay": LATE, "gated-delay": (*LATE, caps.WEIGHTS),
            "learned-delay": (*LATE, f"--weights={DELAYED}")}
    results = {}
    for name, flags in runs.items():
        results[name], cpu[name] = budget.forecast(scope, name, flags, worker=WORKER, statistics=True, threads=2)
    for row in reference["states"]:
        first_fixed, first_gated, delayed_fixed, delayed_gated, delayed_model = (
            results[name][row["side"]] for name in runs)
        assert first_fixed["tick"] == first_gated["tick"] == row["tick"]
        assert delayed_fixed["tick"] == delayed_gated["tick"] == delayed_model["tick"]
        for arm in (first_fixed, first_gated, delayed_fixed, delayed_gated, delayed_model):
            assert arm["outcome"] in (-1, 0, 1) and arm["work"][4] <= 3
            if arm["action"] == BASE:
                assert arm["outcome"] == row["outcomes"][0]
        if delayed_fixed["tick"] != -1:
            assert first_fixed["tick"] >= 0 and delayed_fixed["tick"] >= first_fixed["tick"] + 40
        arms = (first_fixed, first_gated, retry(first_fixed, delayed_fixed), retry(first_gated, delayed_gated),
                retry(first_gated, delayed_fixed), retry(first_gated, delayed_model))
        row["menus"] = ["standard", "standard", *(arm["menu"] for arm in arms)]
        row["work"] = [[0] * 5, [0] * 5, *(arm["work"] for arm in arms)]
        row["extended"] = [0, 0, *(arm["extended"] for arm in arms)]
        row["actions"].extend(arm["action"] for arm in arms)
        row["outcomes"].extend(arm["outcome"] for arm in arms)
        row["decision_ticks"] = [row["tick"], row["tick"], *(arm["tick"] for arm in arms)]
    case = dict(reference, cpu_seconds=cpu)
    name = f"retry-transfer-{scope[0]}-{scope[1]}-{scope[4]}.json"
    Path(name).write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {name} cpu_seconds={sum(cpu.values()):.2f}", flush=True)
    return case


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + caps.early.compare.export.EXTRA)), encoding="ascii")
    cases = [evaluate(scope, zero) for scope in scopes()]
    comparisons = {"gated-delayed-model": ("control", "gated-first", "fixed-retry", "gated-retry", "gated-fixed-retry"),
                   "gated-retry": ("gated-first", "fixed-retry")}
    caps.write_report(cases, MODES, comparisons, "gated-delayed-model", "retry_points", "forecast-retry-transfer-index.json")


if __name__ == "__main__":
    main()
