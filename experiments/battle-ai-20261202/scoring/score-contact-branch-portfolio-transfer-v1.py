"""Replay frozen RTS branch models on a new set of complete trajectories."""

import json
import os
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

sys.path.insert(0, str(Path(__file__).resolve().parent))
portfolio = import_module("score-contact-branch-portfolio-v1")
audit = import_module("score-contact-forecast-transfer-summary-v1")
conflict, swap, paired = portfolio.conflict, portfolio.swap, portfolio.paired
FIT = conflict.RUNS / "rts-vox-contact-branch-portfolio-v1/nodes/node_0" / portfolio.OUTPUT
LABELS = conflict.RUNS / "rts-vox-contact-slate-conflict-v1/nodes/node_0" / conflict.OUTPUT
OUTPUT = "contact-branch-portfolio-transfer-index.json"
ASSETS = {"scorer": Path(__file__).resolve(), "portfolio": Path(portfolio.__file__).resolve(),
          "conflict": Path(conflict.__file__).resolve(), "audit": Path(audit.__file__).resolve(),
          "fit": FIT, "labels": LABELS, "ridge": portfolio.ASSETS["previous_fit"], "prior": portfolio.ASSETS["prior"]}
MODES = ("fixed-three", "ordinary-three", "ridge-slate", *portfolio.MODES)


def evaluate(cases, observed, prior, weights, original):
    rows = []
    for battle in observed:
        outcome = portfolio.score(portfolio.build(battle, prior), weights, original, original)
        outcome["policies"].pop("ridge-refit")
        outcome["choices"].pop("ridge-refit")
        rows.append(outcome)
    report = swap.with_strata(rows)
    per_seed = {}
    for row in rows:
        per_seed.setdefault((row["seed"], row["opponent"]), {})[row["side"]] = row
    games = []
    for case in cases:
        group = per_seed[case["seed"], case["opponent"]]
        assert set(group) == {"Allied", "Enemy"}
        games.append(dict(case, states=[dict(side=side,
                                             outcomes=[int(2 * row["policies"][m] - 1) for m in MODES])
                                        for side, row in group.items()]))
    matched = {}
    for name in portfolio.MODES:
        for reference in MODES[:3]:
            delta = audit.paired(games, name, reference, MODES)
            delta["improved"] = sum(row["policies"][name] > row["policies"][reference] for row in rows)
            delta["regressed"] = sum(row["policies"][name] < row["policies"][reference] for row in rows)
            delta["worst_family_delta"] = min(
                mean(row["policies"][name] - row["policies"][reference] for row in rows if row["family"] == family)
                for family in {row["family"] for row in rows})
            matched[f"{name}/{reference}"] = delta
    return dict(**report, matched=matched)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen branch transfer assets differ from the request")
    fitted = json.loads(FIT.read_bytes())
    corpus = json.loads(LABELS.read_bytes())
    assert fitted["assets"]["prior"] == frozen["prior"] == corpus["assets"]["prior"]
    assert fitted["assets"]["previous_fit"] == frozen["ridge"] == corpus["assets"]["fit"]
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    weights = tuple(fitted["weights"][head] for head in portfolio.HEADS)
    ridge = json.loads(ASSETS["ridge"].read_bytes())["weights"]["ridge-slate"]
    battles = swap.paired_battles(LABELS, "transfer")
    training, difficult = swap.read_battles()
    tuned_seeds = {state.seed for state in (*training, *difficult)}
    by_seed = {}
    for case in corpus["cases"]:
        assert by_seed.setdefault(case["seed"], case["cohort"]) == case["cohort"]
        assert case["seed"] not in tuned_seeds
    reports = {}
    for cohort in ("fresh", "diagnostic"):
        cases = [case for case in corpus["cases"] if case["cohort"] == cohort]
        subset = [state for state in battles if by_seed[state.seed] == cohort]
        assert len(cases) * 2 == len(subset) == 40
        report = evaluate(cases, subset, prior, weights, ridge)
        frozen_control = corpus["reports"][cohort]["summary"]["points"]["ridge-slate"]
        assert report["policies"]["ridge-slate"]["points"] == frozen_control
        reports[cohort] = report
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, reports=reports), indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"fresh_portfolio_points": reports["fresh"]["policies"]["branch-portfolio"]["points"],
                      "policies": {name: report["policies"] for name, report in reports.items()}}), flush=True)


if __name__ == "__main__":
    main()
