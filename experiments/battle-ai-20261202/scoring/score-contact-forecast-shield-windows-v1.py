"""Collect matched first-sight and post-shot orders for close Shield RTS starts."""

import hashlib
import json
import sys
from contextlib import chdir
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
exchange = import_module("score-contact-forecast-exchange-v1")
corpus = exchange.corpus
LAB = corpus.contact.LAB
LATE_TEST = LAB / "runs/rts-vox-contact-late-fit-v1/nodes/node_0/forecast-late-fit-index.json"
ASSETS = {**exchange.ASSETS, "scorer": Path(__file__).resolve(), "exchange-scorer": Path(exchange.__file__).resolve(),
          "late-test-index": LATE_TEST}
FRESH = (20263521, 20263522)


def scopes():
    report = json.loads(LATE_TEST.read_bytes())
    fields = ("family", "seed", "deployment", "mixed", "opponent")
    known = [tuple(row[key] for key in fields) for row in report["cases"]
             if row["family"] == "shield" and row["deployment"] == "close"]
    assert len(known) == 4 and len(set(known)) == 4
    fresh = [("shield", seed, "close", bool(index), opponent) for index, seed in enumerate(FRESH)
             for opponent in corpus.contact.OPPONENTS]
    return known + fresh


def collect(directory, cases, weights, stage):
    directory.mkdir()
    cohort = f"shield-windows-{stage}"
    with chdir(directory):
        reports = [corpus.evaluate(scope, weights, threads=2, cohort=cohort, middle=exchange.MIDDLE,
                                   worker=exchange.WORKER, exchange=True, after_shot=stage == "after-shot")
                   for scope in cases]
        states = [row for report in reports for row in report["states"]]
        summary = dict(cohort=cohort, decision_stage=stage, checkpoints=list(corpus.CHECKPOINTS[:3]),
                       extra_horizon=320, middle=exchange.MIDDLE,
                       exchange_checkpoints=[*corpus.CHECKPOINTS[:3], *exchange.MIDDLE, 320, "terminal"],
                       states=len(states), alternatives=sum(row["alternatives"] for row in states),
                       baseline=mean((row["baseline"] + 1) / 2 for row in states),
                       oracle=mean((row["oracle"] + 1) / 2 for row in states),
                       cpu_seconds=sum(report["cpu_seconds"] for report in reports))
        Path("index.json").write_text(json.dumps(dict(**summary, cases=reports), indent=2), encoding="utf-8")
    return summary


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    cases = scopes()
    weights = list(map(int, corpus.early.GATED.read_text(encoding="ascii").split(",")))
    first = collect(Path("first-sight"), cases, weights, "first-sight")
    after = collect(Path("after-shot"), cases, weights, "after-shot")
    assert first["baseline"] == after["baseline"]
    report = dict(states=first["states"], first=first, after=after, oracle_gain=first["oracle"] - after["oracle"],
                  windows={stage: f"{stage}/index.json" for stage in ("first-sight", "after-shot")})
    Path("shield-windows-index.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
