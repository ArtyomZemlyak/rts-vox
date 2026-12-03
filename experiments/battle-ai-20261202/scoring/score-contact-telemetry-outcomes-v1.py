"""Compare matched RTS branch rankers with and without forecast telemetry."""

import json
import os
import sys
from collections import defaultdict
from importlib import import_module
from pathlib import Path
from statistics import mean
from types import SimpleNamespace


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
corpus = import_module("score-contact-telemetry-corpus-v1")
after = corpus.transfer.long.after
exchange_features = import_module("contact_exchange_features")
forecast, paired = corpus.forecast, corpus.paired
BASE = paired.BASE
RUNS = corpus.contact.LAB / "runs"
HISTORY = RUNS / "rts-vox-contact-telemetry-history-v1/nodes/node_0" / corpus.OUTPUT
FRESH = RUNS / "rts-vox-contact-telemetry-fresh-v1/nodes/node_0" / corpus.OUTPUT
FIT = RUNS / "rts-vox-contact-telemetry-fit-v1/nodes/node_0/contact-telemetry-fit-index.json"
OUTPUT = {"fit": FIT.name, "transfer": "contact-telemetry-transfer-index.json"}
COMMON = {"scorer": Path(__file__).resolve(), "corpus": Path(corpus.__file__).resolve(),
          "after": Path(after.__file__).resolve(), "exchange": Path(exchange_features.__file__).resolve(),
          "history": HISTORY, "ridge": corpus.ASSETS["ridge-fit"], "pair-fit": corpus.ASSETS["pair-fit"]}
ASSETS = {"fit": COMMON, "transfer": {**COMMON, "fresh": FRESH, "fit": FIT}}
MODELS = ("score-only", "with-exchange", "with-maneuver")
MODES = ("heuristic", "terminal-rule", *MODELS)
MANEUVER_SCALES = (4, 4, 800, 4, 4, 1200, 12, 4) * 2
CHANGE_MARGIN = 0.10


def encode(row):
    _, _, trace, exchange, maneuver = row
    score = after.encode(trace[:3])
    activity = exchange_features.exchange_features(exchange[:3])
    routes = np.minimum(1, np.asarray(maneuver[:3]) / MANEUVER_SCALES).flatten()
    return score, np.concatenate((score, activity)), np.concatenate((score, activity, routes))


def load(index):
    manifest = json.loads(index.read_bytes())
    assert tuple(manifest["checkpoints"]) == corpus.CHECKPOINTS
    rows = []
    for case in manifest["cases"]:
        table = index.parent / case["table"]
        assert paired.digest(table) == case["sha256"]
        orders, ticks = corpus.read(table, tuple(case[field] for field in corpus.FIELDS), telemetry=True)
        assert ticks == case["ticks"]
        for side, data in orders.items():
            short = {action: row[2][:3] for action, row in data.items()}
            long = {action: row[2][3:4] for action, row in data.items()}
            known = {action: point for action, trace in short.items() if (point := after.terminal(trace)) is not None}
            actual = {action: row[1] for action, row in data.items()}
            assert all(actual[action] == (point + 1) / 2 for action, point in known.items())
            preview = SimpleNamespace(short=short)
            traces = {}
            for name, actions in case["slates"][side].items():
                options = (BASE, *(tuple(action) for action in actions))
                chosen = forecast.select_action(options[1:], short, long) or BASE
                current = after.terminal_rule(options, chosen, preview, known)
                traces[name] = dict(options=options, heuristic=chosen, current=current)
            rows.append(dict(seed=case["seed"], family=case["family"], deployment=case["deployment"],
                             opponent=case["opponent"], mixed=case["mixed"], side=side, traces=traces,
                             actual=actual, known=known, inputs={action: encode(row) for action, row in data.items()}))
    assert len(rows) == manifest["states"]
    return rows


def fit(rows):
    values = np.asarray([row["seed"] % 4 for row in rows])
    folds = {"full": np.ones(len(rows), dtype=bool)}
    for field in ("family", "deployment", "opponent", "mixed"):
        ids = np.asarray([row[field] for row in rows])
        folds.update({f"{field}/{key}": ids != key for key in sorted(set(ids))})
    folds.update({f"seed-group/{key}": values != key for key in sorted(set(values))})
    examples = []
    for index, row in enumerate(rows):
        pairs = set()
        for slate in row["traces"].values():
            origin = slate["current"]
            if origin not in row["known"]:
                pairs.update((origin, action) for action in slate["options"] if action != origin and action not in row["known"])
        for first, second in sorted(pairs):
            delta = [b - a for a, b in zip(row["inputs"][first], row["inputs"][second], strict=True)]
            advantage = row["actual"][second] - row["actual"][first]
            examples.append((index, delta, advantage, 1 / len(pairs)))
    assert examples
    selected, blocks, outcomes, mass = zip(*examples, strict=True)
    sample_weight = np.asarray(list(folds.values()))[:, selected] * mass
    batches = []
    for model, x in enumerate(zip(*blocks, strict=True)):
        features = np.asarray(x)
        penalty = np.diag([4] * 22 + [8] * (36 if model else 0) + [12] * (48 if model == 2 else 0))
        batches.append((features, sample_weight, np.asarray(outcomes), penalty))
    weights, timing = forecast.shortlist.fit(batches, True)
    return folds, list(zip(*weights, strict=True)), dict(**timing, comparisons=len(examples),
                                                       informative=sum(point != 0 for point in outcomes))


