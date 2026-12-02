"""Freeze action labels and evaluate initial candidate descriptors in LoopLab."""

import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path


LAB = Path("D:/rts-vox-ml")
OLD = LAB / "runs/rts-vox-v18-meta-order-table-v1/nodes/node_0"
FRESH = LAB / "runs/rts-vox-v18-meta-order-hold-v1/nodes/node_0"
SOURCE = Path("C:/Users/artyo/Documents/rts-vox/scripts")
WORKER = LAB / "scoring/train_battle_meta_candidates_v1.exe"
STOCK = LAB / "meta-packs/opponent-salvo-v18-f3066975.ron"
TRAINER = SOURCE / "train_battle_meta_candidates.py"
ASSETS = {"worker": WORKER, "stock": STOCK, "scorer": Path(__file__).resolve(),
          "old_index": OLD / "orders-index.json", "fresh_index": FRESH / "orders-index.json"}
for script in (TRAINER.name, "train_battle_meta_opening.py", "train_battle_meta_rl.py",
               "train_opening_scout.py", "train_plan_search.py", "score_battle_ai_ml.py"):
    ASSETS[script] = SOURCE / script
OLD_CASES = json.loads(ASSETS["old_index"].read_bytes())["cases"]
FRESH_CASES = json.loads(ASSETS["fresh_index"].read_bytes())["cases"]
for case in OLD_CASES:
    ASSETS[case["table"]] = OLD / case["table"]
for case in FRESH_CASES:
    for ticks in (1, 100):
        name = f"actions-{case['family']}-{case['seed']}-{ticks}.tsv"
        ASSETS[name] = FRESH / name
POLICY = FRESH / "v18-fixed.tsv"
ASSETS["policy"] = POLICY
ENV = {**os.environ, "RTS_ML_THREADS": "1", "OPENBLAS_NUM_THREADS": "1", "OMP_NUM_THREADS": "1"}


def describe(case):
    seed, family = case["seed"], case["family"]
    destination = Path(f"descriptors-{family}-{seed}.tsv")
    command = [str(WORKER), "--rollout-meta", str(POLICY), str(POLICY), str(destination), "-", str(seed),
               "1", "0", str(STOCK), f"--meta-family={family}", "--meta-order-actions", "--meta-order-features"]
    if case["mixed"]:
        command.append("--mixed-armies")
    result = subprocess.run(command, env=ENV, capture_output=True, text=True, timeout=40,
                            creationflags=subprocess.CREATE_NO_WINDOW)
    if result.returncode or result.stdout.strip() != "META_ORDER_FEATURES 4 8":
        raise RuntimeError(f"{family}/{seed}: {result.returncode} {result.stderr[-800:]}")
    return destination


def fit(label, tables, descriptors, held_seeds=()):
    output = Path(f"fit-{label}.json")
    command = [sys.executable, str(TRAINER), "--actions", "8", "--out", str(output)]
    for path in descriptors:
        command.extend(("--descriptors", str(path)))
    for seed in held_seeds:
        command.extend(("--holdout-seed", str(seed)))
    command.extend(f"v18={table}" for table in tables)
    subprocess.run(command, env=ENV, check=True, timeout=40)
    result = json.loads(output.read_bytes())
    return dict(states=result["states"], result={split: {name: {metric: value for metric, value in scores.items()
                                                              if metric != "rows"}
                                                      for name, scores in variants.items()}
                                               for split, variants in result["result"].items()})


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    old = [describe(case) for case in OLD_CASES]
    fresh = [describe(case) for case in FRESH_CASES]
    old_labels = [ASSETS[case["table"]] for case in OLD_CASES]
    fresh_labels = {ticks: [ASSETS[f"actions-{case['family']}-{case['seed']}-{ticks}.tsv"]
                           for case in FRESH_CASES] for ticks in (1, 100)}
    results = dict(old=fit("old", old_labels, old),
                   short=fit("short", [*old_labels, *fresh_labels[1]], [*old, *fresh],
                             [case["seed"] for case in FRESH_CASES]),
                   held=fit("held", fresh_labels[100], fresh))
    report = dict(holdout_points=results["short"]["result"]["holdout"]["candidate"]["points"], **results)
    Path("candidate-index.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
