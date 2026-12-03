"""Separate menu coverage from scoring error at a fixed RTS forecast limit."""

import json
import sys
from importlib import import_module
from itertools import combinations
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
slate = import_module("score-contact-slate-v1")
swap, paired, forecast = slate.swap, slate.paired, slate.forecast
ASSETS = {**slate.ASSETS, "scorer": Path(__file__).resolve(), "slate": Path(slate.__file__).resolve(),
          "previous_fit": swap.audit.LAB / "runs/rts-vox-contact-slate-v1/nodes/node_0/contact-slate-index.json"}
TYPE_NAMES = swap.audit.KINDS


def audit(battle, prior, weights):
    example = slate.build_example(battle, prior)
    ranked = forecast.cascade.ml_rank(battle.ordinary, prior, len(battle.ordinary))
    leader = tuple(ranked[:slate.LIMIT])
    controlled = slate.score(example, weights)["policies"]
    pool = set(leader)
    for candidate in example["alternatives"]:
        pool.update(candidate)
    full = sorted(set(battle.ordinary).union(battle.pairs))

    def replay(orders):
        chosen = forecast.select_action(orders, battle.short, battle.long) or paired.BASE
        return battle.points[chosen]

    def reachable(menu):
        limit = min(slate.LIMIT, len(menu))
        upper = max(battle.points[order] for order in (*menu, paired.BASE))
        best = 0.0
        for orders in combinations(sorted(menu), limit):
            best = max(best, replay(orders))
            if best == upper:
                break
        return best

    restricted = max([example["standard"][1], *(result[1] for _, result in example["alternatives"].values())])
    full_menu = reachable(full)
    terminal = max(battle.points.values())
    omitted = {kind: [order for order in full if order not in pool and order[0] == kind]
               for kind in TYPE_NAMES}
    richest = {}
    for kind, choices in omitted.items():
        richest[TYPE_NAMES[kind]] = max([restricted, *(reachable(pool | {order}) for order in choices)])
    additions = [next((command for command in ranked if command[0] == kind and command not in pool), None)
                 for kind in (0, 1, 2)]
    pair = next((order for order in sorted(battle.pairs, key=lambda a: (sum(a[1:]), a)) if order not in pool), None)
    expanded = reachable(pool.union(order for order in (*additions, pair) if order is not None))
    if not restricted <= expanded <= full_menu <= terminal:
        raise ValueError(f"Unordered policy ceilings in {battle.seed}/{battle.side}")
    return dict(family=battle.family, seed=battle.seed, deployment=battle.deployment, opponent=battle.opponent,
                side=battle.side, menu=len(full), pool=len(pool), least_restricted=expanded, terminal=terminal,
                full_menu=full_menu, restricted=restricted, best_addition_by_type=richest, **controlled)


def summarize(rows):
    return dict(games=len(rows), map_starts=len({row["seed"] for row in rows}),
                points={key: mean(row[key] for row in rows)
                        for key in ("fixed-three", "ordinary-three", *slate.MODELS, "restricted",
                                    "least_restricted", "full_menu", "terminal")},
                excluded_outcomes=sum(row["full_menu"] > row["restricted"] for row in rows),
                recoverable_by_expansion=sum(row["least_restricted"] > row["restricted"] for row in rows),
                mean_menu=mean(row["menu"] for row in rows), mean_pool=mean(row["pool"] for row in rows),
                improvable_by_type={name: sum(row["best_addition_by_type"][name] > row["restricted"] for row in rows)
                                    for name in TYPE_NAMES.values()})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Coverage assets differ from the frozen request")
    previous = json.loads(ASSETS["previous_fit"].read_bytes())
    if previous["assets"] != {key: paired.digest(path) for key, path in slate.ASSETS.items()}:
        raise ValueError("The previous models came from different data")
    weights = tuple(previous["weights"][model] for model in slate.MODELS)
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    train, difficult = swap.read_battles()
    result = {}
    for split, battles in (("train", train), ("difficult", difficult)):
        rows = [audit(battle, prior, weights) for battle in battles]
        strata = {}
        for field in ("family", "deployment", "opponent"):
            strata[field] = {label: summarize([row for row in rows if row[field] == label])
                             for label in sorted({row[field] for row in rows})}
        result[split] = dict(summary=summarize(rows), strata=strata, rows=rows)
    Path("contact-slate-coverage-index.json").write_text(json.dumps(dict(assets=frozen, cohorts=result), indent=2) + "\n",
                                                         encoding="utf-8")
    print(json.dumps({"full_menu_points": result["difficult"]["summary"]["points"]["full_menu"],
                      "summary": {name: cohort["summary"] for name, cohort in result.items()}}), flush=True)


if __name__ == "__main__":
    main()
