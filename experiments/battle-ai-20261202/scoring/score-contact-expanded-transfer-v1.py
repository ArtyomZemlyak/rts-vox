"""Compare frozen RTS Vox policies with the ordinary and expanded contact menus."""

import csv
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
menu = import_module("score-contact-expanded-menu-v1")
contact = menu.contact
import train_contact_interactions as interactions
import train_contact_phase as phase


FITS = contact.LAB / "close-opening"
INDEX = contact.LAB / "runs/rts-vox-contact-expanded-menu-fresh-v1/nodes/node_0/expanded-menu-index.json"
WEIGHTS = {"legacy": FITS / "contact-phase-split-v1/shared.txt",
           "observed-pairwise": FITS / "contact-context-pairwise-fit-v1/shared.txt",
           "paired-interactions": FITS / "contact-abc-paired-interactions-v1/shared.txt"}
ASSETS = {"scorer": Path(__file__).resolve(), "stock": contact.MODEL, "index": INDEX,
          "menu": Path(menu.__file__).resolve(), "reader": contact.ASSETS["scorer"],
          "moves": contact.ASSETS["moves"], "joint": contact.ASSETS["trainer"],
          "trainer": Path(phase.__file__).resolve(), "interactions": Path(interactions.__file__).resolve(),
          "pairwise": contact.SCRIPTS / "train_contact_pairwise.py", **WEIGHTS}


def prepare_index(data):
    cases = []
    masks = {}
    for case in data["cases"]:
        path = INDEX.parent / case["table"]
        assert hashlib.sha256(path.read_bytes()).hexdigest() == case["sha256"], path
        out = Path(f"context-{path.name}")
        fields = ("arena", "side", "tick", "action", "features", "win", "score")
        with path.open(newline="", encoding="utf-8") as source, out.open("w", newline="", encoding="utf-8") as target:
            writer = csv.DictWriter(target, fieldnames=fields, delimiter="\t", lineterminator="\n")
            writer.writeheader()
            for row in csv.DictReader(source, delimiter="\t"):
                action = tuple(json.loads(row["action"]))
                identity = case["family"], case["seed"], case["deployment"], case["opponent"], row["side"]
                if row.pop("menu") == "expanded":
                    masks.setdefault(identity, set()).add(action)
                row["features"] = json.dumps(json.loads(row["features"]) + json.loads(row.pop("context")))
                writer.writerow(row)
        cases.append(dict(case, table=out.name, sha256=hashlib.sha256(out.read_bytes()).hexdigest()))
    index = Path("context-e-index.json")
    index.write_text(json.dumps(dict(cohort="e", feature_count=phase.CONTEXT_FEATURE_COUNT, cases=cases), indent=2), encoding="utf-8")
    return index, masks


def evaluate(states, masks, coefficients):
    rows = {name: {group: [] for group in ("standard", "expanded")} for name in coefficients}
    for state in states:
        identity = state.family, state.seed, state.deployment, state.opponent, state.side
        extras = masks.get(identity, ())
        for name, weights in coefficients.items():
            options = state.options
            width = len(weights)
            if width == phase.FEATURE_COUNT:
                options = {key: (value[0][:width], *value[1:]) for key, value in options.items()}
            if width == interactions.WIDTH:
                options = {key: (interactions.expand(value[0]), *value[1:]) for key, value in options.items()}
            for group, actions in (("standard", {key: value for key, value in options.items() if key not in extras}),
                                   ("expanded", options)):
                selected = phase.choose(actions, weights)
                gain = actions[selected][1] if selected is not None else 0
                row = dict(family=state.family, seed=state.seed, deployment=state.deployment, opponent=state.opponent,
                           side=state.side, baseline=state.baseline, action=selected, gain=gain, extra=selected in extras)
                rows[name][group].append(row)
    return rows


def summarize(rows):
    return {name: {group: {**phase.summarize(values), "extra": sum(row["extra"] for row in values)}
                   for group, values in groups.items()} for name, groups in rows.items()}


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    data = json.loads(INDEX.read_bytes())
    assert data["scope"] == "fresh" and data["states"] == 48
    index, masks = prepare_index(data)
    states = phase.load_states([index])
    coefficients = {name: [int(value) for value in path.read_text(encoding="ascii").split(",")]
                    for name, path in WEIGHTS.items()}
    assert list(map(len, coefficients.values())) == [phase.FEATURE_COUNT, phase.CONTEXT_FEATURE_COUNT, interactions.WIDTH]
    rows = evaluate(states, masks, coefficients)
    policies = summarize(rows)
    strata = {family: summarize({name: {group: [row for row in values if row["family"] == family]
                                       for group, values in groups.items()} for name, groups in rows.items()})
              for family in menu.FAMILIES}
    report = dict(states=len(states), baseline=data["baseline_points"], ceiling=data["expanded_points"],
                  paired_points=policies["paired-interactions"]["expanded"]["points"], policies=policies)
    Path("expanded-transfer-index.json").write_text(json.dumps(dict(**report, strata=strata, rows=rows), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
