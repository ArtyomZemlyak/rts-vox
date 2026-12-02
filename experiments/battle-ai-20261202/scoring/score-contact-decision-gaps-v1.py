"""Audit where the first RTS contact decision gives up available match points."""

import json
import sys
from collections import defaultdict
from itertools import combinations
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts"))
import train_contact_paired_moves as contact


LAB = Path("D:/rts-vox-ml")
ASSETS = {
    "scorer": Path(__file__).resolve(),
    "prior": LAB / "close-opening/contact-abc-shortlist-v1/forecast-gated.txt",
    "ordinary": LAB / "runs/rts-vox-contact-paired-move-corpus-v1/nodes/node_0/paired-move-corpus-index.json",
    "difficult": LAB / "runs/rts-vox-contact-pair-weak-starts-v1/nodes/node_0/paired-move-weak-starts-index.json",
}
KINDS = {0: "target", 1: "route", 2: "target-and-route", 4: "two-routes"}


def evaluate(orders, weights):
    base = contact.BASE
    alternatives = sorted(action for action in orders if action != base)
    ordinary = {action: (orders[action].features,) for action in alternatives if action[0] != 4}
    pairs = [action for action in alternatives if action[0] == 4]
    short = {action: order.trajectory[:3] for action, order in orders.items()}
    long = {action: order.trajectory[3:4] for action, order in orders.items()}
    points = {action: (order.outcome + 1) / 2 for action, order in orders.items()}

    def ceiling(slate):
        return max(points[action] for action in (base, *slate))

    def replay(slate):
        return points[contact.forecast.select_action(slate, short, long) or base]

    fixed = contact.forecast.cascade.fixed_rank(ordinary, contact.SHORTLIST)
    learned = contact.forecast.cascade.ml_rank(ordinary, weights, contact.SHORTLIST)
    prefix = learned[:contact.SHORTLIST - 1]
    fixed_pair = [*prefix, min(pairs, key=lambda action: (sum(action[1:]), action))] if pairs else learned
    full = ceiling(alternatives)
    result = {
        "continue": points[base],
        "full_menu": full,
        "ordinary_menu": ceiling(ordinary),
        "full_forecast": replay(alternatives),
        "fixed_three": replay(fixed),
        "fixed_three_ceiling": ceiling(fixed),
        "learned_three": replay(learned),
        "learned_three_ceiling": ceiling(learned),
        "fixed_pair_slot": replay(fixed_pair),
        "fixed_pair_slot_ceiling": ceiling(fixed_pair),
        "best_up_to_three_after_forecast": max(
            replay(slate) for size in range(min(contact.SHORTLIST, len(alternatives)) + 1)
            for slate in combinations(alternatives, size)
        ),
    }
    for kind, name in KINDS.items():
        of_kind = [action for action in alternatives if action[0] == kind]
        result[f"{name}_unique_ceiling_gain"] = full - ceiling(
            action for action in alternatives if action[0] != kind
        )
        result[f"{name}_improves_continue"] = ceiling(of_kind) > points[base]
        possible = [replay([*prefix, action]) for action in of_kind if action not in prefix]
        result[f"{name}_last_slot_gain"] = max([result["learned_three"], *possible]) - result["learned_three"]
    result["oracle_last_slot_gain"] = max(result[f"{name}_last_slot_gain"] for name in KINDS.values())
    result["lost_in_learned_shortlist"] = full - result["learned_three_ceiling"]
    result["lost_after_learned_shortlist"] = result["learned_three_ceiling"] - result["learned_three"]
    result["best_up_to_three_gain"] = result["best_up_to_three_after_forecast"] - result["learned_three"]
    if not (result["best_up_to_three_gain"] >= result["oracle_last_slot_gain"] >= 0
            and result["lost_in_learned_shortlist"] >= 0 and result["lost_after_learned_shortlist"] >= 0):
        raise ValueError("Inconsistent forecast ceiling")
    return result


def summarize(rows):
    return {
        "games": len(rows),
        "starts": len({row["seed"] for row in rows}),
        "metrics": {key: mean(row["metrics"][key] for row in rows) for key in rows[0]["metrics"]},
        "nonzero": {key: sum(row["metrics"][key] > 0 for row in rows)
                    for key in rows[0]["metrics"] if key.endswith(("_gain", "_shortlist"))},
    }


def audit(path, weights):
    index = json.loads(path.read_bytes())
    if index["checkpoints"] != contact.CHECKPOINTS or index["decision_stage"] != "first-sight":
        raise ValueError(f"Unexpected checkpoint protocol in {path}")
    rows = []
    seen = set()
    for case in index["cases"]:
        identity = contact.case_key(case)
        if identity in seen:
            raise ValueError(f"Duplicate battle configuration {identity}")
        seen.add(identity)
        states = {row["side"]: row for row in case["states"]}
        for side, orders in contact.read_table(path.parent / case["table"], case).items():
            metrics = evaluate(orders, weights)
            evidence = states[side]
            for metric, field in (("continue", "baseline"), ("ordinary_menu", "ordinary"), ("full_menu", "combined")):
                if metrics[metric] != (evidence[field] + 1) / 2:
                    raise ValueError(f"Ceiling differs from native index in {identity}/{side}/{metric}")
            rows.append(dict(zip(("family", "seed", "deployment", "opponent"), identity), side=side, metrics=metrics))
    if not rows or len(rows) != index["states"]:
        raise ValueError(f"Incomplete cohort in {path}")
    groups = {}
    for fields in (("family",), ("deployment",), ("opponent",), ("family", "deployment")):
        selected = defaultdict(list)
        for row in rows:
            selected["/".join(row[field] for field in fields)].append(row)
        groups["_and_".join(fields)] = {key: summarize(group) for key, group in sorted(selected.items())}
    return {"overall": summarize(rows), "groups": groups, "rows": rows}


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if {key: contact.digest(path) for key, path in ASSETS.items()} != frozen:
        raise ValueError("Contact decision audit assets differ from the frozen request")
    weights = tuple(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    cohorts = {name: audit(ASSETS[name], weights) for name in ("ordinary", "difficult")}
    starts = [{row["seed"] for row in cohort["rows"]} for cohort in cohorts.values()]
    if starts[0] & starts[1]:
        raise ValueError("Audit cohorts share a map start")
    result = {"assets": frozen, "cohorts": cohorts}
    Path("contact-decision-gaps-index.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    summary = {name: cohort["overall"] for name, cohort in cohorts.items()}
    print(json.dumps({"learned_three_points": summary["ordinary"]["metrics"]["learned_three"],
                      "summary": summary}), flush=True)


if __name__ == "__main__":
    main()
