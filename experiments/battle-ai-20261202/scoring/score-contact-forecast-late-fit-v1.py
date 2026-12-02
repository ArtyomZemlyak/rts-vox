"""Transfer late-contact RTS weights to fresh battles at a shared forecast budget."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
opening = import_module("score-contact-forecast-opening-v1")
caps, contact, budget = opening.caps, opening.contact, opening.budget
WORKER = contact.LAB / "scoring/train_battle_contact_batch_extension_v1.exe"
FITTED = contact.LAB / "contact-sight-adaptation-v1/delayed-weights.txt"
PRIOR = caps.early.GATED
ASSETS = {**opening.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "opening": Path(opening.__file__).resolve(), "fitted": FITTED}
MODES = ("control", "legacy", "fixed-contact", "gated-contact", "fitted-contact")


def scopes():
    for family, seed, deployment, mixed, opponent in opening.scopes():
        yield family, seed + 80, deployment, not mixed, opponent


def evaluate(scope, zero, *, weights=(PRIOR, FITTED), prefix="late-fit"):
    reference = caps.early.compare.evaluate(*scope, zero, worker=WORKER, weights={"legacy": budget.LEGACY}, threads=2)
    cpu = {"control+legacy": reference.pop("cpu_seconds")}
    fixed, cpu["fixed-contact"] = budget.forecast(scope, "fixed-contact", opening.FLAGS, worker=WORKER,
                                                 statistics=True, threads=2)
    fitted, cpu["batched-learned"] = budget.forecast(scope, "late-weights", (*opening.FLAGS, "--contact-context"),
                                                    worker=WORKER, statistics=True, threads=2,
                                                    batch_weights=weights)
    for row in reference["states"]:
        arms = [policy[row["side"]] for policy in (fixed, *fitted)]
        row["menus"] = ["standard", "standard"]
        row["work"] = [[0] * 5, [0] * 5]
        row["extended"] = [0, 0]
        row["decision_ticks"] = [row["tick"]] * (2 + len(arms))
        for arm in arms:
            assert arm["tick"] == row["tick"] and arm["work"][4] <= 3
            assert arm["outcome"] in (-1, 0, 1)
            if arm["action"] == contact.BASE:
                assert arm["outcome"] == row["outcomes"][0]
            for dest, key in (("actions", "action"), ("outcomes", "outcome"), ("menus", "menu"),
                              ("work", "work"), ("extended", "extended")):
                row[dest].append(arm[key])
    case = dict(reference, cpu_seconds=cpu)
    name = f"{prefix}-{scope[0]}-{scope[1]}-{scope[4]}.json"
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
    comparisons = {"fitted-contact": ("control", "fixed-contact", "gated-contact")}
    caps.write_report(cases, MODES, comparisons, "fitted-contact", "late_fit_points", "forecast-late-fit-index.json")


if __name__ == "__main__":
    main()
