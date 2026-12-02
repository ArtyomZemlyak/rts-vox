"""Measure another eligible contact decision later in the same games."""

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
SOURCE = export.INDICES["b"]
WEIGHTS = contact.LAB / "close-opening/contact-context-fit-v1/shared.txt"
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(),
          "export": export.ASSETS["scorer"], "reader": contact.ASSETS["scorer"], "source": SOURCE,
          "trainer": contact.SCRIPTS / "train_contact_phase.py", "weights": WEIGHTS,
          "legacy_training": contact.ASSETS["trainer"], "moves": contact.ASSETS["moves"]}
DELAY = 40
WIDTH = export.EXTRA + contact.FEATURE_COUNT


def evaluate(case, weights):
    family, seed, deployment, opponent = (case[k] for k in ("family", "seed", "deployment", "opponent"))
    name = f"{family}-{seed}-{opponent}"
    path = Path(f"delay-raw-{name}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--after-first-shot", f"--contact-delay={DELAY}", "--contact-context"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, name)
    source = SOURCE.parent / case["table"]
    assert hashlib.sha256(source.read_bytes()).hexdigest() == case["sha256"]
    prefix = "approach" if deployment == "approach" else "generated"
    arena = f"{prefix}_{family}_{seed}_00"
    early = contact.load_trials(source, arena)
    output = Path(f"delay-{name}.tsv")
    late = {"Allied": {}, "Enemy": {}}
    with path.open(newline="", encoding="utf-8") as raw, output.open("w", newline="", encoding="utf-8") as joined:
        reader = csv.DictReader(raw, delimiter="\t")
        writer = csv.DictWriter(joined, fieldnames=[field for field in reader.fieldnames if field != "context"],
                                delimiter="\t", lineterminator="\n")
        writer.writeheader()
        for row in reader:
            data = late[row["side"]]
            assert row["arena"] == arena
            features = json.loads(row["features"]) + json.loads(row.pop("context"))
            assert len(features) == WIDTH and all(type(v) is int and abs(v) <= contact.FEATURE_SCALE for v in features)
            key = tuple(json.loads(row["action"]))
            tick, win, score = int(row["tick"]), int(row["win"]), float(row["score"])
            assert key not in data and win in (-1, 0, 1) and math.isfinite(score)
            data[key] = tick, win, score, features
            row["features"] = json.dumps(features)
            writer.writerow(row)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, late.values()))}"
    rows = []
    for side in sorted(late):
        rows_early, rows_late = early[side], late[side]
        early_tick, base, base_score, _ = rows_early[contact.BASE]
        late_tick, win, score, _ = rows_late[contact.BASE]
        assert base == win and base_score == score
        assert late_tick == -1 or late_tick >= early_tick + DELAY
        assert {row[0] for row in rows_late.values()} == {late_tick}
        options = {action: (row[3], 0, 0) for action, row in rows_late.items() if action != contact.BASE}
        pick = contact.choose(options, weights) or contact.BASE
        rows.append(dict(side=side, baseline=base, ticks=[early_tick, late_tick],
                         alternatives=[len(rows_early) - 1, len(rows_late) - 1],
                         early=max(row[1] for row in rows_early.values()), late=max(row[1] for row in rows_late.values()),
                         model=rows_late[pick][1], model_action=pick))
    result = dict(case, states=rows, table=output.name, sha256=hashlib.sha256(output.read_bytes()).hexdigest(),
                  original_sha256=case["sha256"], cpu_seconds=cpu)
    Path(f"result-{name}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {name} cpu_seconds={cpu:.2f}", flush=True)
    return result


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    weights = [int(value) for value in WEIGHTS.read_text(encoding="ascii").split(",")]
    assert len(weights) == WIDTH
    cases = [evaluate(case, weights) for case in json.loads(SOURCE.read_bytes())["cases"]]
    rows = [row for case in cases for row in case["states"]]
    points = {arm: mean((row[arm] + 1) / 2 for row in rows) for arm in ("baseline", "early", "late", "model")}
    report = dict(cohort="b-delay", feature_count=WIDTH, delay=DELAY, states=len(rows), points=points,
                  alternatives=sum(row["alternatives"][1] for row in rows),
                  both_ceiling=mean((max(row["early"], row["late"]) + 1) / 2 for row in rows),
                  improved_later=sum(row["late"] > row["early"] for row in rows),
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    Path("delay-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
