#!/usr/bin/env python3
"""Compare which RTS orders work at the first line of sight and after a shot."""

import argparse
import csv
import hashlib
import json
from pathlib import Path
from statistics import mean

import train_contact_expected_pair as contact


BASE = contact.phase.BASE
LIMIT = 3
CASE_FIELDS = ("family", "seed", "deployment", "mixed", "opponent")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def load_index(path):
    index = json.loads(path.read_bytes())
    if index["checkpoints"] != [40, 80, 160] or index["extra_horizon"] != 320:
        raise ValueError(f"{path} needs the same short and extended forecasts")
    cases = {}
    for case in index["cases"]:
        key = tuple(case[field] for field in CASE_FIELDS)
        if key in cases:
            raise ValueError(f"Duplicate battle configuration in {path}")
        cases[key] = (path.parent / case["table"], case["sha256"])
    return cases


def load_table(path, expected_digest):
    if digest(path) != expected_digest:
        raise ValueError(f"Battle table digest mismatch in {path}")
    records = {"Allied": {}, "Enemy": {}}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            actions = records[row["side"]]
            key = tuple(json.loads(row["action"]))
            if key in actions:
                raise ValueError(f"Duplicate order in {path}/{row['side']}")
            actions[key] = row
    return records


def analyze_orders(rows, weights):
    ticks = {int(row["tick"]) for row in rows.values()}
    if BASE not in rows or len(ticks) != 1:
        raise ValueError("Every order needs the same native decision tick and a baseline")
    short = {action: json.loads(row["trajectory"]) for action, row in rows.items()}
    long = {action: [json.loads(row["forecast_long"])] for action, row in rows.items()}
    wins = {action: int(row["win"]) for action, row in rows.items()}
    features = {action: (contact.interactions.expand(json.loads(row["features"])),)
                for action, row in rows.items() if action != BASE}
    if any(win not in (-1, 0, 1) for win in wins.values()):
        raise ValueError("Invalid native order outcomes")
    policies = {}
    ranked = (("fixed", contact.cascade.fixed_rank(features, LIMIT)),
              ("learned", contact.cascade.ml_rank(features, weights, LIMIT)))
    for name, shortlist in ranked:
        choice = contact.select_action(shortlist, short, long)
        policies[name] = dict(action=choice, win=wins[choice or BASE])
    return dict(tick=int(rows[BASE]["tick"]), baseline=wins[BASE], score=rows[BASE]["score"],
                oracle=max(wins.values()), alternatives=len(features), policies=policies)


def compare_case(first, later, weights):
    early_tables, late_tables = load_table(*first), load_table(*later)
    comparisons = []
    for side in early_tables:
        opening = analyze_orders(early_tables[side], weights)
        contact = analyze_orders(late_tables[side], weights)
        if (opening["baseline"], opening["score"]) != (contact["baseline"], contact["score"]):
            raise ValueError(f"The controls changed across stages for {first[0]}/{side}")
        if contact["tick"] >= 0 and not 0 <= opening["tick"] <= contact["tick"]:
            raise ValueError(f"Invalid order of selection stages for {first[0]}/{side}")
        fallback = {model: contact["policies"][model]["win"] if choice["action"] is None else choice["win"]
                    for model, choice in opening["policies"].items()}
        comparisons.append(dict(side=side, opening=opening, contact=contact, fallback=fallback))
    return comparisons


def summarize(rows):
    def points(outcomes):
        return mean((win + 1) / 2 for win in outcomes)

    return dict(
        states=len(rows), baseline=points(row["opening"]["baseline"] for row in rows),
        oracle_opening=points(row["opening"]["oracle"] for row in rows),
        oracle_contact=points(row["contact"]["oracle"] for row in rows),
        oracle_both=points(max(row["opening"]["oracle"], row["contact"]["oracle"]) for row in rows),
        better_opening=sum(row["opening"]["oracle"] > row["contact"]["oracle"] for row in rows),
        better_contact=sum(row["contact"]["oracle"] > row["opening"]["oracle"] for row in rows),
        policies={name: dict(
            opening=points(row["opening"]["policies"][name]["win"] for row in rows),
            contact=points(row["contact"]["policies"][name]["win"] for row in rows),
            opening_then_contact=points(row["fallback"][name] for row in rows),
            retries=sum(row["opening"]["policies"][name]["action"] is None
                        and row["contact"]["alternatives"] > 0 for row in rows))
            for name in ("fixed", "learned")})


def run(first, later, weights):
    opening, contact = load_index(first), load_index(later)
    if opening.keys() != contact.keys():
        raise ValueError("Both decision stages must describe the same map, roster and opponent configurations")
    pairs = [dict(**dict(zip(CASE_FIELDS, key, strict=True)), openings_sha256=opening[key][1],
                  contact_sha256=contact[key][1], states=compare_case(opening[key], contact[key], weights))
             for key in sorted(opening)]
    rows = [row for pair in pairs for row in pair["states"]]
    return dict(summary=summarize(rows), pairs=pairs, strata={
        field: {value: summarize([row for pair in pairs if pair[field] == value for row in pair["states"]])
                for value in sorted({pair[field] for pair in pairs})}
        for field in ("family", "deployment", "opponent")})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prior", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("first", type=Path)
    parser.add_argument("after_shot", type=Path)
    args = parser.parse_args()
    weights = [int(value) for value in args.prior.read_text(encoding="ascii").strip().split(",")]
    if len(weights) != contact.interactions.WIDTH:
        raise ValueError("Expected a shared 90-coefficient shortlist")
    report = run(args.first, args.after_shot, weights)
    report["digests"] = {str(path): digest(path) for path in (args.prior, args.first, args.after_shot)}
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report["summary"]), flush=True)


if __name__ == "__main__":
    main()
