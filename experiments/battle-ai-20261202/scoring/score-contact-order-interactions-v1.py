"""Measure marginal and interaction value of coordinated RTS orders."""

import json
import os
import sys
from collections import Counter
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

sys.path.insert(0, str(Path(__file__).resolve().parent))
followup = import_module("score-contact-current-followup-fit-v1")
opening = import_module("score-contact-decision-gaps-v1")
paired = opening.contact
BASE = paired.BASE
PAIR_KINDS = {2: "target-and-route", 4: "two-routes"}
OPENINGS = {name: opening.ASSETS[name] for name in ("ordinary", "difficult")}
OPENINGS["ridge-enriched"] = opening.LAB / "runs/rts-vox-contact-ridge-corpus-v1/nodes/node_0/contact-ridge-corpus-index.json"
ASSETS = {
    "scorer": Path(__file__).resolve(),
    "paired_reader": Path(paired.__file__).resolve(),
    "followup_loader": Path(followup.__file__).resolve(),
    "followup_reader": Path(followup.current.followup.__file__).resolve(),
    "followup": followup.SOURCE,
    **OPENINGS,
}
OUTPUT = "contact-order-interactions-index.json"


def components(action):
    kind, first, second = action
    left = (0, first, 0) if kind == 2 else (1, 0, first)
    return left, (1, 0, second)


def measure(cohort, case, side, outcomes):
    points = {action: (wdl + 1) / 2 for action, wdl in outcomes.items()}
    base = points[BASE]
    best_target = max((value for action, value in points.items() if action[0] == 0), default=base)
    best_route = max((value for action, value in points.items() if action[0] == 1), default=base)
    singles = max(base, best_target, best_route)
    full = max(points.values())
    counts = {name: Counter() for name in PAIR_KINDS.values()}
    examples = []
    for action, both in points.items():
        if action[0] not in PAIR_KINDS:
            continue
        kind = PAIR_KINDS[action[0]]
        counts[kind]["offered"] += 1
        if both > singles:
            counts[kind]["raises_menu_ceiling"] += 1
        left, right = components(action)
        if left not in points or right not in points:
            counts[kind]["unmatched"] += 1
            continue
        a, b = points[left], points[right]
        interaction = both - a - b + base
        strict = both > max(base, a, b)
        counts[kind]["matched"] += 1
        counts[kind]["positive_contrast"] += interaction > 0
        counts[kind]["negative_contrast"] += interaction < 0
        counts[kind]["strict_gain"] += strict
        counts[kind]["below_best_component"] += both < max(base, a, b)
        if strict or both > singles:
            examples.append(dict(action=action, parts=(left, right), points=(base, a, b, both),
                                 contrast=interaction, raises_menu_ceiling=both > singles))
    return dict(cohort=cohort, side=side, **{key: case[key] for key in ("seed", "family", "opponent", "deployment", "mixed")},
                points=dict(continue_order=base, target=max(base, best_target), route=max(base, best_route),
                            singles=singles, full=full), pairs=counts, examples=examples)


def read_openings(cohort, path):
    index = json.loads(path.read_bytes())
    if index["decision_stage"] != "first-sight" or index["checkpoints"] != paired.CHECKPOINTS:
        raise ValueError(f"Different first-contact scope in {path}")
    rows = []
    for case in index["cases"]:
        for side, labels in paired.read_table(path.parent / case["table"], case).items():
            rows.append(measure(cohort, case, side, {action: order.outcome for action, order in labels.items()}))
    if len(rows) != index["states"]:
        raise ValueError(f"Incomplete first-contact labels in {path}")
    return rows


def summarize(rows):
    points = {name: mean(row["points"][name] for row in rows) for name in rows[0]["points"]}
    counts = {name: sum((row["pairs"][name] for row in rows), Counter()) for name in PAIR_KINDS.values()}
    raised = [row for row in rows if row["points"]["full"] > row["points"]["singles"]]
    strict = [row for row in rows if any(count["strict_gain"] for count in row["pairs"].values())]
    return dict(games=len(rows), starts=len({row["seed"] for row in rows}), points=points,
                gain_from_pairs=sum(row["points"]["full"] - row["points"]["singles"] for row in raised) / len(rows),
                raised_games=len(raised),
                raised_starts=len({row["seed"] for row in raised}), strict_games=len(strict),
                strict_starts=len({row["seed"] for row in strict}), pairs=counts)


def report(rows):
    identities = [(row["seed"], row["opponent"], row["side"]) for row in rows]
    if len(identities) != len(set(identities)):
        raise ValueError("Duplicate battle state within a decision stage")
    summary = summarize(rows)
    return dict(summary=summary, fit_pair_model=summary["gain_from_pairs"] >= 0.025 and summary["strict_starts"] >= 5,
                strata={field: {str(key): summarize([row for row in rows if row[field] == key])
                                for key in sorted({row[field] for row in rows})}
                        for field in ("cohort", "family", "opponent", "deployment", "mixed")},
                informative_cases=[row for row in rows if row["examples"] or row["points"]["full"] > row["points"]["singles"]])


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {name: paired.digest(path) for name, path in ASSETS.items()}:
        raise ValueError("Frozen order interaction inputs have changed")
    first = [row for cohort, path in OPENINGS.items() for row in read_openings(cohort, path)]
    second = [measure("after-ridge", case, battle.side, {a: order.outcome for a, order in battle.orders.items()})
              for case, _, battle in followup.load_current()]
    reports = {"first": report(first), "second": report(second)}
    result = dict(assets=frozen, reports=reports,
                  scope="Existing, complete native menus. Points use the full battle and are diagnostic ceilings.")
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": max(value["summary"]["gain_from_pairs"] for value in reports.values()),
                      "stages": {name: value["summary"] for name, value in reports.items()}}), flush=True)


if __name__ == "__main__":
    main()
