"""Collect full action values and pre-order observations on new contact maps."""

import csv
import hashlib
import json
import math
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
export = import_module("score-contact-context-export-v1")
contact = export.contact
WORKER = contact.LAB / "scoring/train_battle_contact_delay_v1.exe"
WIDTH = export.EXTRA + contact.FEATURE_COUNT
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(),
          "reader": contact.ASSETS["scorer"], "trainer": contact.ASSETS["trainer"], "moves": contact.ASSETS["moves"],
          "export": export.ASSETS["scorer"]}
START = 20262781


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = START + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + approach + index) % 2 == 0, opponent


def evaluate(family, seed, deployment, mixed, opponent):
    name = f"{family}-{seed}-{opponent}"
    raw = Path(f"raw-{name}.tsv")
    out = Path(f"context-{name}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--after-first-shot", "--contact-context"]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, name)
    prefix = "approach" if deployment == "approach" else "generated"
    groups = {"Allied": {}, "Enemy": {}}
    with raw.open(newline="", encoding="utf-8") as source, out.open("w", newline="", encoding="utf-8") as file:
        reader = csv.DictReader(source, delimiter="\t")
        writer = csv.DictWriter(file, fieldnames=[field for field in reader.fieldnames if field != "context"],
                                delimiter="\t", lineterminator="\n")
        writer.writeheader()
        for row in reader:
            side = groups[row["side"]]
            assert row["arena"] == f"{prefix}_{family}_{seed}_00"
            action = tuple(json.loads(row["action"]))
            assert action not in side and len(action) == 3
            features = json.loads(row["features"]) + json.loads(row.pop("context"))
            assert len(features) == WIDTH and all(type(value) is int and abs(value) <= contact.FEATURE_SCALE for value in features)
            win, tick = int(row["win"]), int(row["tick"])
            assert win in (-1, 0, 1) and math.isfinite(float(row["score"]))
            assert tick > 0 or (tick == -1 and action == contact.BASE)
            side[action] = win, tick
            row["features"] = json.dumps(features)
            writer.writerow(row)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, groups.values()))}"
    rows = []
    for side, actions in groups.items():
        baseline, tick = actions[contact.BASE]
        assert {value[1] for value in actions.values()} == {tick}
        rows.append(dict(side=side, tick=tick, baseline=baseline, best=max(val[0] for val in actions.values()),
                         alternatives=len(actions) - 1))
    case = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=rows,
                cpu_seconds=cpu, table=out.name, sha256=hashlib.sha256(out.read_bytes()).hexdigest())
    Path(f"result-{name}.json").write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {name} cpu_seconds={cpu:.2f}", flush=True)
    return case


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    cases = [evaluate(*case) for case in scopes()]
    rows = [row for case in cases for row in case["states"]]
    report = dict(cohort="c", feature_count=WIDTH, states=len(rows), alternatives=sum(row["alternatives"] for row in rows),
                  base_points=mean((row["baseline"] + 1) / 2 for row in rows),
                  ceiling=mean((row["best"] + 1) / 2 for row in rows),
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    Path("context-labels-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
