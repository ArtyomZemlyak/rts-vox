"""Transfer a learned paired RTS move slot to fresh equal-budget battles."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
opening = import_module("score-contact-forecast-opening-v1")
caps, contact, budget = opening.caps, opening.contact, opening.budget
WORKER = contact.LAB / "scoring/train_battle_contact_pair_slot_batch_v1.exe"
FITTED = contact.LAB / "contact-paired-slot-v1/paired-slot.txt"
PRIOR = caps.early.GATED
ASSETS = {**opening.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "opening": Path(opening.__file__).resolve(), "pair-slot": FITTED, "fit": FITTED.with_name("fit-index.json")}
MODES = ("control", "fixed-three", "ordinary-three", "fixed-pair-slot", "learned-pair-slot")


def scopes():
    for family, seed, deployment, mixed, opponent in opening.scopes():
        yield family, seed + 240, deployment, not mixed, opponent


def evaluate(scope, zero, fitted=FITTED, *, worker=WORKER, extra_models=()):
    settings = dict(worker=worker, statistics=True, threads=2, after_shot=False)
    control, control_cpu = budget.forecast(scope, "control", (*opening.FLAGS, f"--weights={zero}"), **settings)
    fixed, fixed_cpu = budget.forecast(scope, "fixed-three", opening.FLAGS, **settings)
    slots = ("off", "fixed", fitted, *extra_models)
    flags = (*opening.FLAGS, *(f"--forecast-paired-slot={slot}" for slot in slots))
    batch, batch_cpu = budget.forecast(scope, "paired-batch", flags, batch_weights=(PRIOR,) * len(slots), **settings)
    states = []
    for side in ("Allied", "Enemy"):
        arms = [rows[side] for rows in (control, fixed, *batch)]
        base = arms[0]
        assert base["action"] == contact.BASE and base["work"] == [0] * 5
        for arm in arms:
            assert arm["tick"] == base["tick"] and arm["work"][4] <= 3
            assert arm["outcome"] in (-1, 0, 1)
            if arm["action"] == contact.BASE:
                assert arm["outcome"] == base["outcome"]
        states.append(dict(side=side, tick=base["tick"],
                           actions=[arm["action"] for arm in arms], outcomes=[arm["outcome"] for arm in arms],
                           paired_slots=[arm.get("paired_slot", contact.BASE) for arm in arms],
                           menus=[arm["menu"] for arm in arms], work=[arm["work"] for arm in arms],
                           extended=[arm["extended"] for arm in arms]))
    family, seed, deployment, mixed, opponent = scope
    case = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=states,
                cpu_seconds={"control": control_cpu, "fixed-three": fixed_cpu, "paired-batch": batch_cpu})
    path = Path(f"paired-slot-{family}-{seed}-{opponent}.json")
    path.write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {path.stem} cpu_seconds={sum(case['cpu_seconds'].values()):.2f}", flush=True)
    return case


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * len(PRIOR.read_text(encoding="ascii").split(","))), encoding="ascii")
    cases = [evaluate(scope, zero) for scope in scopes()]
    comparisons = {"learned-pair-slot": ("fixed-three", "ordinary-three", "fixed-pair-slot")}
    caps.write_report(cases, MODES, comparisons, "learned-pair-slot", "paired_slot_points", "forecast-paired-slot-index.json")


if __name__ == "__main__":
    main()
