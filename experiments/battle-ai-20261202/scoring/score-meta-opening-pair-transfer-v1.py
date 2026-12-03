"""Replay a frozen joint shortlist on independently measured opening forecasts."""

import json
import sys
from copy import deepcopy
from importlib import import_module
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
coverage = import_module("score-meta-opening-pair-coverage-v1")
fresh = import_module("score-meta-opening-horizon-transfer-v1")
absolute, corpus, transfer = fresh.absolute, fresh.corpus, fresh.transfer
SOURCE = fresh.LAB / "runs/rts-vox-meta-horizon-transfer-v2/nodes/node_0" / fresh.OUTPUT
FIT = fresh.LAB / "runs/rts-vox-meta-opening-pair-cover/nodes/node_0" / coverage.OUTPUT
ASSETS = {**coverage.ASSETS, "scorer": Path(__file__).resolve(), "coverage": coverage.ASSETS["scorer"],
          "fresh_reader": fresh.ASSETS["scorer"], "fresh": SOURCE, "frozen_fit": FIT}
OUTPUT = "meta-opening-pair-transfer-index.json"
NEW = ("fixed-coverage-320", "joint-coverage-320")
MODES = (*fresh.MODES, *NEW)


def frozen_controls():
    fitted = json.loads(FIT.read_bytes())
    assert fitted["assets"]["source"] == transfer.digest(fresh.horizon.SOURCE)
    states, descriptions, manifest = absolute.read(json.loads(fresh.horizon.SOURCE.read_bytes()))
    keys = sorted(states)
    assert {key[0] for key in keys}.isdisjoint(fresh.SEEDS)
    _, geometry, delta, _, available = absolute.fitting_inputs(states, keys, descriptions, manifest)
    _, legal, labels = coverage.pair_design(geometry, states, keys, available, delta)
    approach = np.asarray([states[key][0][10] >= 64 for key in keys])
    ranks = {far: (labels[approach == far].mean(axis=1) * legal[approach == far]).mean(axis=0)
             for far in (False, True)}
    return ranks, np.asarray(fitted["weights"])


def read_native(record):
    tables = {}
    for info in record["tables"]:
        path = SOURCE.parent / info["table"]
        assert transfer.digest(path) == info["sha256"]
        tables[info["seed"], info["mixed"], info["kind"]] = absolute.load_table(path)
    assert len(tables) == 12
    return tables


def forecasts(tables, seed, mixed, ranks, coefficients):
    observations = {opponent: tables[seed, mixed, opponent] for opponent in corpus.OPPONENTS}
    descriptions = {key: json.loads(row["candidate_features"])
                    for key, row in tables[seed, mixed, "features"].items()}
    keys = sorted({key[:2] for key in descriptions})
    states = {key: (json.loads(observations["v18"][(*key, absolute.BASELINE)]["features"]), None)
              for key in keys}
    available = np.asarray([[descriptions[(*key, a)][0] for a in range(len(corpus.ACTIONS))] for key in keys],
                           dtype=bool)
    _, geometry = absolute.design_matrix(states, keys, descriptions, len(corpus.ACTIONS))
    # A dummy target keeps the feature construction identical to the training run.
    vectors, legal, _ = coverage.pair_design(geometry, states, keys, available,
                                             np.zeros((len(keys), len(corpus.OPPONENTS), len(corpus.ACTIONS))))
    values = vectors @ coefficients
    for i, key in enumerate(keys):
        fixed_score = ranks[states[key][0][10] >= 64]
        options = np.flatnonzero(legal[i])
        pairs = [coverage.PAIRS[max(options, key=lambda a: (score[a], -a))] for score in (fixed_score, values[i])]
        branches = {a: json.loads(observations["v18"][(*key, a)]["phase_trace"])
                    for a in range(len(corpus.ACTIONS))}
        choices = [fresh.horizon.choose(branches[absolute.BASELINE], pair, branches, fresh.LATE) for pair in pairs]
        outcomes = {opponent: [int(table[(*key, a)]["win"]) for a, _ in choices]
                    for opponent, table in observations.items()}
        yield key, pairs, choices, outcomes


def evaluate(record, tables, ranks, coefficients):
    cases = deepcopy(record["report"]["cases"])
    lookup = {(case["arena"], state["side"], case["mixed"], case["opponent"]): state
              for case in cases for state in case["states"]}
    work = dict(record["work"], **dict.fromkeys(NEW, 0))
    selections = {}
    for seed in fresh.SEEDS:
        for mixed in (False, True):
            for (arena, side), pairs, choices, outcomes_by_opponent in forecasts(tables, seed, mixed, ranks, coefficients):
                actions = [int(a) for a, _ in choices]
                for opponent, outcomes in outcomes_by_opponent.items():
                    state = lookup[arena, side, mixed, opponent]
                    state["actions"] = [*state["actions"], *actions]
                    state["outcomes"] = [*state["outcomes"], *outcomes]
                for name, (_, ticks) in zip(NEW, choices, strict=True):
                    work[name] += ticks
                selections[f"{absolute.ROSTERS[mixed]}/{arena}/{side}"] = [[int(a) for a in pair] for pair in pairs]
    assert all(len(s["actions"]) == len(MODES) for s in lookup.values())
    report = absolute.summarize(cases, MODES, NEW)
    alternatives = {opponent: absolute.audit.paired([c for c in cases if c["opponent"] == opponent],
                                                   NEW[1], NEW[0], MODES) for opponent in corpus.OPPONENTS}
    absolute.audit.adjust_holm(alternatives)
    report["joint_vs_fixed_coverage"] = alternatives
    return report, work, selections


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen pair transfer inputs differ from the request")
    record = json.loads(SOURCE.read_bytes())
    report, work, selections = evaluate(record, read_native(record), *frozen_controls())
    result = dict(assets=frozen, modes=MODES, report=report, work=work, selections=selections)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    points = report["groups"]["opponent"]
    print(json.dumps({"objective": points["v18"][NEW[1]] - points["v18"][NEW[0]],
                      "points": points, "work": work}), flush=True)


if __name__ == "__main__":
    main()
