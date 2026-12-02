#!/usr/bin/env python3
"""Apply the registered two-distance acceptance gate to native RTS forecast results."""

import argparse
import csv
import hashlib
import json
from pathlib import Path

from score_battle_ai_ml import summarize, verify_families


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify(protocol_path, candidate, tables):
    protocol = json.loads(protocol_path.read_bytes())
    names = ("minimum_arena_points", "minimum_family_mean_points", "maximum_holm_p_value_exclusive")
    if tuple(protocol[name] for name in names) != (0.5, 0.65, 0.05):
        raise ValueError("This scorer requires the registered family verification thresholds")
    if protocol["opponent"] != "Rules" or protocol["verification_seeds"].keys() != tables.keys():
        raise ValueError("The protocol needs both registered deployments against Rules")
    candidate_sha256 = digest(candidate)
    if protocol["candidate_sha256"] not in (None, candidate_sha256):
        raise ValueError("The candidate differs from the registered artifact")
    deployments = {}
    for deployment, path in tables.items():
        with path.open(newline="", encoding="utf-8") as file:
            rows = [dict(row, split="HOLDOUT") for row in csv.DictReader(file, delimiter="\t")]
        verification = verify_families(rows, protocol["verification_seeds"][deployment],
                                       protocol["variants_per_family"], deployment)
        deployments[deployment] = dict(**verification, **summarize(rows), table_sha256=digest(path))
    return dict(passed=all(result["gate_passed"] for result in deployments.values()),
                candidate_sha256=candidate_sha256, protocol_sha256=digest(protocol_path), deployments=deployments)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--protocol", required=True, type=Path)
    parser.add_argument("--candidate", required=True, type=Path)
    parser.add_argument("--close", required=True, type=Path)
    parser.add_argument("--approach", required=True, type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    report = verify(args.protocol, args.candidate, {"close": args.close, "approach": args.approach})
    rendered = json.dumps(report, indent=2)
    if args.out:
        args.out.write_text(rendered + "\n", encoding="utf-8")
    print(rendered)
    if not report["passed"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
