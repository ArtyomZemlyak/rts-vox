"""Separate second-order proposal errors from short-preview acceptance errors."""

import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
current = import_module("score-contact-current-followup-fit-v1")
model = current.model
BASE = current.BASE
MARGIN = model.forecast.trajectory.HEURISTIC_MARGIN
ASSETS = {"scorer": Path(__file__).resolve(), "source": current.SOURCE, "loader": Path(current.__file__).resolve(),
          "replay": Path(current.current.__file__).resolve(), "followup": Path(current.current.followup.__file__).resolve()}
OUTPUT = "contact-followup-errors-index.json"
SLOTS = ("fixed-80", "prior-80", "learned-80")


def audit(row, battle, case):
    orders = battle.orders
    base = orders[BASE].outcome
    improving = {a for a, move in orders.items() if move.outcome > base}
    margins = {key: round(order.score80 - orders[BASE].score80, 6) for key, order in orders.items()}
    eligible = {a for a, margin in margins.items() if margin >= MARGIN}
    first = tuple(row["first_action"])
    cutoff_pick = min(eligible, key=lambda a: (-margins[a], a), default=BASE)
    best = max(order.outcome for order in orders.values())
    available = improving & eligible
    gates = {name: tuple(row["checked"][slot]) for slot, name in enumerate(SLOTS, start=2)}
    return dict(seed=battle.seed, side=battle.side, opponent=battle.opponent, family=battle.family,
                deployment=battle.deployment, mixed=case["mixed"], first=first, baseline=base, oracle=best,
                cutoff_ranked=orders[cutoff_pick].outcome,
                cutoff_oracle=max((orders[a].outcome for a in available), default=base),
                candidates={name: dict(outcome=orders[a].outcome, eligible=a in eligible,
                                       selected=a, margin=margins[a]) for name, a in gates.items()},
                eligible_improvements=len(available),
                helpful=[dict(action=a, outcome=orders[a].outcome, margin=margins[a]) for a in sorted(improving)],
                strongest_margin=margins[cutoff_pick], passed_margin=len(eligible))


def summarize(rows):
    points = {name: mean((row[name] + 1) / 2 for row in rows)
              for name in ("baseline", "oracle", "cutoff_oracle", "cutoff_ranked")}
    useful = [row for row in rows if row["oracle"] > row["baseline"]]
    return dict(games=len(rows), points=points, opportunities=len(useful),
                no_improving_candidate_passes=sum(row["eligible_improvements"] == 0 for row in useful),
                passing_improvement_ranks_behind=sum(row["eligible_improvements"] > 0 and
                                                     row["cutoff_ranked"] <= row["baseline"] for row in useful),
                ranked_improvements=sum(row["cutoff_ranked"] > row["baseline"] for row in rows),
                ranked_regressions=sum(row["cutoff_ranked"] < row["baseline"] for row in rows),
                slots={name: dict(offered_improvements=sum(row["candidates"][name]["outcome"] > row["baseline"] for row in rows),
                                  offered_improvements_passing=sum(row["candidates"][name]["eligible"]
                                                                  and row["candidates"][name]["outcome"] > row["baseline"]
                                                                  for row in rows))
                       for name in SLOTS})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: model.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen timeline audit assets differ from the request")
    rows = [audit(row, battle, case) for case, row, battle in current.load_current()]
    summary = summarize(rows)
    groups = {"after-continue": summarize([row for row in rows if row["first"] == BASE]),
              "after-change": summarize([row for row in rows if row["first"] != BASE])}
    result = dict(assets=frozen, margin=MARGIN, summary=summary, groups=groups,
                  episodes=[row for row in rows if row["oracle"] > row["baseline"] or row["cutoff_ranked"] < row["baseline"]])
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["points"]["cutoff_oracle"], **summary}), flush=True)


if __name__ == "__main__":
    main()
