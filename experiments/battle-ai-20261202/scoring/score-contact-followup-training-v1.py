"""Fit the second RTS order on states reached after actual first orders."""

import json
import os
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean

# These are local to the standalone scorer and keep the CPU reference bounded.
if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
recorded = import_module("score-contact-recorded-followups-v1")
model = import_module("score-contact-followup-outcome-v1")
LAB = recorded.contact.LAB
ASSETS = {**model.ASSETS, "trainer": Path(__file__).resolve(), "recorded_scorer": Path(recorded.__file__).resolve(),
          "recorded": LAB / "runs/rts-vox-contact-recorded-followups-v1/nodes/node_0/contact-recorded-followups-index.json",
          "previous_fit": LAB / "runs/rts-vox-contact-followup-outcome-fit-v2/nodes/node_0/contact-followup-outcome-fit.json",
          "open_eval": LAB / "runs/rts-vox-contact-followup-v1/nodes/node_0/contact-followup-index.json"}


def load_case(root, case):
    seen = set()
    for replay in case["replays"]:
        table = root / replay["table"]
        if recorded.paired.digest(table) != replay["sha256"]:
            raise ValueError(f"Recorded second orders differ from the index in {table}")
        sides, identities = recorded.followup.read_labels(table, recorded.scope_arena(case))
        for state in replay["states"]:
            side = state["side"]
            deadline, first, work, tick = identities[side]
            labels = sides[side]
            if (deadline, first, tick, labels[model.BASE]["outcome"], len(labels) - 1) != (
                    state["first_tick"], tuple(state["first_action"]), state["tick"],
                    state["continuation"], state["alternatives"]) or any(work):
                raise ValueError(f"Second-order replay does not match the recorded first order in {table}/{side}")
            if tick < 0:
                continue
            if (side, first) in seen:
                raise ValueError(f"Repeated first-order trajectory in {table}/{side}")
            seen.add((side, first))
            orders = {action: model.Order(row["features"], float(row["preview_score"]), row["outcome"])
                      for action, row in labels.items()}
            yield model.Battle("after-recorded-order", *recorded.paired.case_key(case), side, orders)


def load_recorded(path):
    index = json.loads(path.read_bytes())
    if index["delay"] != recorded.followup.DELAY or index["followup_horizon"] != recorded.followup.LATE_HORIZON:
        raise ValueError("The acquired second orders use a different timeline")
    cases = index["cases"]
    expected = {(cohort, *recorded.paired.case_key(case)): case["sha256"] for cohort, _, case in recorded.jobs()}
    actual = {(case["cohort"], *recorded.paired.case_key(case)): case["original_sha256"] for case in cases}
    if actual != expected or len(cases) != len(expected):
        raise ValueError("The recorded training index is incomplete or comes from a different cohort")
    rows = [row for case in cases for row in load_case(path.parent, case)]
    if len(rows) != index["summary"]["labelled_contexts"]:
        raise ValueError("The number of measured second-order contexts differs from the index")
    return rows


def evaluate(battle, prior, static, gate):
    row = model.evaluate(battle, prior, static, gate)
    for name, result in row["policies"].items():
        offered = result["action"] if name == "direct" else result["checked"]
        result["offered_outcome"] = battle.orders[offered].outcome
    return row


def summarize(results):
    summary = model.summarize(results)
    for name, metrics in summary["policies"].items():
        bounds = [max(row["baseline"], row["policies"][name]["offered_outcome"]) for row in results]
        metrics["shortlist_gap"] = mean((row["oracle"] - bound) / 2
                                        for row, bound in zip(results, bounds, strict=True))
        metrics["acceptance_gap"] = mean((bound - row["policies"][name]["outcome"]) / 2
                                         for row, bound in zip(results, bounds, strict=True))
    summary["strata"] = {}
    for field in ("family", "deployment", "opponent"):
        groups = {}
        for row in results:
            groups.setdefault(row[field], []).append(row)
        summary["strata"][field] = {
            label: model.summarize(rows) for label, rows in sorted(groups.items())
        }
    return summary


def run_fit(training, recorded_cases, evaluation, prior):
    # Removing a seed here also removes its earlier labels in the historical cohorts.
    groups = sorted({row.seed % 4 for row in recorded_cases})
    folds = {"full": np.ones(len(training), dtype=bool)}
    for group in groups:
        folds[f"seed-group/{group}"] = np.asarray([row.seed % 4 != group for row in training])
    for family in sorted({row.family for row in recorded_cases}):
        folds[f"family/{family}"] = np.asarray([row.family != family for row in training])
    (static, gate), timing = model.fit(training, folds)
    held = {}
    for fold, a, b in zip(folds, static, gate, strict=True):
        split, _, value = fold.partition("/")
        if split == "seed-group":
            selected = [row for row in recorded_cases if row.seed % 4 == int(value)]
        elif split == "family":
            selected = [row for row in recorded_cases if row.family == value]
        else:
            continue
        held.setdefault(split, []).extend(evaluate(row, prior, a, b) for row in selected)
    if any(len(rows) != len(recorded_cases) for rows in held.values()):
        raise ValueError("Every recorded context needs one prediction per held-out protocol")
    transfer = [evaluate(row, prior, static[0], gate[0]) for row in evaluation]
    return dict(static=static[0], gate=gate[0], timing=timing,
                held_out={split: summarize(rows) for split, rows in held.items()},
                open_transfer=summarize(transfer), predictions=transfer)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    digests = {key: recorded.paired.digest(path) for key, path in ASSETS.items()}
    if frozen != digests:
        raise ValueError("Second-order training assets differ from the frozen request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    fresh = load_recorded(ASSETS["recorded"])
    historical = model.sources()
    evaluation = model.load_followup(ASSETS["open_eval"])
    if {row.seed for row in evaluation} & {row.seed for row in (*fresh, *historical)}:
        raise ValueError("An open evaluation start was used to fit the model")
    previous = json.loads(ASSETS["previous_fit"].read_bytes())
    if previous["assets"] != {key: digests[key] for key in model.ASSETS}:
        raise ValueError("The previous model used different historical inputs")
    baseline = [evaluate(row, prior, previous["static"], previous["gate"]) for row in evaluation]
    variants = {"recorded": run_fit(fresh, fresh, evaluation, prior),
                "combined": run_fit([*historical, *fresh], fresh, evaluation, prior)}
    result = dict(assets=digests, historical_battles=len(historical), recorded_contexts=len(fresh),
                  baseline=summarize(baseline), models=variants)
    Path("contact-followup-training-index.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    points = variants["combined"]["open_transfer"]["policies"]["direct-learned-gate"]["points"]
    print(json.dumps({"combined_followup_points": points, "recorded_contexts": len(fresh),
                      "open_transfer": {name: variant["open_transfer"]["policies"]
                                        for name, variant in variants.items()}}), flush=True)


if __name__ == "__main__":
    main()
