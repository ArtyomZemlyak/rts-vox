"""Label coordinated and individual RTS moves across both ranges and all map families."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
pairs = import_module("score-contact-paired-moves-v1")
contact = pairs.contact
ASSETS = {**{name: pairs.ASSETS[name] for name in ("worker", "stock", "reader")},
          "scorer": Path(__file__).resolve(), "pairs": Path(pairs.__file__).resolve()}


def scopes():
    for roster in range(2):
        for distance, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = 20263561 + 10 * roster + 5 * distance + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, (roster + index + distance) % 2 == 0, deployment, opponent


def write_report(cases, cohort, output):
    strata = {field: {key: pairs.summarize([case for case in cases if case[field] == key])
                      for key in sorted({case[field] for case in cases})}
              for field in ("family", "deployment", "opponent")}
    summary = pairs.summarize(cases)
    report = dict(**summary, cohort=cohort, decision_stage="first-sight",
                  checkpoints=[40, 80, 160, 320, "terminal"], cases=cases, strata=strata)
    Path(output).write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps(summary), flush=True)


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    cases = [pairs.evaluate(family, seed, mixed, deployment=deployment, opponent=opponent)
             for family, seed, mixed, deployment, opponent in scopes()]
    write_report(cases, "paired-move-corpus-v1", "paired-move-corpus-index.json")


if __name__ == "__main__":
    main()
