"""Verify when earlier RTS orders help at an unchanged per-decision budget."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
caps = import_module("score-contact-forecast-adaptive-cap-v1")
contact, budget = caps.contact, caps.budget
WORKER = contact.LAB / "scoring/train_battle_contact_exchange_v1.exe"
BASE = contact.BASE
FLAGS = ("--forecast-limit=3", caps.EXTENSION)
CASES = {
    "fixed-opening": (FLAGS, False),
    "gated-opening": ((*FLAGS, caps.WEIGHTS), False),
    "gated-contact": ((*FLAGS, caps.WEIGHTS), True),
}
MODES = ("control", "legacy", *CASES, "gated-two-times")
ASSETS = {**caps.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(), "caps": Path(caps.__file__).resolve()}


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = 20263361 + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + index + approach + 1) % 2 == 0, opponent


def later_only_if_opening_declines(opening, contact):
    if opening["action"] != BASE:
        return opening
    work = [a + b for a, b in zip(opening["work"], contact["work"], strict=True)]
    return dict(contact, work=work, extended=opening["extended"] + contact["extended"])


def evaluate(scope, zero, *, fixed_contact=False):
    reference = caps.early.compare.evaluate(*scope, zero, worker=WORKER, weights={"legacy": budget.LEGACY}, threads=2)
    cpu = {"control+legacy": reference.pop("cpu_seconds")}
    results = {}
    cases = {**CASES, "fixed-contact": (FLAGS, True)} if fixed_contact else CASES
    for name, (flags, after_shot) in cases.items():
        results[name], cpu[name] = budget.forecast(scope, name, flags, worker=WORKER, statistics=True,
                                                 threads=2, after_shot=after_shot)
    for row in reference["states"]:
        fixed, opening, contact = (results[name][row["side"]] for name in CASES)
        assert fixed["tick"] == opening["tick"] and contact["tick"] == row["tick"]
        if contact["tick"] >= 0:
            assert 0 <= opening["tick"] <= contact["tick"]
        for arm in (fixed, opening, contact):
            assert arm["outcome"] in (-1, 0, 1) and arm["work"][4] <= 3
            if arm["action"] == BASE:
                assert arm["outcome"] == row["outcomes"][0]
        arms = (fixed, opening, contact, later_only_if_opening_declines(opening, contact))
        if fixed_contact:
            fixed_late = results["fixed-contact"][row["side"]]
            assert fixed_late["tick"] == contact["tick"] and fixed_late["work"][4] <= 3
            if fixed_late["action"] == BASE:
                assert fixed_late["outcome"] == row["outcomes"][0]
            arms += (fixed_late, later_only_if_opening_declines(fixed, fixed_late))
        row["menus"] = ["standard", "standard", *(arm["menu"] for arm in arms)]
        row["work"] = [[0] * 5, [0] * 5, *(arm["work"] for arm in arms)]
        row["extended"] = [0, 0, *(arm["extended"] for arm in arms)]
        row["actions"].extend(arm["action"] for arm in arms)
        row["outcomes"].extend(arm["outcome"] for arm in arms)
        row["decision_ticks"] = [row["tick"], row["tick"], *(arm["tick"] for arm in arms)]
    case = dict(reference, cpu_seconds=cpu)
    name = f"opening-timing-{scope[0]}-{scope[1]}-{scope[4]}.json"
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
    comparisons = {"gated-opening": ("control", "fixed-opening", "gated-contact"),
                   "gated-two-times": ("control", "gated-opening", "gated-contact")}
    caps.write_report(cases, MODES, comparisons, "gated-opening", "opening_points", "forecast-opening-timing-index.json")


if __name__ == "__main__":
    main()
