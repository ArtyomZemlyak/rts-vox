"""Compare early stopping with and without a projected armed lead."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
caps = import_module("score-contact-forecast-adaptive-cap-v1")
contact = caps.contact
WORKER = contact.LAB / "scoring/train_battle_contact_armed_lead_v1.exe"
LEAD = "--forecast-stop-armed-lead"
ARMS = {
    "gated-two": caps.ARMS["gated-two"],
    "gated-three-stop": caps.ARMS["gated-three-stop"],
    "fixed-three-armed-lead": (3, (caps.STOP, caps.EXTENSION, LEAD)),
    "gated-three-armed-lead": (3, (caps.WEIGHTS, caps.STOP, caps.EXTENSION, LEAD)),
}
MODES = ("control", "legacy", *ARMS)
ASSETS = {**caps.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(), "caps": Path(caps.__file__).resolve()}


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = 20263121 + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + index + approach + 1) % 2 == 0, opponent


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + caps.early.compare.export.EXTRA)), encoding="ascii")
    cases = [caps.evaluate(scope, zero, ARMS, worker=WORKER, prefix="armed-lead") for scope in scopes()]
    champion = "gated-three-armed-lead"
    comparisons = {champion: ("control", "gated-two", "gated-three-stop", "fixed-three-armed-lead")}
    caps.write_report(cases, MODES, comparisons, champion, "armed_lead_points", "forecast-armed-lead-index.json")


if __name__ == "__main__":
    main()
