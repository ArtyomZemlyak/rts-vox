"""Measure the first-order choice that is missed when only its immediate outcome is considered."""

import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
training = import_module("score-contact-followup-training-v1")
recorded = training.recorded
BASE = recorded.contact.BASE
ASSETS = {"scorer": Path(__file__).resolve(), "recorded": training.ASSETS["recorded"],
          "recorded_scorer": Path(recorded.__file__).resolve(), "trainer": Path(training.__file__).resolve(),
          **recorded.SOURCES}


def compare(case, reference):
    states = []
    for side in recorded.SIDES:
        original = reference[side][BASE].outcome
        trajectories = [row for replay in case["replays"] for row in replay["states"]
                        if row["side"] == side and tuple(row["first_action"]) != BASE]
        for row in trajectories:
            order = tuple(row["first_action"])
            if row["continuation"] != reference[side][order].outcome or row["oracle"] < row["continuation"]:
                raise ValueError(f"Outcome mismatch for {case['seed']}/{side}/{order}")
        on_first = max(trajectories, key=lambda row: row["continuation"], default=None)
        immediate = max(original, on_first["continuation"]) if on_first is not None else original
        downstream = on_first["oracle"] if on_first is not None else original
        after_best_first = max(immediate, downstream)
        joint = max([original, *(row["oracle"] for row in trajectories)])
        states.append(dict(side=side, continuing=original, best_first=immediate, followup_after_best_first=after_best_first,
                           joint=joint, changed_first=joint > after_best_first,
                           alternatives=len(trajectories), first_kinds=[row["first_action"][0] for row in trajectories]))
    return dict(**{key: case[key] for key in ("family", "seed", "deployment", "opponent", "cohort")}, states=states)


def summarize(cases):
    rows = [state for case in cases for state in case["states"]]
    return dict(games=len(rows), map_starts=len({case["seed"] for case in cases}),
                points={key: mean((row[key] + 1) / 2 for row in rows)
                        for key in ("continuing", "best_first", "followup_after_best_first", "joint")},
                changing_first_games=sum(row["changed_first"] for row in rows),
                changing_first_starts=len({case["seed"] for case in cases
                                           if any(row["changed_first"] for row in case["states"])}))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: recorded.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Planning-gap inputs differ from the frozen request")
    index = json.loads(ASSETS["recorded"].read_bytes())
    training.load_recorded(ASSETS["recorded"])
    starts = {(cohort, *recorded.paired.case_key(case)): (path, case)
              for cohort, path, case in recorded.jobs()}
    cases = []
    for case in index["cases"]:
        path, reference = starts[(case["cohort"], *recorded.paired.case_key(case))]
        cases.append(compare(case, recorded.paired.read_table(path.parent / reference["table"], reference)))
    summary = summarize(cases)
    by_family = {family: summarize([case for case in cases if case["family"] == family])
                 for family in recorded.contact.FAMILIES}
    result = dict(assets=frozen, summary=summary, by_family=by_family, cases=cases)
    Path("contact-followup-planning-gap-index.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"joint_points": summary["points"]["joint"], **summary}), flush=True)


if __name__ == "__main__":
    main()
