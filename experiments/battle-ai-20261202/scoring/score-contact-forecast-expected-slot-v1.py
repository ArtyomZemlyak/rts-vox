"""Compare direct pair-outcome models on fresh RTS starts at the same forecast budget."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
slots = import_module("score-contact-forecast-paired-slot-v1")
contact, caps = slots.contact, slots.caps
WORKER = contact.LAB / "scoring/train_battle_contact_pair_slot_geometry_v1.exe"
EXPECTED = {
    "expected-paired-slot": contact.LAB / "contact-paired-slot-afag-expected-v1/paired-slot.txt",
    "af-geometry-slot": contact.LAB / "contact-paired-slot-expected-geometry-v1/paired-slot.txt",
    "expected-geometry-slot": contact.LAB / "contact-paired-slot-afag-expected-geometry-v1/paired-slot.txt",
}
ASSETS = {**slots.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "slots": Path(slots.__file__).resolve(), **EXPECTED,
          **{f"{name}-fit": path.with_name("fit-index.json") for name, path in EXPECTED.items()}}
MODES = (*slots.MODES, *EXPECTED)


def scopes():
    for family, seed, deployment, mixed, opponent in slots.scopes():
        yield family, seed + 40, deployment, not mixed, opponent


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * len(slots.PRIOR.read_text(encoding="ascii").split(","))), encoding="ascii")
    cases = [slots.evaluate(scope, zero, worker=WORKER, extra_models=EXPECTED.values()) for scope in scopes()]
    baselines = ("fixed-three", "ordinary-three", "fixed-pair-slot", "learned-pair-slot")
    comparisons = {"expected-paired-slot": baselines,
                   "expected-geometry-slot": (*baselines, "expected-paired-slot", "af-geometry-slot")}
    caps.write_report(cases, MODES, comparisons, "expected-paired-slot", "expected_slot_points", "forecast-expected-slot-index.json")


if __name__ == "__main__":
    main()
