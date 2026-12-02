"""Diagnose whether RTS Vox forecast misses persist with a longer rollout."""

import csv
import hashlib
import json
import math
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
budget = import_module("score-contact-forecast-budget-v1")
contact = budget.contact
WORKER = contact.LAB / "scoring/train_battle_contact_budget_v2.exe"
INDEX = contact.LAB / "runs/rts-vox-contact-trajectory-e-v1/nodes/node_0/trajectory-index.json"
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": contact.MODEL, "index": INDEX,
          "reader": contact.ASSETS["scorer"], "budget": Path(budget.__file__).resolve(),
          "compare": Path(budget.compare.__file__).resolve(), "phase": budget.phase.ASSETS["scorer"],
          "export": budget.compare.export.ASSETS["scorer"], "static": budget.STATIC,
          "features": contact.SCRIPTS / "train_contact_interactions.py",
          "feature_base": contact.SCRIPTS / "train_contact_phase.py"}
SEEDS = (20262862, 20262864, 20262865, 20262866)
HORIZONS = (160, 240, 320)
MARGIN = 12


def load_rows(path):
    rows = {}
    with path.open(newline="", encoding="utf-8") as source:
        for row in csv.DictReader(source, delimiter="\t"):
            side = rows.setdefault(row["side"], {})
            action = tuple(json.loads(row["action"]))
            assert action not in side
            features = json.loads(row["features"]) + json.loads(row.get("context", "[]"))
            trajectory = json.loads(row["trajectory"])
            assert len(trajectory) == len(HORIZONS) and all(len(point) == 8 and math.isfinite(point[-1]) for point in trajectory)
            side[action] = dict(tick=int(row["tick"]), win=int(row["win"]), features=features,
                                trajectory=trajectory, menu=row["menu"])
    assert set(rows) == {"Allied", "Enemy"}
    return rows


def evaluate(case, expand, weights):
    family, seed, deployment, opponent = (case[k] for k in ("family", "seed", "deployment", "opponent"))
    source = INDEX.parent / case["table"]
    assert hashlib.sha256(source.read_bytes()).hexdigest() == case["sha256"]
    stem = f"{family}-{seed}-{opponent}"
    raw = Path(f"horizon-{stem}.tsv")
    checkpoints = ",".join(map(str, HORIZONS))
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--after-first-shot", "--expanded-menu", "--contact-context",
               f"--preview-checkpoints={checkpoints}"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, stem)
    known, measured = load_rows(source), load_rows(raw)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, measured.values()))}"
    states = []
    for side, prior in known.items():
        current = measured[side]
        assert prior.keys() == current.keys()
        for action, old in prior.items():
            new = current[action]
            assert all(old[field] == new[field] for field in ("tick", "features", "menu"))
            assert old["trajectory"][-1] == new["trajectory"][0], (stem, side, action)
        base = contact.BASE
        options = [action for action in prior if action != base]
        scores = {action: sum(value * coef for value, coef in zip(expand(prior[action]["features"]), weights, strict=True))
                  for action in options}
        shortlist = sorted(options, key=lambda action: (-scores[action], action))[:2]
        selections = {}
        for mode, actions in (("all", options), ("static-two", shortlist)):
            forecasts = []
            for index in range(len(HORIZONS)):
                score = lambda action: current[action]["trajectory"][index][-1]
                chosen = min(actions, key=lambda action: (-score(action), action), default=base)
                if score(chosen) - score(base) < MARGIN:
                    chosen = base
                forecasts.append(dict(action=chosen, win=prior[chosen]["win"]))
            selections[mode] = forecasts
        states.append(dict(side=side, baseline=prior[base]["win"], oracle=max(row["win"] for row in prior.values()),
                           selected=selections, shortlist=shortlist))
    result = dict(family=family, seed=seed, deployment=deployment, opponent=opponent, mixed=case["mixed"],
                  states=states, cpu_seconds=cpu, table=raw.name, sha256=hashlib.sha256(raw.read_bytes()).hexdigest())
    Path(f"horizon-result-{stem}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {stem} cpu_seconds={cpu:.2f}", flush=True)
    return result


def main():
    from train_contact_interactions import expand

    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    cases = [case for case in json.loads(INDEX.read_bytes())["cases"] if case["seed"] in SEEDS]
    assert len(cases) == 2 * len(SEEDS)
    weights = [int(value) for value in budget.STATIC.read_text(encoding="ascii").split(",")]
    measured = [evaluate(case, expand, weights) for case in cases]
    states = [state for case in measured for state in case["states"]]
    baseline = mean((row["baseline"] + 1) / 2 for row in states)
    forecasts = {mode: {str(horizon): dict(points=mean((row["selected"][mode][i]["win"] + 1) / 2 for row in states),
                                           losses=sum(row["selected"][mode][i]["win"] < row["baseline"] for row in states))
                       for i, horizon in enumerate(HORIZONS)} for mode in ("all", "static-two")}
    report = dict(states=len(states), baseline=baseline, forecasts=forecasts, horizon_points=forecasts["all"]["320"]["points"],
                  cpu_seconds=sum(case["cpu_seconds"] for case in measured))
    Path("forecast-horizon-index.json").write_text(json.dumps(dict(**report, cases=measured), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
