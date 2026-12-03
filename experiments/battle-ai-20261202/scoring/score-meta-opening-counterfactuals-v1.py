"""Generate matched outcomes for direct opening orders against Rules and v18."""

import csv
import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-meta-self-play-transfer-v1")
contact = transfer.contact
ASSETS = {"scorer": Path(__file__).resolve(), "worker": transfer.WORKER, "stock": transfer.STOCK,
          "runner": transfer.ASSETS["runner"], "reader": transfer.ASSETS["scorer"]}
OUTPUT = "meta-opening-counterfactuals-index.json"
SEEDS = (20264731, 20264732, 20264733)
ACTIONS = ("rules", "v18", "focus", "left", "right", "pressure", "cover", "joint-salvo-live")
OPPONENTS = ("rules", "v18")
INPUTS = 22
ORDER_TICKS = 100


def policies():
    rows = [0] * (len(ACTIONS) * (INPUTS + 1))
    paths = {}
    for action, name in enumerate(OPPONENTS):
        coeff = rows.copy()
        coeff[(action + 1) * (INPUTS + 1) - 1] = 10000
        path = Path(f"meta-opening-fixed-{name}.tsv")
        path.write_text(",".join(map(str, coeff)), encoding="ascii")
        paths[name] = path
    return paths


def worker(seed, mixed, paths, name):
    features = name == "features"
    prefix = f"meta-opening-{seed}-{'mixed' if mixed else 'standard'}"
    table = Path(f"{prefix}-{name}.tsv")
    opponent = paths["v18" if features else name]
    command = [str(transfer.WORKER), "--rollout-meta", str(paths["v18"]), str(opponent),
               str(table), "-", str(seed), "1", "0", str(transfer.STOCK), "--meta-order-actions",
               f"--meta-order-ticks={ORDER_TICKS}", "--meta-order-features" if features else "--meta-action-table"]
    if mixed:
        command.append("--mixed-armies")
    with subprocess.Popen(command, env={**os.environ, "RTS_ML_THREADS": "2"}, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as child:
        try:
            stdout, stderr = child.communicate(timeout=900)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate()
            raise
        header = "META_ORDER_FEATURES" if features else "META_ACTIONS"
        if child.returncode or stdout.strip() != f"{header} 20 {len(ACTIONS)}":
            raise RuntimeError(f"{table.stem}: {child.returncode}: {stdout[-400:]} {stderr[-800:]}")
        elapsed = contact.cpu_time(child)
    with table.open(newline="", encoding="utf-8") as file:
        records = list(csv.DictReader(file, delimiter="\t"))
    rows = {}
    for row in records:
        action = int(row["action"])
        key = row["arena"], row["side"], action
        arena = transfer.ARENA.fullmatch(key[0])
        assert arena and int(arena[3]) == seed and arena[2] in transfer.FAMILIES
        assert row["side"] in transfer.SIDES and 0 <= action < len(ACTIONS) and int(row["tick"]) == 0
        assert key not in rows
        if features:
            desc = json.loads(row["candidate_features"])
            assert len(desc) == 8 and all(type(v) is int and v >= 0 for v in desc) and desc[0] in (0, 1)
            rows[key] = desc
        else:
            context = json.loads(row["features"])
            assert len(context) == INPUTS and all(type(v) is int and 0 <= v <= 127 for v in context)
            assert int(row["win"]) in (-1, 0, 1) and int(row["reused"]) in (0, 1)
            rows[key] = dict(outcome=int(row["win"]), context=context, reused=int(row["reused"]))
    assert len(rows) == 20 * len(ACTIONS)
    print(f"Completed {table.stem} rows={len(rows)} cpu_seconds={elapsed:.2f}", flush=True)
    return rows, table.name, transfer.digest(table), elapsed


def evaluate(job, paths):
    seed, mixed = job
    results = {name: worker(seed, mixed, paths, name) for name in ("features", *OPPONENTS)}
    descriptors, rules, v18 = (results[name][0] for name in ("features", *OPPONENTS))
    assert descriptors.keys() == rules.keys() == v18.keys()
    cases = []
    for arena, side in sorted({key[:2] for key in descriptors}):
        actions = [(arena, side, i) for i in range(len(ACTIONS))]
        data = [v18[k]["context"] for k in actions] + [rules[k]["context"] for k in actions]
        assert all(context == data[0] for context in data)
        available = [k[-1] for k in actions if descriptors[k][0]]
        assert {0, 1}.issubset(available)
        outcomes = {opponent: [results[opponent][0][k]["outcome"] for k in actions] for opponent in OPPONENTS}
        repeated = {opponent: sum(results[opponent][0][k]["reused"] for k in actions) for opponent in OPPONENTS}
        layout = transfer.ARENA.fullmatch(arena)
        cases.append(dict(arena=arena, side=side, family=layout[2], deployment="approach" if layout[1] == "approach" else "close",
                          available=available, outcomes=outcomes, repeated=repeated))
    return dict(seed=seed, mixed=mixed, cases=cases, tables={entry[1]: entry[2] for entry in results.values()},
                cpu_seconds=sum(entry[3] for entry in results.values()))


def summarize(rows):
    reference = {opponent: mean((row["outcomes"][opponent][1] + 1) / 2 for row in rows) for opponent in OPPONENTS}
    oracle = {opponent: mean((max(row["outcomes"][opponent][i] for i in row["available"]) + 1) / 2 for row in rows)
              for opponent in OPPONENTS}
    shared = mean((max(mean(row["outcomes"][opponent][i] for opponent in OPPONENTS) for i in row["available"]) + 1) / 2
                  for row in rows)
    witnesses = {ACTIONS[i]: sum(i in row["available"] and row["outcomes"]["v18"][i] > row["outcomes"]["v18"][1] for row in rows)
                 for i in range(2, len(ACTIONS))}
    return dict(games_per_opponent=len(rows), reference=reference, oracle=oracle, shared_oracle=shared,
                gains_against_v18=witnesses,
                repeated=sum(sum(row["repeated"].values()) for row in rows))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen opening counterfactual inputs differ from the request")
    paths = policies()
    jobs = [(seed, mixed) for seed in SEEDS for mixed in (False, True)]
    with ThreadPoolExecutor(max_workers=3) as pool:
        measured = list(pool.map(lambda job: evaluate(job, paths), jobs))
    rows = [c for result in measured for c in result["cases"]]
    summary = summarize(rows)
    strata = {kind: summarize([c for c in rows if c["deployment"] == kind]) for kind in ("approach", "close")}
    result = dict(assets=frozen, seeds=SEEDS, order_ticks=ORDER_TICKS, actions=ACTIONS, summary=summary, strata=strata,
                  jobs=measured, cpu_seconds=sum(c["cpu_seconds"] for c in measured))
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["oracle"]["v18"], **summary, "cpu_seconds": result["cpu_seconds"]}), flush=True)


if __name__ == "__main__":
    main()
