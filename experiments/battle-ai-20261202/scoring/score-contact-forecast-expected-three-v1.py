"""Check models trained on the outcome of three forecasts on fresh RTS battles."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
late = import_module("score-contact-forecast-late-fit-v1")
caps, contact = late.caps, late.contact
FULL = contact.LAB / "contact-expected-triple-v1/expected-three.txt"
SHRUNK = contact.LAB / "contact-expected-triple-v1/expected-three-75.txt"
ASSETS = {**late.ASSETS, "scorer": Path(__file__).resolve(), "late": Path(late.__file__).resolve(),
          "expected": FULL, "expected-75": SHRUNK}
MODES = (*late.MODES, "expected-three", "expected-three-75")


def scopes():
    for index, (family, seed, deployment, mixed, opponent) in enumerate(late.scopes()):
        yield family, seed + 40, deployment, mixed ^ (index // 2 % 3 == 1), opponent


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + caps.early.compare.export.EXTRA)), encoding="ascii")
    cases = [late.evaluate(scope, zero, weights=(late.PRIOR, late.FITTED, FULL, SHRUNK), prefix="expected-three")
             for scope in scopes()]
    references = ("control", "fixed-contact", "gated-contact", "fitted-contact")
    comparisons = {"expected-three": references, "expected-three-75": (*references, "expected-three")}
    caps.write_report(cases, MODES, comparisons, "expected-three-75", "expected_three_points", "forecast-expected-three-index.json")


if __name__ == "__main__":
    main()
