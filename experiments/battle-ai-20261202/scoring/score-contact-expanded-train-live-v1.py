"""Test contact policies trained with new orders on fresh maps of every family."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
compare = import_module("score-contact-context-live-v1")
contact, phase = compare.contact, compare.phase
WORKER = contact.LAB / "scoring/train_battle_contact_expanded_menu_v1.exe"
FITS = contact.LAB / "close-opening"
LEGACY = {"legacy": phase.WEIGHTS["shared"]}
EXPANDED = {"earlier-pairwise": FITS / "contact-abc-paired-interactions-v1/shared.txt",
            "expanded-shared": FITS / "contact-abce-paired-interactions-v1/shared.txt",
            "expanded-split": FITS / "contact-abce-paired-interactions-v1/split.txt"}
MODES = ("control", *LEGACY, *EXPANDED)
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": contact.MODEL,
          "compare": Path(compare.__file__).resolve(), "reader": contact.ASSETS["scorer"],
          "phase": phase.ASSETS["scorer"], "export": compare.export.ASSETS["scorer"], **LEGACY, **EXPANDED}


def scopes():
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = 20262891 + 5 * approach + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (index + approach) % 2 == 0, opponent


def evaluate(case, zero):
    ordinary = compare.evaluate(*case, zero, worker=WORKER, weights=LEGACY)
    extended = compare.evaluate(*case, zero, worker=WORKER, weights=EXPANDED, expanded=True)
    rows = []
    for old, new in zip(ordinary["states"], extended["states"], strict=True):
        assert (old["side"], old["tick"], old["outcomes"][0]) == (new["side"], new["tick"], new["outcomes"][0])
        rows.append(dict(side=old["side"], tick=old["tick"], actions=old["actions"] + new["actions"][1:],
                         outcomes=old["outcomes"] + new["outcomes"][1:], menus=["standard", "standard", *new["menus"][1:]]))
    report = dict(ordinary, states=rows, expanded_table=extended["table"], cpu_seconds=ordinary["cpu_seconds"] + extended["cpu_seconds"])
    Path(f"combined-{case[0]}-{case[1]}-{case[4]}.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    return report


def summarize(cases):
    rows = [row for case in cases for row in case["states"]]
    return {name: {**phase.summarize(rows, index), "extra": sum(row["menus"][index] == "expanded" for row in rows)}
            for index, name in enumerate(MODES)}


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    # Context is enabled explicitly by an observed 90-coefficient arm in each
    # expanded batch. The ordinary pair uses a 72-coefficient zero arm.
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + compare.export.EXTRA)), encoding="ascii")
    cases = [evaluate(case, zero) for case in scopes()]
    policies = summarize(cases)
    strata = {name: summarize([case for case in cases if case[key] == name])
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    paired = {name: phase.paired_by_seed(cases, index) for index, name in enumerate(MODES) if index}
    report = dict(states=2 * len(cases), policies=policies, split_points=policies["expanded-split"]["points"],
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    Path("expanded-train-live-index.json").write_text(json.dumps(dict(**report, strata=strata, paired=paired, cases=cases),
                                                                 indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
