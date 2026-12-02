"""Collect RTS forecast outcomes and observations of pending exchanges."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
corpus = import_module("score-contact-forecast-corpus-v1")
contact = corpus.contact
WORKER = contact.LAB / "scoring/train_battle_contact_exchange_v1.exe"
MIDDLE = (180, 220, 260)
ASSETS = {**corpus.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "corpus": Path(corpus.__file__).resolve()}


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = 20263321 + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + approach + index + 1) % 2 == 0, opponent
    for roster in range(2):
        for index, (family, deployment) in enumerate((("open", "close"), ("ridge", "approach"))):
            seed = 20263341 + 2 * roster + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (roster + index) % 2 == 0, opponent


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    weights = [int(value) for value in corpus.early.GATED.read_text(encoding="ascii").split(",")]
    cases = [corpus.evaluate(scope, weights, threads=1, cohort="x", middle=MIDDLE, worker=WORKER, exchange=True)
             for scope in scopes()]
    states = [row for case in cases for row in case["states"]]
    points = lambda outcomes: mean((win + 1) / 2 for win in outcomes)
    report = dict(cohort="x", checkpoints=list(corpus.CHECKPOINTS[:3]), extra_horizon=320, middle=MIDDLE,
                  exchange_checkpoints=[*corpus.CHECKPOINTS[:3], *MIDDLE, 320, "terminal"],
                  states=len(states), alternatives=sum(row["alternatives"] for row in states),
                  baseline=points(row["baseline"] for row in states), oracle=points(row["oracle"] for row in states),
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    Path("forecast-exchange-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
