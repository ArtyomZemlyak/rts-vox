"""Follow all forecast branches on the two J starts where fixed selection won."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
branches = import_module("score-contact-forecast-branch-diagnosis-v1")
INDEX = branches.contact.LAB / "runs/rts-vox-contact-forecast-confirm-v1/nodes/node_0/forecast-confirm-index.json"
CASES = {(seed, opponent) for seed in (20262968, 20262969) for opponent in branches.contact.OPPONENTS}
ASSETS = {**branches.ASSETS, "index": INDEX, "scorer": Path(__file__).resolve(),
          "branches": Path(branches.__file__).resolve()}


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    branches.run(INDEX, CASES, {"fixed-two": 2, "gated-two": 3}, Path("forecast-retro-index.json"))


if __name__ == "__main__":
    main()
