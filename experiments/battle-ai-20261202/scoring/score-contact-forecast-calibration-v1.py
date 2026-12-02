"""Verify an RTS terminal-outcome veto after equal-length forecasts."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
armed = import_module("score-contact-forecast-armed-lead-v1")
caps, contact = armed.caps, armed.contact
WORKER = contact.LAB / "scoring/train_battle_contact_calibration_v1.exe"
CALIBRATION = contact.LAB / "contact-abco-calibration-v1/calibration.txt"
GATED = armed.ARMS["gated-three-armed-lead"]
ARMS = {
    "fixed-three-armed-lead": armed.ARMS["fixed-three-armed-lead"],
    "gated-three-armed-lead": GATED,
    "calibrated-three": (GATED[0], (*GATED[1], f"--forecast-calibration={CALIBRATION}")),
}
MODES = ("control", "legacy", *ARMS)
ASSETS = {**armed.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "armed": Path(armed.__file__).resolve(), "calibration": CALIBRATION}


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = 20263241 + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + approach + index) % 2 == 0, opponent


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + caps.early.compare.export.EXTRA)), encoding="ascii")
    cases = [caps.evaluate(scope, zero, ARMS, worker=WORKER, prefix="calibration") for scope in scopes()]
    champion = "calibrated-three"
    comparisons = {champion: ("control", "fixed-three-armed-lead", "gated-three-armed-lead")}
    caps.write_report(cases, MODES, comparisons, champion, "calibration_points", "forecast-calibration-index.json")


if __name__ == "__main__":
    main()
