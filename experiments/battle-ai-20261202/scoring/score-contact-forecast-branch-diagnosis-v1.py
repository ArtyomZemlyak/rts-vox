"""Recover every forecast branch for the largest disagreements in series G."""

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
from train_contact_shortlist import mixed_shortlist


WORKER = contact.LAB / "scoring/train_battle_contact_extend_v1.exe"
INDEX = contact.LAB / "runs/rts-vox-contact-forecast-budget-v1/nodes/node_0/forecast-budget-index.json"
CASES = {(20262914, "rules"), (20262914, "v18"), (20262917, "rules"), (20262918, "rules"), (20262920, "v18")}
ASSETS = {**early.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "early": Path(early.__file__).resolve(), "index": INDEX,
          **{f"trainer-{name}": contact.SCRIPTS / f"train_contact_{name}.py"
             for name in ("cascade", "interactions", "shortlist", "trajectory", "pairwise", "phase")}}
HORIZONS = (160, 320)
MARGIN = 12
REFERENCES = {"all": 2, "fixed-two": 3, "static-two": 4}


def evaluate(case, static, gated, references=REFERENCES):
    family, seed, deployment, opponent = (case[k] for k in ("family", "seed", "deployment", "opponent"))
    stem = f"{family}-{seed}-{opponent}"
    raw = Path(f"branches-{stem}.tsv")
    # The final offset saturates at the arena's end. Earlier observations and
    # terminal outcomes come from the same rollout of each accepted order.
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--after-first-shot", "--expanded-menu", "--contact-context",
               "--preview-checkpoints=160,320,4294967295"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, stem)
    by_side = {"Allied": {}, "Enemy": {}}
    with raw.open(newline="", encoding="utf-8") as source:
        for row in csv.DictReader(source, delimiter="\t"):
            side = by_side[row["side"]]
            action = tuple(json.loads(row["action"]))
            assert action not in side
            features = expand(json.loads(row["features"]) + json.loads(row["context"]))
            trace = json.loads(row["trajectory"])
            assert len(trace) == 3 and all(len(point) == 8 and math.isfinite(point[-1]) for point in trace)
            side[action] = int(row["tick"]), int(row["win"]), features, trace
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, by_side.values()))}"

    states = []
    for frozen in case["states"]:
        side = frozen["side"]
        actions = by_side[side]
        for action, win in zip(frozen["actions"], frozen["outcomes"], strict=True):
            assert actions[tuple(action)][:2] == (frozen["tick"], win), (stem, side, action)
        base = contact.BASE
        options = {action: (row[2],) for action, row in actions.items() if action != base}
        fixed, trained = fixed_rank(options), ml_rank(options, gated)
        reserve = next((action for action in fixed_rank(options, limit=3) if action not in trained), None)
        lists = {"all": list(options), "fixed-two": fixed, "static-two": ml_rank(options, static), "gated-two": trained,
                 "gated-first-mixed": mixed_shortlist(trained, fixed), "fixed-first-mixed": mixed_shortlist(fixed, trained)}
        selected = {}
        for mode, shortlist in lists.items():
            windows = []
            for index in range(len(HORIZONS)):
                score = lambda key: actions[key][3][index][-1]
                choice = min(shortlist, key=lambda key: (-score(key), key), default=base)
                if score(choice) - score(base) < MARGIN:
                    choice = base
                windows.append(dict(action=choice, win=actions[choice][1], forecast_gain=score(choice) - score(base)))
            selected[mode] = windows
        fallback = []
        for index, row in enumerate(selected["gated-two"]):
            delta = 0 if reserve is None else actions[reserve][3][index][-1] - actions[base][3][index][-1]
            fallback.append(dict(action=reserve, win=actions[reserve][1], forecast_gain=delta)
                            if row["action"] == base and delta >= MARGIN else row)
        selected["gated-fixed-reserve"] = fallback
        for mode, index in references.items():
            assert selected[mode][0]["action"] == tuple(frozen["actions"][index]), (stem, side, mode)
        states.append(dict(side=side, baseline=actions[base][1], oracle=max(row[1] for row in actions.values()),
                           selected=selected, reserve=reserve, shortlists={key: value for key, value in lists.items() if key != "all"}))
    result = dict(family=family, seed=seed, deployment=deployment, opponent=opponent, mixed=case["mixed"],
                  states=states, cpu_seconds=cpu, table=raw.name, sha256=hashlib.sha256(raw.read_bytes()).hexdigest())
    Path(f"branch-result-{stem}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {stem} cpu_seconds={cpu:.2f}", flush=True)
    return result


def run(index, selected_cases, references, output):
    cases = [case for case in json.loads(index.read_bytes())["cases"] if (case["seed"], case["opponent"]) in selected_cases]
    assert len(cases) == len(selected_cases)
    weights = [[int(value) for value in file.read_text(encoding="ascii").split(",")]
               for file in (early.budget.STATIC, early.GATED)]
    measured = [evaluate(case, *weights, references) for case in cases]
    states = [state for case in measured for state in case["states"]]
    points = lambda outcomes: mean((win + 1) / 2 for win in outcomes)
    forecasts = {mode: {str(horizon): points(row["selected"][mode][i]["win"] for row in states)
                        for i, horizon in enumerate(HORIZONS)} for mode in states[0]["selected"]}
    report = dict(states=len(states), baseline=points(row["baseline"] for row in states),
                  oracle=points(row["oracle"] for row in states), forecasts=forecasts,
                  gated_points=forecasts["gated-two"]["160"], cpu_seconds=sum(case["cpu_seconds"] for case in measured))
    output.write_text(json.dumps(dict(**report, cases=measured), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    run(INDEX, CASES, REFERENCES, Path("forecast-branch-diagnosis-index.json"))


if __name__ == "__main__":
    main()
