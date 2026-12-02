"""Verify diverse RTS shortlists at matched forecast limits."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
caps = import_module("score-contact-forecast-adaptive-cap-v1")
contact = caps.contact
WORKER = contact.LAB / "scoring/train_battle_contact_diversity_v1.exe"
DIVERSE = "--forecast-diversity=50"
MIN_TWO = "--forecast-stop-min-finalists=2"
TWO = caps.ARMS["gated-two"]
THREE = (3, (*caps.ARMS["gated-three-stop"][1], "--forecast-stop-armed-lead", MIN_TWO))
ARMS = {
    "fixed-two": (2, (caps.EXTENSION,)),
    "gated-two": TWO,
    "diverse-two": (TWO[0], (*TWO[1], DIVERSE)),
    "gated-three-min-two": THREE,
    "diverse-three-min-two": (THREE[0], (*THREE[1], DIVERSE)),
}
MODES = ("control", "legacy", *ARMS)
ASSETS = {**caps.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(), "caps": Path(caps.__file__).resolve()}


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = 20263161 + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + index + approach) % 2 == 0, opponent


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + caps.early.compare.export.EXTRA)), encoding="ascii")
    cases = [caps.evaluate(scope, zero, ARMS, worker=WORKER, prefix="diversity") for scope in scopes()]
    comparisons = {"diverse-two": ("control", "fixed-two", "gated-two"),
                   "diverse-three-min-two": ("control", "gated-two", "gated-three-min-two"),
                   "gated-three-min-two": ("gated-two",)}
    caps.write_report(cases, MODES, comparisons, "diverse-two", "diversity_points", "forecast-diversity-index.json")


if __name__ == "__main__":
    main()
