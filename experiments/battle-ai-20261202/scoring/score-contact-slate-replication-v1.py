"""Repeat the native three-forecast RTS comparison with frozen model weights."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-slate-transfer-v1")
ASSETS = {**transfer.ASSETS, "scorer": Path(__file__).resolve(), "transfer": Path(transfer.__file__).resolve()}


def scopes():
    for family, seed, deployment, mixed, opponent in transfer.scopes():
        yield family, seed + 80, deployment, not mixed, opponent


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.slate.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen slate replication assets differ from the request")
    original = set(transfer.scopes())
    if {scope[1] for scope in original} & {scope[1] for scope in scopes()}:
        raise ValueError("Replication seeds overlap the first native run")
    paths = transfer.write_weights()
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda scope: transfer.evaluate(scope, paths), scopes()))
    modes = transfer.MODES
    comparisons = dict.fromkeys(modes[-2:], modes[1:3])
    transfer.caps.write_report(cases, modes, comparisons, "ridge-slate", "ridge_replication_points",
                               "contact-slate-replication-index.json")


if __name__ == "__main__":
    main()
