"""Compare native RTS policies by map family and distance, pairing complete map starts."""

import argparse
import hashlib
import json
import sys
from collections import Counter, defaultdict
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
guard = import_module("score-contact-forecast-opening-guard-v1")
paired = guard.caps.equal.paired


def normalize(cases, modes):
    configs = set()
    maps = {}
    for case in cases:
        seed = case["seed"]
        start = (case["family"], case["deployment"], case["mixed"])
        key = (seed, case["opponent"])
        if key in configs or maps.setdefault(seed, start) != start:
            raise ValueError(f"Invalid or repeated paired configuration {key}")
        configs.add(key)
        if {row["side"] for row in case["states"]} != {"Allied", "Enemy"} or len(case["states"]) != 2:
            raise ValueError(f"Both sides of {key} are required")
        for row in case["states"]:
            if len(row["outcomes"]) != len(modes) or any(win not in (-1, 0, 1) for win in row["outcomes"]):
                raise ValueError(f"Invalid native outcomes in {key}")
            if len(row["work"]) != len(modes):
                raise ValueError(f"Invalid forecast work in {key}")
            row["actions"] = [tuple(action) for action in row["actions"]]


def compare(cases, candidate, reference, modes):
    new, old = modes.index(candidate), modes.index(reference)
    games = [row for case in cases for row in case["states"]]
    swaps = Counter(row["outcomes"][new] - row["outcomes"][old] for row in games)
    totals = Counter()
    for case in cases:
        totals[case["seed"]] += sum(row["outcomes"][new] - row["outcomes"][old] for row in case["states"])
    decisive = sum(value != 0 for value in totals.values())
    stats = paired(cases, candidate, reference, modes)
    return dict(**stats, games=len(games), decisive_seeds=decisive, minimum_attainable_p=2.0 ** (-decisive),
                improved_games=sum(count for delta, count in swaps.items() if delta > 0),
                regressed_games=sum(count for delta, count in swaps.items() if delta < 0),
                points={name: mean((row["outcomes"][index] + 1) / 2 for row in games)
                        for name, index in ((candidate, new), (reference, old))},
                forecast_ticks={name: sum(sum(row["work"][index][:3]) for row in games)
                                for name, index in ((candidate, new), (reference, old))})


def adjust_holm(results):
    adjusted = 0.0
    ascending = sorted(results.values(), key=lambda row: row["exact_one_sided_p"])
    for remaining, row in zip(range(len(ascending), 0, -1), ascending, strict=True):
        adjusted = max(adjusted, min(1.0, row["exact_one_sided_p"] * remaining))
        row["p_holm"] = adjusted


def grouped(cases, fields):
    groups = defaultdict(list)
    for case in cases:
        key = "/".join(case[field] for field in fields)
        groups[key].append(case)
    return dict(sorted(groups.items()))


def assess(cases, candidate, reference, modes):
    rules = [case for case in cases if case["opponent"] == "rules"]
    model = modes.index(candidate)
    results = {"overall": compare(cases, candidate, reference, modes)}
    for fields in (("family",), ("deployment",), ("opponent",), ("family", "deployment")):
        subset = {name: compare(selected, candidate, reference, modes) for name, selected in grouped(cases, fields).items()}
        adjust_holm(subset)
        results["_and_".join(fields)] = subset
    results["rules_below_half"] = [
        {**{field: case[field] for field in ("family", "seed", "deployment")}, "points": points}
        for case in rules if (points := mean((row["outcomes"][model] + 1) / 2 for row in case["states"])) < .5]
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native_index", type=Path)
    parser.add_argument("--compare", dest="comparisons", nargs=2, action="append", required=True,
                        metavar=("CANDIDATE", "REFERENCE"))
    parser.add_argument("--guard", action="store_true", help="add frozen deferred-joint policies to the native results")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    raw = args.native_index.read_bytes()
    native = json.loads(raw)
    modes, cases = tuple(native["policies"]), native["cases"]
    if not cases or len(cases) * 2 != native["states"]:
        raise ValueError("Only complete native reports can be compared")
    normalize(cases, modes)
    deferred = {}
    if args.guard:
        for kind in ("fixed", "gated"):
            if f"{kind}-two-times" in modes:
                name = f"{kind}-guard"
                deferred[name] = guard.add_guard(cases, modes, kind)
                modes = (*modes, name)
    report = dict(native_index_sha256=hashlib.sha256(raw).hexdigest(), deferred=deferred, comparisons={
        f"{candidate}/{reference}": assess(cases, candidate, reference, modes)
        for candidate, reference in args.comparisons})
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({key: value["overall"] for key, value in report["comparisons"].items()}), flush=True)


if __name__ == "__main__":
    main()
