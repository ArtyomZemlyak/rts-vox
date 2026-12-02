#!/usr/bin/env python3
"""Locate RTS order selection errors by type and the available forecast branches."""

import argparse
import hashlib
import json
from itertools import combinations
from pathlib import Path
from statistics import mean

import train_contact_delayed_rank as stages


forecast = stages.forecast
LIMIT = stages.LIMIT


def gain(state, action):
    return 0.0 if action is None else state.options[action][1]


def inspect_state(state, short, long, weights):
    options = state.options
    oracle = max([0.0, *(row[1] for row in options.values())])
    within_budget = max(gain(state, forecast.select_action(orders, short, long))
                        for orders in combinations(sorted(options), min(LIMIT, len(options))))
    learned = forecast.cascade.ml_rank(options, weights, LIMIT)
    prefix = learned[:LIMIT - 1]
    target = forecast.cascade.fixed_rank((action for action in options if action[0] == 0 and action not in prefix), 1)
    rankings = {"fixed": forecast.cascade.fixed_rank(options, LIMIT), "learned": learned,
                "fixed-target-slot": prefix + target if target else learned}
    choices = {name: forecast.select_action(orders, short, long) for name, orders in rankings.items()}
    by_kind = {}
    for kind, name in enumerate(forecast.phase.KINDS):
        eligible = {action for action in options if action[0] == kind}
        action_max = max([0.0, *(gain(state, action) for action in eligible)])
        by_kind[name] = dict(legal=len(eligible), improvement=action_max, reaches_oracle=oracle > 0 and action_max == oracle,
                             shortlisted={policy: len(eligible.intersection(orders)) for policy, orders in rankings.items()},
                             finds_improvement={policy: any(action in eligible and gain(state, action) > 0 for action in orders)
                                                for policy, orders in rankings.items()},
                             selected_gain={policy: gain(state, action) if action in eligible else None
                                            for policy, action in choices.items()})
    return dict(family=state.family, seed=state.seed, deployment=state.deployment, opponent=state.opponent, side=state.side,
                baseline=(state.baseline + 1) / 2, oracle=oracle, reachable=within_budget, kinds=by_kind,
                policies={name: dict(orders=rankings[name], action=action, gain=gain(state, action),
                                     best_in_list=max([0.0, *(gain(state, order) for order in rankings[name])]))
                          for name, action in choices.items()})


def summarize(rows):
    baseline = mean(row["baseline"] for row in rows)
    policies = tuple(rows[0]["policies"])
    kinds = {}
    for name in forecast.phase.KINDS:
        data = [row["kinds"][name] for row in rows]
        kinds[name] = dict(legal_states=sum(row["legal"] > 0 for row in data), total_orders=sum(row["legal"] for row in data),
                          improvable=sum(row["improvement"] > 0 for row in data), reaches_oracle=sum(row["reaches_oracle"] for row in data),
                          policies={})
        for policy in policies:
            gains = [row["selected_gain"][policy] for row in data if row["selected_gain"][policy] is not None]
            kinds[name]["policies"][policy] = dict(selected=len(gains), improved=sum(gain > 0 for gain in gains),
                                                  worsened=sum(gain < 0 for gain in gains), net_points=sum(gains),
                                                  found=sum(row["finds_improvement"][policy] for row in data))
    return dict(states=len(rows), baseline=baseline, oracle=baseline + mean(row["oracle"] for row in rows),
                forecast_ceiling=baseline + mean(row["reachable"] for row in rows), kinds=kinds,
                policies={name: dict(points=baseline + mean(row["policies"][name]["gain"] for row in rows),
                                     shortlist_gap=mean(row["oracle"] - row["policies"][name]["best_in_list"] for row in rows),
                                     forecast_gap=mean(row["policies"][name]["best_in_list"] - row["policies"][name]["gain"]
                                                       for row in rows)) for name in policies})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("index", type=Path)
    parser.add_argument("weights", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    weights = list(map(int, args.weights.read_text(encoding="ascii").strip().split(",")))
    if len(weights) != forecast.interactions.WIDTH:
        raise ValueError("Expected the native shared shortlist weights")
    states, traces, extended = stages.read_stage(args.index)
    keys = [forecast.cascade.state_key(state) for state in states]
    rows = [inspect_state(state, traces[key], extended[key], weights) for state, key in zip(states, keys, strict=True)]
    report = dict(summary=summarize(rows), details=rows, digests={str(path): hashlib.sha256(path.read_bytes()).hexdigest()
                                                               for path in (args.index, args.weights)},
                  strata={field: {label: summarize([row for row in rows if row[field] == label])
                                  for label in sorted({row[field] for row in rows})}
                          for field in ("family", "deployment", "opponent")})
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report["summary"]), flush=True)


if __name__ == "__main__":
    main()
