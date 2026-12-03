"""Replay second decisions after the current strongest frozen RTS opening."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
model = import_module("score-contact-followup-outcome-v1")
native = import_module("score-contact-near-tie-transfer-v1")
audit = native.audit
followup, contact = model.followup, model.followup.contact
LAB = contact.LAB
SOURCE = LAB / "runs/rts-vox-contact-near-tie-transfer-v1/nodes/node_0/contact-near-tie-transfer-index.json"
FITTED = LAB / "runs/rts-vox-contact-followup-training-v1/nodes/node_0/contact-followup-training-index.json"
WORKER = LAB / "scoring/train_battle_contact_current_followup_v1.exe"
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": contact.MODEL, "source": SOURCE,
          "fitted": FITTED, "prior": followup.PRIOR, "followup": Path(followup.__file__).resolve(),
          "model": Path(model.__file__).resolve(), "native_reader": Path(native.__file__).resolve(),
          "audit": Path(audit.__file__).resolve()}
OUTPUT = "contact-current-followup-index.json"
SIDES = ("Allied", "Enemy")
BASE = model.BASE
FIRST = native.MODES.index("ridge-slate")
CONTROL = native.MODES.index("fixed-three")
DIRECT_MARGIN = 0.10
MODES = ("fixed-three", "ridge-continue", "fixed-second-80", "prior-second-80", "learned-second-80",
         "direct-second", "direct-second-margin", "combined-direct-second", "oracle")


def read_first(case):
    table = SOURCE.parent / case["table"]
    if model.paired.digest(table) != case["sha256"]:
        raise ValueError(f"Recorded first policy table differs from its manifest in {table}")
    scores = {}
    with table.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            if int(row["policy"]) == FIRST:
                scores[row["side"]] = float(row["score"])
    return scores


def compare_orders(case, side, labels, first, prior, fits):
    outcome_orders = {action: model.Order(row["features"], float(row["preview_score"]), row["outcome"])
                      for action, row in labels.items()}
    battle = model.Battle("after-current-opening", *model.paired.case_key(case), side, outcome_orders)
    recorded, combined = fits["recorded"], fits["combined"]
    choices = model.evaluate(battle, prior, recorded["static"], recorded["gate"])["policies"]
    combined_choice = model.choices(battle.orders, prior, combined["static"], combined["gate"])["direct"][1]
    direct = choices["direct"]["action"]
    margin = DIRECT_MARGIN * model.SCALE * model.forecast.phase.WEIGHT_SCALE
    guarded = (direct if direct != BASE and model.value(model.features(battle.orders, direct)[0], recorded["static"]) >= margin
               else BASE)
    first_work = first["work"][FIRST]
    oracle = min(labels, key=lambda a: (-labels[a]["outcome"], a != BASE, a))
    actions = [BASE, BASE, *(choices[name]["action"] for name in ("fixed-80", "prior-80", "direct-80")),
               direct, guarded, combined_choice, oracle]
    checked = [BASE, BASE, *(choices[name]["checked"] for name in ("fixed-80", "prior-80", "direct-80")),
               BASE, BASE, BASE, BASE]
    work = [first["work"][CONTROL], *[list(first_work) for _ in MODES[1:]]]
    for i, candidate in enumerate(checked):
        if candidate != BASE:
            work[i][0] += labels[BASE]["preview_ticks"]
            work[i][2] += labels[candidate]["preview_ticks"]
            work[i][4] += 1
    outcomes = [first["outcomes"][CONTROL], *(labels[action]["outcome"] for action in actions[1:])]
    offered = {kind: sum(a[0] == kind for a in labels) for kind in model.KINDS}
    positive = {kind: sum(a[0] == kind and row["outcome"] > labels[BASE]["outcome"] for a, row in labels.items())
                for kind in model.KINDS}
    negative = {kind: sum(a[0] == kind and row["outcome"] < labels[BASE]["outcome"] for a, row in labels.items())
                for kind in model.KINDS}
    return dict(actions=actions, checked=checked, outcomes=outcomes, work=work, offered=offered,
                better=positive, worse=negative,
                favorable_types=[kind for kind in model.KINDS if positive[kind]])


def evaluate(case, prior, fits):
    family, seed, deployment, opponent = model.paired.case_key(case)
    name = f"current-followup-{family}-{seed}-{opponent}"
    raw = Path(f"{name}.tsv")
    reference = {row["side"]: row for row in case["states"]}
    keys = ":".join(",".join(map(str, reference[side]["actions"][FIRST])) for side in SIDES)
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--expanded-menu", f"--followup-after-order={followup.DELAY}",
               f"--followup-first-orders={keys}", "--followup-after-continue"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, elapsed = contact.run_worker(command, name, threads=2)
    prefix = "approach" if deployment == "approach" else "generated"
    labels, identities = followup.read_labels(raw, f"{prefix}_{family}_{seed}_00", recorded_policy=True)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, labels.values()))}"
    scores = read_first(case)
    states = []
    for side in SIDES:
        first_tick, first, work, tick = identities[side]
        ref = reference[side]
        observed = first_tick, first, labels[side][BASE]["outcome"], labels[side][BASE]["score"]
        expected = ref["tick"], tuple(ref["actions"][FIRST]), ref["outcomes"][FIRST], scores[side]
        assert not any(work) and observed == expected, (name, side, observed, expected)
        comparison = compare_orders(case, side, labels[side], first=ref, prior=prior, fits=fits)
        states.append(dict(side=side, first_tick=first_tick, first_action=first, second_tick=tick, **comparison))
    print(f"Completed {name} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(family=family, seed=seed, deployment=deployment, mixed=case["mixed"], opponent=opponent,
                cpu_seconds=elapsed, table=raw.name, sha256=model.paired.digest(raw), states=states)


def summarize(cases):
    rows = [row for case in cases for row in case["states"]]
    different = [row for row in rows if row["outcomes"][-1] > row["outcomes"][1]]
    names = {0: "target", 1: "route", 2: "joint", 4: "pair"}
    return dict(games=len(rows), second_deadlines=sum(row["second_tick"] >= 0 for row in rows),
                after_continue=sum(row["first_action"] == BASE and row["second_tick"] >= 0 for row in rows),
                oracle_improved_after_continue=sum(row["first_action"] == BASE for row in different),
                kinds={name: {field: sum(row[field][kind] for row in rows) for field in ("offered", "better", "worse")}
                       for kind, name in names.items()},
                exclusive_oracle_gains={name: sum(row["favorable_types"] == [kind] for row in different)
                                        for kind, name in names.items()},
                points={name: mean((row["outcomes"][i] + 1) / 2 for row in rows) for i, name in enumerate(MODES)})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: model.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Current-opening replay inputs differ from the frozen request")
    prior = list(map(int, followup.PRIOR.read_text(encoding="ascii").strip().split(",")))
    fits = json.loads(FITTED.read_bytes())["models"]
    reference = json.loads(SOURCE.read_bytes())["cases"]
    audit.normalize(reference, native.MODES)
    assert len(reference) == 40 and len({case["seed"] for case in reference}) == 20
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda case: evaluate(case, prior, fits), reference))
    overall = summarize(cases)
    comparisons = {name: audit.compare(cases, name, "ridge-continue", MODES) for name in MODES}
    audit.adjust_holm({name: comparisons[name] for name in ("direct-second", "direct-second-margin", "combined-direct-second")})
    strata = {field: {str(key): summarize([c for c in cases if c[field] == key])
                      for key in sorted({c[field] for c in cases})}
              for field in ("family", "deployment", "opponent", "mixed")}
    output = dict(assets=frozen, delay=followup.DELAY, followup_horizon=followup.LATE_HORIZON,
                  direct_margin=DIRECT_MARGIN, overall=overall, comparisons=comparisons, strata=strata,
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases), cases=cases)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["direct-second"], **overall}), flush=True)


if __name__ == "__main__":
    main()
