"""Compare rule and ML shortlists with the same distance-dependent RTS decision times."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
opening = import_module("score-contact-forecast-opening-v1")
caps, contact = opening.caps, opening.contact
BASE_MODES = (*opening.MODES, "fixed-contact", "fixed-two-times")
MODES = (*BASE_MODES, "fixed-by-deployment", "gated-by-deployment")
ASSETS = {**opening.ASSETS, "scorer": Path(__file__).resolve(), "opening": Path(opening.__file__).resolve()}


def scopes():
    for index, (family, seed, deployment, mixed, opponent) in enumerate(opening.scopes()):
        yield family, seed + 40, deployment, mixed ^ (index // 2 % 3 == 0), opponent


def evaluate(scope, zero):
    case = opening.evaluate(scope, zero, fixed_contact=True)
    suffix = "two-times" if case["deployment"] == "close" else "contact"
    selected = [BASE_MODES.index(f"{kind}-{suffix}") for kind in ("fixed", "gated")]
    for state in case["states"]:
        for field in ("menus", "work", "extended", "actions", "outcomes", "decision_ticks"):
            values = state[field]
            assert len(values) == len(BASE_MODES)
            values.extend(values[index] for index in selected)
    return case


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + caps.early.compare.export.EXTRA)), encoding="ascii")
    cases = [evaluate(scope, zero) for scope in scopes()]
    comparisons = {"gated-by-deployment": ("control", "fixed-by-deployment", "gated-contact", "gated-two-times")}
    caps.write_report(cases, MODES, comparisons, "gated-by-deployment", "router_points", "forecast-opening-router-index.json")


if __name__ == "__main__":
    main()
