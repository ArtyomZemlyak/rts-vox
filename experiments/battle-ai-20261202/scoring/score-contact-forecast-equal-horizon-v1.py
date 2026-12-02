"""Compare fixed and learned candidates under the same extension rule."""

import hashlib
import json
import sys
from collections import Counter
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
early = import_module("score-contact-forecast-early-stop-v1")
contact = early.contact
WORKER = contact.LAB / "scoring/train_battle_contact_extend_v1.exe"
EXTENSION = "--forecast-ambiguous-extension=320"
FIXED = early.budget.FORECASTS["fixed-two"]
GATED = early.FORECASTS["gated-two"]
FORECASTS = {"fixed-160": FIXED, "fixed-selective-320": (*FIXED, EXTENSION),
             "gated-selective-320": (*GATED, EXTENSION),
             "gated-stop-selective-320": (*GATED, EXTENSION, "--forecast-stop-gain=24")}
MODES = ("control", "legacy", *FORECASTS)
ASSETS = {**early.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "early": Path(early.__file__).resolve()}


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = 20263041 + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + index + approach + 1) % 2 == 0, opponent


def paired(cases, candidate, reference, modes=MODES):
    new, old = modes.index(candidate), modes.index(reference)
    deltas, sizes = Counter(), Counter()
    for case in cases:
        seed = case["seed"]
        deltas[seed] += sum(row["outcomes"][new] - row["outcomes"][old] for row in case["states"])
        sizes[seed] += len(case["states"])
    assert len(set(sizes.values())) == 1, "map-paired comparisons need equally sized map groups"
    distribution = Counter({0: 1})
    for delta in deltas.values():
        updated = Counter()
        for value, count in distribution.items():
            updated[value + delta] += count
            updated[value - delta] += count
        distribution = updated
    observed = sum(deltas.values())
    tail = sum(count for value, count in distribution.items() if value >= observed)
    return dict(delta_points=observed / (2 * sum(sizes.values())), seeds=len(deltas), exact_one_sided_p=tail / 2 ** len(deltas))


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + early.compare.export.EXTRA)), encoding="ascii")
    cases = [early.evaluate(scope, zero, FORECASTS, worker=WORKER, threads=2) for scope in scopes()]
    policies = early.summarize(cases, MODES)
    strata = {name: early.summarize([case for case in cases if case[key] == name], MODES)
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    cpu = {name: sum(case["cpu_seconds"][name] for case in cases) for name in cases[0]["cpu_seconds"]}
    comparisons = {candidate: {reference: paired(cases, candidate, reference) for reference in references}
                   for candidate, references in (("gated-selective-320", ("control", "fixed-selective-320")),
                                                 ("gated-stop-selective-320", ("control", "fixed-selective-320", "gated-selective-320")))}
    report = dict(states=2 * len(cases), policies=policies, ml_points=policies["gated-selective-320"]["points"], cpu_seconds=cpu)
    Path("forecast-equal-horizon-index.json").write_text(json.dumps(dict(**report, strata=strata, paired=comparisons,
                                                                          cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
