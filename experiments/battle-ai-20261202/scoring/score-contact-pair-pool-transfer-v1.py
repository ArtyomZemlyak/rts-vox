"""Verify the frozen RTS route proposals and forecast scoring on unseen arenas."""

import json
import os
import sys
from collections import defaultdict
from importlib import import_module
from pathlib import Path


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

sys.path.insert(0, str(Path(__file__).resolve().parent))
pool = import_module("score-contact-pair-pool-v1")
after = import_module("score-contact-forecast-outcomes-v1")
corpus = import_module("score-contact-ridge-corpus-v1")
paired, swap, forecast = pool.paired, pool.swap, pool.forecast
RUNS = pool.conflict.RUNS
LABELS = RUNS / "rts-vox-contact-ridge-corpus-v1/nodes/node_0" / corpus.OUTPUT
FIT = RUNS / "rts-vox-contact-pair-pool-v1/nodes/node_0" / pool.OUTPUT
AFTER_FIT = RUNS / "rts-vox-contact-forecast-outcomes-v1/nodes/node_0" / after.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "pool": Path(pool.__file__).resolve(),
          "after": Path(after.__file__).resolve(), "corpus": Path(corpus.__file__).resolve(),
          "labels": LABELS, "fit": FIT, "after-fit": AFTER_FIT, "recent": pool.RECENT,
          "ridge": pool.ASSETS["previous_fit"], "prior": pool.ASSETS["prior"]}
OUTPUT = "contact-pair-pool-transfer-index.json"
MODES = (*pool.MODES, "guarded-original", "guarded-expanded")


def guarded(state, orders, weights):
    features, stopped = {}, {}
    for action in (paired.BASE, *orders):
        trace = state.short[action]
        known = after.terminal(trace)
        if known is None:
            features[action] = after.encode(trace)
        else:
            assert known == 2 * state.points[action] - 1
            stopped[action] = known
    incumbent = forecast.select_action(orders, state.short, state.long) or paired.BASE
    row = state, {"contact": orders}, {"contact": incumbent}, features, stopped
    result = after.score(row, weights)["slates"]["contact"]
    return result["choices"]["paired-guard"], result["policies"]["paired-guard"]


def evaluate(battle, prior, ridge, refit, expanded, after_weights):
    row = pool.score(pool.build(battle, prior), ridge, refit, expanded)
    for mode, source in (("guarded-original", "ridge-slate"), ("guarded-expanded", "expanded-refit")):
        orders = row["choices"][source]
        action, points = guarded(battle, orders, after_weights)
        row["policies"][mode] = points
        row.setdefault("changed_actions", {})[mode] = action
    return row


def report(rows):
    output = pool.report(rows)
    grouped = defaultdict(list)
    for row in rows:
        grouped[row["seed"], row["opponent"]].append({
            "outcomes": [int(2 * row["policies"][key] - 1) for key in MODES]})
    assert all(len(game) == 2 for game in grouped.values())
    comparisons = (("expanded-frozen", "ridge-slate"), ("expanded-refit", "ridge-slate"),
                   ("expanded-refit", "ridge-refit"), ("expanded-refit", "fixed-three"),
                   ("guarded-original", "ridge-slate"), ("guarded-expanded", "expanded-refit"),
                   ("guarded-expanded", "ridge-slate"))
    cases = [dict(seed=seed, states=members) for (seed, _), members in grouped.items()]
    output["matched"] = {}
    for variant, control in comparisons:
        delta = after.audit.paired(cases, variant, control, MODES)
        delta["improved"] = sum(row["policies"][variant] > row["policies"][control] for row in rows)
        delta["regressed"] = sum(row["policies"][variant] < row["policies"][control] for row in rows)
        output["matched"][f"{variant}/{control}"] = delta
    output["changed"] = [row for row in rows if any(row["policies"][variant] != row["policies"][control]
                                                   for variant, control in comparisons)]
    return output


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen pair-pool transfer assets differ from the request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    ridge = json.loads(ASSETS["ridge"].read_bytes())["weights"]["ridge-slate"]
    pool_fit = json.loads(FIT.read_bytes())
    after_fit = json.loads(AFTER_FIT.read_bytes())
    assert pool_fit["assets"]["previous_fit"] == after_fit["assets"]["previous_fit"] == frozen["ridge"]
    assert pool_fit["assets"]["recent"] == after_fit["assets"]["conflicts"] == frozen["recent"]
    assert pool_fit["assets"]["prior"] == after_fit["assets"]["prior"] == frozen["prior"]
    after_weights = tuple(after_fit["weights"][head] for head in after.MODELS)
    weights = pool_fit["weights"]
    manifest = json.loads(LABELS.read_bytes())
    assert {(c["family"], c["seed"], c["mixed"], c["deployment"], c["opponent"]) for c in manifest["cases"]} == set(corpus.scopes())
    new = swap.paired_battles(LABELS, "ridge-corpus-v1")
    old_history, old_difficult = swap.read_battles()
    tuned = {state.seed for state in (*old_history, *old_difficult)}
    tuned.update(case["seed"] for case in json.loads(pool.RECENT.read_bytes())["cases"])
    assert not tuned.intersection(state.seed for state in new)
    rows = [evaluate(state, prior, ridge, weights["ridge-refit"], weights["expanded-refit"], after_weights) for state in new]
    groups = {"ridge": [row for row in rows if row["family"] == "ridge"],
              "controls": [row for row in rows if row["family"] != "ridge"]}
    assert len(rows) == 64 and len(groups["ridge"]) == len(groups["controls"]) == 32
    output = {cohort: report(group) for cohort, group in groups.items()}
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, reports=output), indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"ridge_expanded_points": output["ridge"]["policies"]["expanded-refit"]["points"],
                      "policies": {cohort: report["policies"] for cohort, report in output.items()}}), flush=True)


if __name__ == "__main__":
    main()
