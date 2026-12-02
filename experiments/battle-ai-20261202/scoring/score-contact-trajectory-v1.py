"""Join short RTS Vox trajectories to already measured terminal outcomes."""

import csv
import hashlib
import json
import math
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
contact = import_module("score-adaptive-contact-v1")
WORKER = contact.LAB / "scoring/train_battle_contact_checkpoints_v1.exe"
EXPORT = contact.LAB / "runs/rts-vox-contact-context-export-v1/nodes/node_0"
LABELS = {**{cohort: EXPORT / f"context-index-{cohort}.json" for cohort in ("a", "b")},
          "c": contact.LAB / "runs/rts-vox-contact-context-labels-v1/nodes/node_0/context-labels-index.json",
          "e": contact.LAB / "runs/rts-vox-contact-expanded-menu-fresh-v1/nodes/node_0/expanded-menu-index.json"}
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": contact.MODEL,
          "reader": contact.ASSETS["scorer"], "trainer": contact.ASSETS["trainer"], "moves": contact.ASSETS["moves"]}
CHECKPOINTS = (40, 80, 160)
MARGIN = 12


def assets(scope):
    assert scope in ("ab", "c", "e")
    return {**ASSETS, **{cohort: LABELS[cohort] for cohort in scope}}


def load_preview(path):
    rows = {}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["arena"], row["side"], int(row["tick"]), tuple(json.loads(row["action"]))
            assert key not in rows
            features = json.loads(row["features"]) + json.loads(row["context"])
            trajectory = json.loads(row["trajectory"])
            assert len(trajectory) == len(CHECKPOINTS) and all(len(point) == 8 for point in trajectory)
            for win, own_alive, other_alive, own_armed, other_armed, own_damage, other_damage, score in trajectory:
                assert win in (-1, 0, 1) and 0 <= own_armed <= own_alive and 0 <= other_armed <= other_alive
                assert 0 <= own_damage <= 1 and 0 <= other_damage <= 1 and math.isfinite(score)
            assert (trajectory[-1][0], trajectory[-1][-1]) == (int(row["win"]), float(row["score"]))
            rows[key] = features, trajectory, row.get("menu")
    return rows


def states_from_join(paths, observed):
    source, joined = paths
    states = {}
    with source.open(newline="", encoding="utf-8") as data, joined.open("w", newline="", encoding="utf-8") as output:
        reader = csv.DictReader(data, delimiter="\t")
        fields = [field for field in reader.fieldnames if field != "context"]
        writer = csv.DictWriter(output, fieldnames=[*fields, "trajectory"], delimiter="\t", lineterminator="\n")
        writer.writeheader()
        for row in reader:
            side = row["side"]
            action = tuple(json.loads(row["action"]))
            key = row["arena"], side, int(row["tick"]), action
            features, trajectory, menu = observed.pop(key)
            old_features = json.loads(row["features"])
            if "context" in row:
                old_features += json.loads(row.pop("context"))
                row["features"] = json.dumps(old_features)
            assert features == old_features and menu == row.get("menu"), key
            row["trajectory"] = json.dumps(trajectory, separators=(",", ":"))
            writer.writerow(row)
            states.setdefault(side, {})[action] = int(row["win"]), trajectory
    assert not observed and set(states) == {"Allied", "Enemy"}
    return states


def summarize_rows(side, options):
    baseline, reference = options[contact.BASE]
    selected = []
    for index in range(len(CHECKPOINTS)):
        best = min(options, key=lambda action: (-options[action][1][index][-1], action))
        if options[best][1][index][-1] - reference[index][-1] < MARGIN:
            best = contact.BASE
        selected.append(dict(action=best, win=options[best][0]))
    return dict(side=side, baseline=baseline, selected=selected, ceiling=max(value[0] for value in options.values()))


def evaluate(cohort, case):
    family, seed, deployment, opponent = (case[k] for k in ("family", "seed", "deployment", "opponent"))
    source = LABELS[cohort].parent / case["table"]
    assert hashlib.sha256(source.read_bytes()).hexdigest() == case["sha256"], source
    name = f"{cohort}-{family}-{seed}-{opponent}"
    preview = Path(f"preview-{name}.tsv")
    joined = Path(f"trajectory-{name}.tsv")
    checkpoints = ",".join(map(str, CHECKPOINTS))
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(preview), str(seed), "1",
               deployment, "--family", family, "--after-first-shot", "--contact-context", f"--preview-checkpoints={checkpoints}"]
    if cohort == "e":
        command.append("--expanded-menu")
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, name)
    observed = load_preview(preview)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {len(observed)}"
    states = states_from_join((source, joined), observed)
    rows = [summarize_rows(side, options) for side, options in states.items()]
    result = dict(case, cohort=cohort, table=joined.name, states=rows, terminal_cpu_seconds=case["cpu_seconds"],
                  cpu_seconds=cpu, terminal_sha256=case["sha256"], sha256=hashlib.sha256(joined.read_bytes()).hexdigest())
    Path(f"result-{name}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {name} cpu_seconds={cpu:.2f}", flush=True)
    return result


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    scope = request["scope"]
    for key, path in assets(scope).items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    cases = [evaluate(cohort, case) for cohort in scope for case in json.loads(LABELS[cohort].read_bytes())["cases"]]
    rows = [row for case in cases for row in case["states"]]
    baseline = mean((row["baseline"] + 1) / 2 for row in rows)
    heuristics = {str(checkpoint): dict(points=mean((row["selected"][i]["win"] + 1) / 2 for row in rows),
                                       losses=sum(row["selected"][i]["win"] < row["baseline"] for row in rows))
                  for i, checkpoint in enumerate(CHECKPOINTS)}
    report = dict(scope=scope, states=len(rows), checkpoints=CHECKPOINTS, baseline=baseline,
                  curve_points=heuristics[str(CHECKPOINTS[-1])]["points"], heuristics=heuristics,
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases),
                  terminal_cpu_seconds=sum(case["terminal_cpu_seconds"] for case in cases))
    Path("trajectory-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
