"""Collect pair moves on RTS starts with low first-sight single-order coverage."""

import hashlib
import json
import sys
from collections import defaultdict
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
corpus = import_module("score-contact-paired-move-corpus-v1")
contact, pairs = corpus.contact, corpus.pairs
FIRST_SIGHT = contact.LAB / "runs/rts-vox-contact-forecast-sight-labels-v1/nodes/node_0/forecast-sight-labels-index.json"
ASSETS = {**corpus.ASSETS, "scorer": Path(__file__).resolve(), "corpus": Path(corpus.__file__).resolve(),
          "prior-singles": FIRST_SIGHT}


def missing_outcomes(cases):
    states = [row for case in cases for row in case["states"]]
    return sum(row["oracle"] == -1 for row in states), sum(row["oracle"] < 1 for row in states)


def scopes():
    source = json.loads(FIRST_SIGHT.read_bytes())
    assert source["decision_stage"] == "first-sight"
    grouped = defaultdict(lambda: defaultdict(list))
    for case in source["cases"]:
        group = (case["family"], case["deployment"])
        grouped[group][case["seed"]].append(case)
    chosen = []
    for (family, deployment), starts in sorted(grouped.items()):
        ranked = sorted(starts.items(), key=lambda item: (*(-n for n in missing_outcomes(item[1])), item[0]))
        count = 2 if deployment == "close" and family in ("open", "shield") else 1
        for _, configurations in ranked[:count]:
            assert {case["opponent"] for case in configurations} == set(contact.OPPONENTS)
            chosen.extend(configurations)
    return chosen


def evaluate(reference):
    case = pairs.evaluate(reference["family"], reference["seed"], reference["mixed"],
                          deployment=reference["deployment"], opponent=reference["opponent"])
    by_side = {row["side"]: row for row in reference["states"]}
    for row in case["states"]:
        ordinary = by_side[row["side"]]
        assert (row["baseline"], row["ordinary"], row["tick"]) == (ordinary["baseline"], ordinary["oracle"], ordinary["tick"]), case
    return case


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    cases = [evaluate(scope) for scope in scopes()]
    corpus.write_report(cases, "paired-move-weak-starts-v1", "paired-move-weak-starts-index.json")


if __name__ == "__main__":
    main()
