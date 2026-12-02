"""Verify second-order control parity and compare forecast work by map start."""

import argparse
import json
import sys
from copy import deepcopy
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
model = import_module("score-contact-followup-outcome-v1")
paired = import_module("score-contact-forecast-transfer-summary-v1")
followup = model.followup
CONTROLS = {"continue": "early-two", "fixed-80": "followup-fixed",
            "prior-80": "followup-learned", "pair-80": "followup-pair"}
TREATMENTS = ("prior-learned-gate", "direct", "direct-80", "direct-learned-gate")


def key(case, side):
    return (*model.paired.case_key(case), side)


def combine(native, predictions, labels_root):
    cases = deepcopy(native["cases"])
    modes = (*followup.MODES, *TREATMENTS)
    held = {key(row, row["side"]): row for row in predictions}
    if len(held) != len(predictions) or len(predictions) != native["states"]:
        raise ValueError("The transfer report contains inconsistent matchup identities")
    for case in cases:
        table = labels_root / case["table"]
        if model.paired.digest(table) != case["sha256"]:
            raise ValueError(f"Second-order label checksum differs in {table}")
        prefix = "approach" if case["deployment"] == "approach" else "generated"
        sides, _ = followup.read_labels(table, f"{prefix}_{case['family']}_{case['seed']}_00")
        for state in case["states"]:
            identity = key(case, state["side"])
            rows = sides[state["side"]]
            result = held.pop(identity)
            for name, reference in CONTROLS.items():
                i = followup.MODES.index(reference)
                arm = result["policies"][name]
                same_outcome = arm["outcome"] == state["outcomes"][i]
                same_late_order = tuple(arm["action"]) == tuple(state["actions"][i])
                if not same_outcome or (reference != "early-two" and not same_late_order):
                    raise ValueError(f"Historical control does not match in {identity}/{name}")
            work = state["work"][followup.MODES.index("early-two")]
            for name in TREATMENTS:
                arm = result["policies"][name]
                checked, selected = tuple(arm["checked"]), tuple(arm["action"])
                baseline_ticks, alternative_ticks = (0, 0) if checked == model.BASE else (
                    rows[model.BASE]["preview_ticks"], rows[checked]["preview_ticks"])
                total = [work[0] + baseline_ticks, 0, work[2] + alternative_ticks, 0,
                         work[4] + (checked != model.BASE)]
                if sum(total[:3]) > followup.WORK_LIMIT or total[4] > 3 or rows[selected]["outcome"] != arm["outcome"]:
                    raise ValueError(f"Follow-up selection exceeds the budget or mismatches the full match in {identity}/{name}")
                state["actions"].append(selected)
                state["outcomes"].append(arm["outcome"])
                state["work"].append(total)
    if held:
        raise ValueError("The transfer reported scenarios outside the native index")
    paired.normalize(cases, modes)
    return cases, modes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native", type=Path)
    parser.add_argument("transfer", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    native = json.loads(args.native.read_bytes())
    transfer = json.loads(args.transfer.read_bytes())
    if model.paired.digest(args.native) != transfer["assets"]["followup_index"]:
        raise ValueError("The model was scored against a different native index")
    cases, modes = combine(native, transfer["predictions"], args.native.parent)
    comparisons = [(candidate, "early-three") for candidate in TREATMENTS]
    comparisons.extend((candidate, "followup-learned") for candidate in ("prior-learned-gate", "direct-learned-gate"))
    report = dict(native_sha256=model.paired.digest(args.native), transfer_sha256=model.paired.digest(args.transfer),
                  control_checks=native["states"] * len(CONTROLS),
                  comparisons={f"{candidate}/{reference}": paired.assess(cases, candidate, reference, modes)
                               for candidate, reference in comparisons})
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({key: record["overall"] for key, record in report["comparisons"].items()}), flush=True)


if __name__ == "__main__":
    main()
