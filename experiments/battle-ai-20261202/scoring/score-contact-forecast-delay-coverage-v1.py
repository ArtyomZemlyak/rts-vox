"""Compare which RTS orders can alter the outcome before and after waiting."""

import csv
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
corpus = import_module("score-contact-forecast-corpus-v1")
from train_contact_expected_pair import select_action, trajectory


DELAY = 40
LIMIT = 3
BASE = corpus.contact.BASE
EARLY_INDEX = corpus.contact.LAB / "runs/rts-vox-contact-forecast-corpus-v1/nodes/node_0/forecast-corpus-index.json"
ASSETS = {**corpus.ASSETS, "scorer": Path(__file__).resolve(), "corpus": Path(corpus.__file__).resolve(),
          "selector": corpus.contact.SCRIPTS / "train_contact_expected_pair.py", "early-index": EARLY_INDEX}


def load_table(path, expected_digest):
    assert hashlib.sha256(path.read_bytes()).hexdigest() == expected_digest, path
    with path.open(newline="", encoding="utf-8") as file:
        rows = {"Allied": {}, "Enemy": {}}
        for row in csv.DictReader(file, delimiter="\t"):
            action = tuple(json.loads(row["action"]))
            assert action not in rows[row["side"]], (path, row["side"], action)
            rows[row["side"]][action] = row
    return rows


def analyze(rows, weights):
    short = {action: json.loads(row["trajectory"]) for action, row in rows.items()}
    long = {action: [json.loads(row["forecast_long"])] for action, row in rows.items()}
    wins = {action: int(row["win"]) for action, row in rows.items()}
    features = {action: (corpus.expand(json.loads(row["features"])),) for action, row in rows.items() if action != BASE}
    fixed = corpus.fixed_rank(features, LIMIT)
    gated = corpus.ml_rank(features, weights, LIMIT)
    policies = {}
    for name, shortlist in (("fixed", fixed), ("gated", gated)):
        pick = select_action(shortlist, short, long) or BASE
        policies[name] = dict(action=pick, win=wins[pick], shortlist=shortlist,
                              shortlist_oracle=max(wins[action] for action in [BASE, *shortlist]))
    full = trajectory.heuristic_choice(features, long) or BASE
    return dict(tick=int(rows[BASE]["tick"]), baseline=wins[BASE], score=rows[BASE]["score"],
                oracle=max(wins.values()), alternatives=len(features), full_320=wins[full], policies=policies)


def compare_case(first, late, weights):
    prev = load_table(EARLY_INDEX.parent / first["table"], first["sha256"])
    curr = load_table(Path(late["table"]), late["sha256"])
    result = []
    for side in prev:
        early, delay = analyze(prev[side], weights), analyze(curr[side], weights)
        assert (early["baseline"], early["score"]) == (delay["baseline"], delay["score"]), (first, side)
        assert delay["tick"] == -1 or early["tick"] >= 0 and delay["tick"] >= early["tick"] + DELAY, (first, side)
        prior = early["policies"]
        fallback = {model: delay["policies"][model]["win"] if decision["action"] == BASE else decision["win"]
                    for model, decision in prior.items()}
        result.append(dict(side=side, early=early, delay=delay, fallback=fallback))
    return result


def summarize(rows):
    points = lambda outcomes: mean((win + 1) / 2 for win in outcomes)
    states = len(rows)
    oracle_first = points(row["early"]["oracle"] for row in rows)
    oracle_late = points(row["delay"]["oracle"] for row in rows)
    union = points(max(row["early"]["oracle"], row["delay"]["oracle"]) for row in rows)
    models = {model: dict(early=points(row["early"]["policies"][model]["win"] for row in rows),
                          delay=points(row["delay"]["policies"][model]["win"] for row in rows),
                          fallback=points(row["fallback"][model] for row in rows),
                          retries=sum(row["early"]["policies"][model]["action"] == BASE
                                      and row["delay"]["alternatives"] > 0 for row in rows))
              for model in ("fixed", "gated")}
    return dict(states=states, baseline=points(row["early"]["baseline"] for row in rows),
                oracle_first=oracle_first, oracle_late=oracle_late, oracle_union=union,
                oracle_union_gain=union - oracle_first,
                stronger_late=sum(row["delay"]["oracle"] > row["early"]["oracle"] for row in rows),
                stronger_early=sum(row["delay"]["oracle"] < row["early"]["oracle"] for row in rows),
                full_320={stage: points(row[stage]["full_320"] for row in rows) for stage in ("early", "delay")},
                models=models)


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    index = json.loads(EARLY_INDEX.read_bytes())
    weights = [int(value) for value in corpus.early.GATED.read_text(encoding="ascii").split(",")]
    cases, pairs = [], []
    fields = ("family", "seed", "deployment", "mixed", "opponent")
    for first in index["cases"]:
        scope = tuple(first[field] for field in fields)
        late = corpus.evaluate(scope, weights, delay=DELAY, cohort="s")
        states = compare_case(first, late, weights)
        cases.append(late)
        pairs.append({**dict(zip(fields, scope, strict=True)), "states": states, "early_table": first["table"],
                      "early_sha256": first["sha256"], "delay_table": late["table"], "delay_sha256": late["sha256"]})
        name = f"delay-pair-{late['family']}-{late['seed']}-{late['opponent']}.json"
        Path(name).write_text(json.dumps(pairs[-1], indent=2), encoding="utf-8")
    report = summarize([row for pair in pairs for row in pair["states"]])
    strata = {name: summarize([row for pair in pairs if pair[field] == name for row in pair["states"]])
              for field in ("family", "deployment", "opponent") for name in sorted({pair[field] for pair in pairs})}
    payload = dict(**report, cohort="s", delay=DELAY, checkpoints=index["checkpoints"], extra_horizon=index["extra_horizon"],
                   early_index_sha256=request["early-index"], cpu_seconds=sum(case["cpu_seconds"] for case in cases),
                   cases=cases, pairs=pairs, strata=strata)
    Path("forecast-delay-coverage-index.json").write_text(json.dumps(payload, indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
