"""Collect terminal RTS outcomes and four forecast horizons in the same rollout."""

import csv
import hashlib
import json
import math
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
early = import_module("score-contact-forecast-early-stop-v1")
contact = early.contact
from train_contact_cascade import fixed_rank, ml_rank
from train_contact_interactions import expand


WORKER = contact.LAB / "scoring/train_battle_contact_extend_v1.exe"
CHECKPOINTS = (40, 80, 160, 320)
FEATURES = contact.FEATURE_COUNT + early.compare.export.EXTRA
START = 20263001
ASSETS = {**early.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "early": Path(early.__file__).resolve(),
          **{f"trainer-{name}": contact.SCRIPTS / f"train_contact_{name}.py"
             for name in ("cascade", "interactions", "trajectory", "pairwise", "phase")}}


def scopes():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(contact.FAMILIES):
                seed = START + 10 * roster + 5 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + approach + index) % 2 == 0, opponent


def evaluate(scope, weights, threads=2, *, delay=0, cohort="o", middle=(), worker=WORKER, exchange=False,
             after_shot=True):
    family, seed, deployment, mixed, opponent = scope
    name = f"{family}-{seed}-{opponent}"
    if delay:
        name += f"-delay{delay}"
    raw, table = Path(f"raw-{name}.tsv"), Path(f"corpus-{name}.tsv")
    # The final offset saturates at the arena's end. No extra replay is needed.
    assert tuple(sorted(set(middle))) == tuple(middle) and all(160 < offset < 320 for offset in middle)
    offsets = (*CHECKPOINTS[:3], *middle, CHECKPOINTS[-1], 4294967295)
    checkpoints = ",".join(map(str, offsets))
    command = [str(worker), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--expanded-menu", "--contact-context",
               f"--preview-checkpoints={checkpoints}"]
    if after_shot:
        command.append("--after-first-shot")
    if exchange:
        command.append("--preview-exchange")
    if delay:
        command.append(f"--contact-delay={delay}")
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, name, threads=threads)
    prefix = "approach" if deployment == "approach" else "generated"
    groups = {"Allied": {}, "Enemy": {}}
    with raw.open(newline="", encoding="utf-8") as source, table.open("w", newline="", encoding="utf-8") as target:
        reader = csv.DictReader(source, delimiter="\t")
        columns = [field for field in reader.fieldnames if field != "context"]
        columns.append("forecast_long")
        if middle:
            columns.append("forecast_middle")
        writer = csv.DictWriter(target, fieldnames=columns, delimiter="\t", lineterminator="\n")
        writer.writeheader()
        for row in reader:
            action = tuple(json.loads(row["action"]))
            side = groups[row["side"]]
            inputs = json.loads(row["features"]) + json.loads(row.pop("context"))
            curve = json.loads(row["trajectory"])
            if exchange:
                snapshots = json.loads(row["exchange"])
                assert len(snapshots) == len(offsets) and all(
                    len(point) == 12 and all(type(value) is int and value >= 0 for value in point)
                    for point in snapshots), (table, action)
            win, tick = int(row["win"]), int(row["tick"])
            assert row["arena"] == f"{prefix}_{family}_{seed}_00" and action not in side
            assert len(inputs) == FEATURES and all(type(value) is int and abs(value) <= contact.FEATURE_SCALE for value in inputs)
            assert len(curve) == len(offsets) and all(len(point) == 8 and math.isfinite(point[-1]) for point in curve)
            assert curve[-1][0] == win and curve[-1][-1] == float(row["score"])
            side[action] = win, tick, expand(inputs), [*curve[:3], *curve[-2:]]
            row["features"] = json.dumps(inputs)
            row["trajectory"] = json.dumps(curve[:3])
            row["forecast_long"] = json.dumps(curve[-2])
            if middle:
                row["forecast_middle"] = json.dumps(curve[3:-2])
            writer.writerow(row)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, groups.values()))}"
    states = []
    for side, actions in groups.items():
        base = contact.BASE
        baseline, tick, _, control = actions[base]
        assert {row[1] for row in actions.values()} == {tick}
        options = {action: (row[2],) for action, row in actions.items() if action != base}
        arms = {"fixed-two": fixed_rank(options), "gated-two": ml_rank(options, weights), "all": list(options)}
        chosen = {}
        for name, shortlist in arms.items():
            outcomes = []
            for index in (2, 3):
                pick = min(shortlist, key=lambda a: (-actions[a][3][index][-1], a), default=base)
                if actions[pick][3][index][-1] - control[index][-1] < 12:
                    pick = base
                outcomes.append(dict(action=pick, win=actions[pick][0]))
            chosen[name] = outcomes
        states.append(dict(side=side, tick=tick, baseline=baseline, oracle=max(row[0] for row in actions.values()),
                           alternatives=len(options), chosen=chosen))
    result = dict(cohort=cohort, family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent,
                  states=states, cpu_seconds=cpu, table=table.name, sha256=hashlib.sha256(table.read_bytes()).hexdigest())
    Path(f"corpus-result-{family}-{seed}-{opponent}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {table.stem} cpu_seconds={cpu:.2f}", flush=True)
    return result


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    weights = [int(value) for value in early.GATED.read_text(encoding="ascii").split(",")]
    cases = [evaluate(scope, weights) for scope in scopes()]
    states = [row for case in cases for row in case["states"]]
    points = lambda outcomes: mean((win + 1) / 2 for win in outcomes)
    controls = {name: {str(horizon): points(row["chosen"][name][index]["win"] for row in states)
                       for index, horizon in enumerate(CHECKPOINTS[2:])} for name in states[0]["chosen"]}
    report = dict(cohort="o", checkpoints=list(CHECKPOINTS[:3]), extra_horizon=320, states=len(states),
                  alternatives=sum(row["alternatives"] for row in states), baseline=points(row["baseline"] for row in states),
                  oracle=points(row["oracle"] for row in states), presets=controls, cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    Path("forecast-corpus-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
