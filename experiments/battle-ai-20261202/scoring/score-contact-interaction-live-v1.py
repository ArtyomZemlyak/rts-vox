"""Validate the larger contact models against stock on fresh RTS Vox maps."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
compare = import_module("score-contact-context-live-v1")
contact = compare.contact
phase = compare.phase
WORKER = contact.LAB / "scoring/train_battle_contact_interactions_v1.exe"
FITS = contact.LAB / "close-opening"
WEIGHTS = {"legacy": phase.WEIGHTS["shared"],
           "observed": FITS / "contact-abc-pointwise-v1/shared.txt",
           "interactions": FITS / "contact-abc-interactions-v1/shared.txt",
           "paired-interactions": FITS / "contact-abc-paired-interactions-v1/shared.txt"}
MODES = ("control", *WEIGHTS)
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": contact.MODEL,
          "compare": Path(compare.__file__).resolve(), "phase": phase.ASSETS["scorer"],
          "reader": contact.ASSETS["scorer"], "export": compare.export.ASSETS["scorer"],
          "trainer": contact.SCRIPTS / "train_contact_interactions.py", **WEIGHTS}
START = 20262841


def scopes():
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = START + 5 * approach + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (index + approach) % 2 == 0, opponent


def summarize(cases):
    rows = [row for case in cases for row in case["states"]]
    return {name: phase.summarize(rows, index) for index, name in enumerate(MODES)}


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * contact.FEATURE_COUNT), encoding="ascii")
    cases = [compare.evaluate(*case, zero, worker=WORKER, weights=WEIGHTS) for case in scopes()]
    policies = summarize(cases)
    strata = {name: summarize([case for case in cases if case[key] == name])
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    paired = {name: phase.paired_by_seed(cases, index) for index, name in enumerate(MODES) if index}
    report = dict(states=2 * len(cases), policies=policies, interactions_points=policies["interactions"]["points"],
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    Path("interaction-live-index.json").write_text(json.dumps(dict(**report, strata=strata, paired=paired, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