def score(row, weights):
    result = {}
    for name, slate in row["traces"].items():
        old, current = slate["heuristic"], slate["current"]
        picked = {"heuristic": old, "terminal-rule": current}
        ranks = {}
        for i, method in enumerate(MODELS):
            picked[method] = current
            if current in row["known"]:
                ranks[method] = dict(best=current, correct=0, ambiguous=0)
                continue
            # A predicted gain compares two orders in the same position, using only observations by tick 160.
            origin = row["inputs"][current][i]
            scores = {a: float((row["inputs"][a][i] - origin) @ weights[i] / forecast.phase.WEIGHT_SCALE)
                      for a in slate["options"] if a not in row["known"]}
            best = min(scores, key=lambda a: (-scores[a], a != current, a))
            different = {a: value for a, value in scores.items() if row["actual"][a] != row["actual"][current]}
            correct = sum(value * (row["actual"][a] - row["actual"][current]) > 0 for a, value in different.items())
            ranks[method] = dict(best=best, correct=correct, ambiguous=len(different))
            if scores[best] >= CHANGE_MARGIN:
                picked[method] = best
        result[name] = dict(orders=picked, points={k: row["actual"][a] for k, a in picked.items()},
                            oracle=max(row["actual"][a] for a in slate["options"]), ranks=ranks,
                            no_margin_points={method: row["actual"][rank["best"]] for method, rank in ranks.items()})
    return {**{field: row[field] for field in ("seed", "family", "deployment", "opponent", "mixed", "side")},
            "slates": result}


def summarize(rows, *, matched=False):
    reports = {}
    for name in rows[0]["slates"]:
        samples = [row["slates"][name] for row in rows]
        policies = {}
        for method in MODES:
            policies[method] = dict(points=mean(row["points"][method] for row in samples),
                                    improved=sum(row["points"][method] > row["points"]["heuristic"] for row in samples),
                                    regressed=sum(row["points"][method] < row["points"]["heuristic"] for row in samples),
                                    changes=sum(row["orders"][method] != row["orders"]["heuristic"] for row in samples))
        report = dict(policies=policies, oracle=mean(row["oracle"] for row in samples))
        report["ranking_diagnostics"] = {method: {
            "direction_correct": sum(row["ranks"][method]["correct"] for row in samples),
            "different_terminal_outcomes": sum(row["ranks"][method]["ambiguous"] for row in samples),
            "no_margin_points": mean(row["no_margin_points"][method] for row in samples),
        } for method in MODELS}
        if matched:
            blocks = defaultdict(list)
            for game, outcome in zip(rows, samples, strict=True):
                blocks[game["seed"], game["opponent"]].append(
                    dict(outcomes=[int(2 * outcome["points"][method] - 1) for method in MODES]))
            assert all(len(sides) == 2 for sides in blocks.values())
            cases = [dict(seed=seed, states=members) for (seed, _), members in blocks.items()]
            report["matched"] = {f"{method}/{control}": after.audit.paired(cases, method, control, MODES)
                                 for i, method in enumerate(MODELS) for control in ("heuristic", *MODELS[:i])}
        reports[name] = report
    return reports


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    role = request["role"]
    frozen = request["assets"]
    if frozen != {key: paired.digest(path) for key, path in ASSETS[role].items()}:
        raise ValueError("Frozen forecast telemetry model assets differ from the request")
    history = load(HISTORY)
    if role == "fit":
        folds, banks, timing = fit(history)
        samples = defaultdict(list)
        for (fold, mask), fitted in zip(folds.items(), banks, strict=True):
            split, _, label = fold.partition("/")
            if label:
                samples[split].extend(score(row, fitted) for row, seen in zip(history, mask, strict=True) if not seen)
        result = dict(assets=frozen, states=len(history), weights=dict(zip(MODELS, banks[0], strict=True)), timing=timing,
                      reports={key: summarize(rows) for key, rows in samples.items()})
        headline = result["reports"]["seed-group"]["expanded-refit"]
    else:
        fitted = json.loads(FIT.read_bytes())
        assert fitted["assets"]["history"] == frozen["history"]
        fresh = load(FRESH)
        assert {row["seed"] for row in history}.isdisjoint(row["seed"] for row in fresh)
        weights = [fitted["weights"][name] for name in MODELS]
        scores = [score(row, weights) for row in fresh]
        headline = summarize(scores, matched=True)["expanded-refit"]
        strata = {}
        for field in ("family", "deployment", "opponent", "mixed"):
            strata[field] = {key: summarize([row for row in scores if row[field] == key], matched=True)
                             for key in sorted({row[field] for row in scores})}
        result = dict(assets=frozen, states=len(scores), reports=summarize(scores, matched=True), strata=strata, rows=scores)
    Path(OUTPUT[role]).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"telemetry_points": headline["policies"]["with-maneuver"]["points"],
                      "states": result["states"], "expanded": headline}), flush=True)


if __name__ == "__main__":
    main()
