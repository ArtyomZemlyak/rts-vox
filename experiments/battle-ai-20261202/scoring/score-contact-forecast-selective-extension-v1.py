"""Compare selective and unconditional longer forecasts on fresh RTS Vox maps."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
early = import_module("score-contact-forecast-early-stop-v1")
contact = early.contact
WORKER = contact.LAB / "scoring/train_battle_contact_extend_v1.exe"
GATED = early.FORECASTS["gated-two"]
FORECASTS = {"fixed-two": early.budget.FORECASTS["fixed-two"], "gated-160": GATED,
             "gated-selective-320": (*GATED, "--forecast-ambiguous-extension=320"), "gated-320": GATED}
HORIZONS = {"gated-320": 320}
MODES = ("control", "legacy", *FORECASTS)
ASSETS = {**early.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "early": Path(early.__file__).resolve()}


def scopes():
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = 20262981 + 5 * approach + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (index + approach + 1) % 2 == 0, opponent


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + early.compare.export.EXTRA)), encoding="ascii")
    cases = [early.evaluate(scope, zero, FORECASTS, worker=WORKER, horizons=HORIZONS) for scope in scopes()]
    policies = early.summarize(cases, MODES)
    strata = {name: early.summarize([case for case in cases if case[key] == name], MODES)
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    cpu = {name: sum(case["cpu_seconds"][name] for case in cases) for name in cases[0]["cpu_seconds"]}
    comparisons = {reference: early.paired(cases, "gated-selective-320", reference, MODES)
                   for reference in ("control", "fixed-two", "gated-160", "gated-320")}
    report = dict(states=2 * len(cases), policies=policies, selective_points=policies["gated-selective-320"]["points"], cpu_seconds=cpu)
    Path("forecast-selective-extension-index.json").write_text(json.dumps(dict(**report, strata=strata, paired=comparisons,
                                                                               cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
