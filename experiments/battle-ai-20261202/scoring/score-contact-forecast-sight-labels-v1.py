"""Collect first-sight RTS order outcomes on the same starts as the exchange corpus."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
exchange = import_module("score-contact-forecast-exchange-v1")
corpus = exchange.corpus
ASSETS = {**exchange.ASSETS, "scorer": Path(__file__).resolve(), "exchange-scorer": Path(exchange.__file__).resolve()}


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    weights = [int(value) for value in corpus.early.GATED.read_text(encoding="ascii").split(",")]
    cases = [corpus.evaluate(scope, weights, threads=2, cohort="z", middle=exchange.MIDDLE,
                             worker=exchange.WORKER, exchange=True, after_shot=False)
             for scope in exchange.scopes()]
    states = [row for case in cases for row in case["states"]]
    points = lambda outcomes: mean((win + 1) / 2 for win in outcomes)
    report = dict(cohort="z", decision_stage="first-sight", checkpoints=list(corpus.CHECKPOINTS[:3]),
                  extra_horizon=320, middle=exchange.MIDDLE,
                  exchange_checkpoints=[*corpus.CHECKPOINTS[:3], *exchange.MIDDLE, 320, "terminal"],
                  states=len(states), alternatives=sum(row["alternatives"] for row in states),
                  baseline=points(row["baseline"] for row in states), oracle=points(row["oracle"] for row in states),
                  decisions_at_start=sum(row["tick"] == 0 for row in states),
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    Path("forecast-sight-labels-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
