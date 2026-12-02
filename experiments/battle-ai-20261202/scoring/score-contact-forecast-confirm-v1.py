"""Retest forecast-aware RTS Vox ranking against fixed selection at the same cap."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
early = import_module("score-contact-forecast-early-stop-v1")
contact = early.contact
FORECASTS = {"fixed-two": early.budget.FORECASTS["fixed-two"], "gated-two": early.FORECASTS["gated-two"],
             "gated-early-stop": (*early.FORECASTS["gated-two"], "--forecast-stop-gain=24")}
MODES = ("control", "legacy", *FORECASTS)
ASSETS = {**early.ASSETS, "scorer": Path(__file__).resolve(), "early": Path(early.__file__).resolve()}


def scopes():
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = 20262961 + 5 * approach + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (index + approach) % 2 == 0, opponent


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + early.compare.export.EXTRA)), encoding="ascii")
    cases = [early.evaluate(scope, zero, FORECASTS) for scope in scopes()]
    policies = early.summarize(cases, MODES)
    strata = {name: early.summarize([case for case in cases if case[key] == name], MODES)
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    cpu = {name: sum(case["cpu_seconds"][name] for case in cases) for name in cases[0]["cpu_seconds"]}
    comparisons = {candidate: {reference: early.paired(cases, candidate, reference, MODES) for reference in references}
                   for candidate, references in (("gated-two", ("control", "fixed-two")),
                                                 ("gated-early-stop", ("control", "fixed-two", "gated-two")))}
    report = dict(states=2 * len(cases), policies=policies, gated_points=policies["gated-two"]["points"], cpu_seconds=cpu)
    Path("forecast-confirm-index.json").write_text(json.dumps(dict(**report, strata=strata, paired=comparisons,
                                                                 cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
