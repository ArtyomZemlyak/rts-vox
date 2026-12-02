"""Recombine native RTS replays using a frozen rule for the first joint order."""

import argparse
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
opening = import_module("score-contact-forecast-opening-v1")
caps = opening.caps
FIELDS = ("menus", "work", "extended", "actions", "outcomes", "decision_ticks")


def add_guard(cases, modes, kind):
    opening_arm, later_arm, retry_arm = (modes.index(f"{kind}-{suffix}")
                                         for suffix in ("opening", "contact", "two-times"))
    deferred = []
    for case in cases:
        for state in case["states"]:
            assert all(len(state[field]) == len(modes) for field in FIELDS)
            hold = case["deployment"] == "approach" and state["actions"][opening_arm][0] == 2
            selected = later_arm if hold else retry_arm
            candidate = {field: state[field][selected] for field in FIELDS}
            if hold:
                candidate["work"] = [a + b for a, b in zip(state["work"][opening_arm], candidate["work"], strict=True)]
                candidate["extended"] += state["extended"][opening_arm]
                deferred.append(dict(family=case["family"], seed=case["seed"], opponent=case["opponent"],
                                     side=state["side"], early=state["actions"][opening_arm], later=candidate["actions"],
                                     before=state["outcomes"][retry_arm], after=candidate["outcomes"]))
            for field, value in candidate.items():
                state[field].append(value)
    return deferred


def evaluate(cases, modes):
    if "gated-two-times" not in modes:
        raise ValueError("Native results need early, after-shot and retry policies")
    kinds = ("fixed", "gated") if "fixed-two-times" in modes else ("gated",)
    deferred = {}
    for kind in kinds:
        name = f"{kind}-guard"
        deferred[name] = add_guard(cases, modes, kind)
        modes = (*modes, name)
    summarize = caps.early.summarize
    policies = summarize(cases, modes)
    strata = {field: {value: summarize([case for case in cases if case[field] == value], modes)
                      for value in sorted({case[field] for case in cases})}
              for field in ("family", "deployment", "opponent")}
    targets = [name for name in ("fixed-guard", "gated-two-times", "gated-by-deployment", "gated-contact", "control")
               if name in policies]
    paired = {target: caps.equal.paired(cases, "gated-guard", target, modes) for target in targets}
    return dict(policies=policies, strata=strata, paired=paired, deferred=deferred)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native_index", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    raw = args.native_index.read_bytes()
    native = json.loads(raw)
    for case in native["cases"]:
        for state in case["states"]:
            state["actions"] = [tuple(action) for action in state["actions"]]
    report = evaluate(native["cases"], tuple(native["policies"]))
    report["native_index_sha256"] = hashlib.sha256(raw).hexdigest()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({name: row["points"] for name, row in report["policies"].items()}), flush=True)


if __name__ == "__main__":
    main()
