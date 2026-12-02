"""Collect new RTS outcome trajectories for the two weakest development groups."""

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


MIDDLE = (180, 220, 260)
LIMIT = 2
BASE = corpus.contact.BASE
ASSETS = {**corpus.ASSETS, "scorer": Path(__file__).resolve(), "corpus": Path(corpus.__file__).resolve(),
          "selector": corpus.contact.SCRIPTS / "train_contact_expected_pair.py"}


def scopes():
    for roster in range(10):
        for offset, (family, deployment) in enumerate((("open", "close"), ("ridge", "approach"))):
            seed = 20263281 + 2 * roster + offset
            for opponent in corpus.contact.OPPONENTS:
                yield family, seed, deployment, (roster + offset) % 2 == 0, opponent


def selections(case, weights):
    table = Path(case["table"])
    assert hashlib.sha256(table.read_bytes()).hexdigest() == case["sha256"]
    groups = {"Allied": {}, "Enemy": {}}
    with table.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            groups[row["side"]][tuple(json.loads(row["action"]))] = row
    states = []
    for side, rows in groups.items():
        features = {key: (corpus.expand(json.loads(row["features"])),) for key, row in rows.items() if key != BASE}
        orders = corpus.ml_rank(features, weights, LIMIT)
        short = {key: json.loads(row["trajectory"]) for key, row in rows.items()}
        long = {key: [json.loads(row["forecast_long"])] for key, row in rows.items()}
        middle = {key: json.loads(row["forecast_middle"]) for key, row in rows.items()}
        assert all(len(points) == len(MIDDLE) for points in middle.values())
        heuristic = trajectory.heuristic_choice(orders, short)
        ordinary = select_action(orders, short, long) or BASE
        # A small unfinished exchange can reverse an apparent lead quickly.
        eligible = heuristic is not None and 0 < min(short[heuristic][-1][3:5]) and sum(short[heuristic][-1][3:5]) <= 3
        decisions = {"selective-320": ordinary}
        for index, horizon in enumerate(MIDDLE):
            if not eligible:
                decisions[str(horizon)] = ordinary
                continue
            checkpoints = {key: [middle[key][index]] for key in [BASE, *orders]}
            decisions[str(horizon)] = trajectory.heuristic_choice(orders, checkpoints) or BASE
        wins = {key: int(row["win"]) for key, row in rows.items()}
        states.append(dict(side=side, baseline=wins[BASE], eligible=eligible, decisions=decisions,
                           wins={key: wins[action] for key, action in decisions.items()}))
    return states


def summarize(rows):
    points = lambda outcomes: mean((win + 1) / 2 for win in outcomes)
    modes = ("selective-320", *(str(horizon) for horizon in MIDDLE))
    return dict(states=len(rows), eligible=sum(row["eligible"] for row in rows),
                baseline=points(row["baseline"] for row in rows),
                forecast_points={name: points(row["wins"][name] for row in rows) for name in modes},
                changed={name: dict(gains=sum(row["wins"][name] > row["wins"]["selective-320"] for row in rows),
                                    losses=sum(row["wins"][name] < row["wins"]["selective-320"] for row in rows))
                         for name in modes[1:]})


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    weights = [int(value) for value in corpus.early.GATED.read_text(encoding="ascii").split(",")]
    cases, pairs = [], []
    for scope in scopes():
        case = corpus.evaluate(scope, weights, threads=1, cohort="w", middle=MIDDLE)
        rows = selections(case, weights)
        cases.append(case)
        pairs.append(dict(family=case["family"], seed=case["seed"], opponent=case["opponent"], rows=rows))
    states = [row for pair in pairs for row in pair["rows"]]
    report = summarize(states)
    strata = {name: summarize([row for pair in pairs if pair[key] == name for row in pair["rows"]])
              for key in ("family", "opponent") for name in sorted({pair[key] for pair in pairs})}
    payload = dict(**report, cohort="w", checkpoints=list(corpus.CHECKPOINTS[:3]), extra_horizon=320,
                   middle=MIDDLE, cpu_seconds=sum(case["cpu_seconds"] for case in cases), strata=strata,
                   cases=cases, comparisons=pairs, points_180=report["forecast_points"]["180"])
    Path("forecast-weak-group-index.json").write_text(json.dumps(payload, indent=2), encoding="utf-8")
    print(json.dumps(dict(**report, points_180=payload["points_180"])), flush=True)


if __name__ == "__main__":
    main()
