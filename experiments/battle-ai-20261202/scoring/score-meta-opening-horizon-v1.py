"""Reproduce the measured openings with short native forecasts of each order."""

import csv
import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
pairwise = import_module("score-meta-opening-relative-fit-v1")
actor = import_module("score-contact-followup-actor-fit-v1")
absolute, corpus, transfer = pairwise.absolute, pairwise.corpus, pairwise.transfer
contact = transfer.contact
extension = actor.extension
SOURCE = absolute.SOURCE
WORKER = contact.LAB / "scoring/train_battle_meta_opening_horizons_v1.exe"
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "pairwise": pairwise.ASSETS["scorer"],
          **{key: pairwise.ASSETS[key] for key in ("source", "reader", "absolute", "solver", "features")},
          "confirmation": extension.ASSETS["scorer"], "stock": transfer.STOCK}
OUTPUT = "meta-opening-horizon-index.json"
SCOPES = (("open", 20264731, False), ("ridge", 20264731, True), ("crossing", 20264732, False),
          ("shield", 20264732, True), ("spider", 20264733, True))
HORIZONS = (40, 80, 160, 320)
MODES = ("fixed", "learned", "all")


def forecasts(job, paths):
    family, seed, mixed, original = job
    table = Path(f"meta-opening-horizons-{family}-{seed}-{'mixed' if mixed else 'standard'}.tsv")
    offsets = ",".join(map(str, HORIZONS))
    command = [str(WORKER), "--rollout-meta", str(paths["v18"]), str(paths["v18"]),
               str(table), "-", str(seed), "1", "0", str(transfer.STOCK), "--meta-order-actions",
               f"--meta-order-ticks={corpus.ORDER_TICKS}", f"--meta-order-checkpoints={offsets}",
               f"--meta-family={family}", "--meta-action-table"]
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
        if child.returncode or stdout.strip() != f"META_ACTIONS 4 {len(corpus.ACTIONS)}":
            raise RuntimeError(f"{table.stem}: {child.returncode}: {stdout[-400:]} {stderr[-800:]}")
        elapsed = contact.cpu_time(child)
    old = absolute.load_table(original)
    branches = {}
    with table.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["arena"], row["side"], int(row["action"])
            assert key not in branches
            trace = json.loads(row.pop("phase_trace"))
            assert row == old[key]
            assert len(trace) == len(HORIZONS)
            assert all(len(entry) == 9 and 0 <= entry[0] <= cap for entry, cap in zip(trace, HORIZONS, strict=True))
            assert all(a[0] <= b[0] for a, b in zip(trace, trace[1:]))
            assert all(entry[1] == int(row["win"]) for entry in trace if min(entry[4:6]) == 0)
            branches[key] = trace
    assert len(branches) == 4 * len(corpus.ACTIONS)
    print(f"Matched {table.stem} rows={len(branches)} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(family=family, seed=seed, mixed=mixed, table=table.name, sha256=transfer.digest(table),
                original_sha256=transfer.digest(original), rows=len(branches), cpu_seconds=elapsed), branches


def shortlists(key, i, matrices, banks, training):
    geometry, _, delta, available, far = matrices
    retained = [a for a in range(len(corpus.ACTIONS)) if a != absolute.BASELINE and available[i, a]]
    train_mask = np.asarray(training) & (far == far[i])
    expected = (delta[train_mask].mean(axis=1) * available[train_mask]).mean(axis=0)
    fixed = sorted(retained, key=lambda a: (-expected[a], a))[:2]
    weights = banks[f"seed/{key[0]}"][0]
    ranking = geometry[i] @ weights
    selected = sorted(retained, key=lambda a: (-ranking[a], a))[:2]
    return fixed, selected, retained


def choose(root, candidates, branches, horizon):
    passing = [a for a in candidates if extension.late_gate({"trace": root}, {"trace": branches[a]}, horizon)]
    action = min(passing, key=lambda a: (-(extension.resolved(branches[a][horizon]) == 1),
                                        -extension.margin({"trace": root}, {"trace": branches[a]}, horizon), a),
                 default=absolute.BASELINE)
    work = root[horizon][0] + sum(branches[a][horizon][0] for a in candidates)
    assert work <= (1 + len(candidates)) * HORIZONS[horizon]
    return action, work


def summarize(rows):
    result = {}
    for mode in MODES:
        result[mode] = {str(h): dict(points=mean((r["arms"][mode][i]["outcome"] + 1) / 2 for r in rows),
                                     work=sum(r["arms"][mode][i]["work"] for r in rows),
                                     improved=sum(r["arms"][mode][i]["outcome"] > r["baseline"] for r in rows),
                                     regressed=sum(r["arms"][mode][i]["outcome"] < r["baseline"] for r in rows))
                        for i, h in enumerate(HORIZONS)}
    return dict(games=len(rows), v18=mean((r["baseline"] + 1) / 2 for r in rows), schedules=result)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen opening horizons inputs differ from the request")
    data = json.loads(SOURCE.read_bytes())
    states, desc, manifest = absolute.read(data)
    keys = sorted(states)
    indexes = {key: i for i, key in enumerate(keys)}
    banks, _, matrices, timing = pairwise.train(states, keys, desc, manifest)
    archives = {(c["seed"], c["mixed"]): c for c in data["jobs"]}
    jobs = []
    for family, seed, mixed in SCOPES:
        record = archives[seed, mixed]
        filename, = (name for name in record["tables"] if name.endswith("-v18.tsv"))
        path = SOURCE.parent / filename
        assert transfer.digest(path) == record["tables"][filename]
        jobs.append((family, seed, mixed, path))
    controls = corpus.policies()
    with ThreadPoolExecutor(max_workers=2) as pool:
        measured = list(pool.map(lambda job: forecasts(job, controls), jobs))
    details, states_out = [], []
    validation = absolute.validation_folds(keys, manifest)
    for info, checked in measured:
        details.append(info)
        seed, mixed = info["seed"], info["mixed"]
        for arena, side in sorted({k[:2] for k in checked}):
            key = seed, mixed, arena, side
            branches = {a: checked[arena, side, a] for a in range(len(corpus.ACTIONS))}
            root = branches[absolute.BASELINE]
            training = validation[f"seed/{seed}"]
            options = shortlists(key, indexes[key], matrices, banks, training)
            y = manifest[key]["outcomes"]["v18"]
            results = {}
            for mode, actions in zip(MODES, options, strict=True):
                comparisons = [choose(root, actions, branches, i) for i in range(len(HORIZONS))]
                results[mode] = [dict(action=a, work=work, outcome=y[a]) for a, work in comparisons]
            states_out.append(dict(arena=arena, side=side, mixed=mixed, baseline=y[absolute.BASELINE], arms=results))
    summary = summarize(states_out)
    result = dict(assets=frozen, horizons=HORIZONS, cases=details, states=states_out, summary=summary, timing=timing)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["schedules"]["learned"]["160"]["points"], **summary}), flush=True)


if __name__ == "__main__":
    main()
