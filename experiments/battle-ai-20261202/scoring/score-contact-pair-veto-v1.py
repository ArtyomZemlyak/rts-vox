"""Fit an RTS guard against a coordinated route displacing a better single order."""

import json
import os
import sys
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from itertools import combinations
from pathlib import Path
from statistics import mean


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-pair-pool-transfer-v1")
after, pool = transfer.after, transfer.pool
paired, swap, forecast = pool.paired, pool.swap, pool.forecast
contact = pool.conflict.contact
TRIALS = transfer.RUNS / "rts-vox-contact-slate-fill-transfer-v1/nodes/node_0/contact-slate-fill-transfer-index.json"
WORKER = contact.LAB / "scoring/train_battle_contact_selected_labels_v1.exe"
ASSETS = {**pool.slate.ASSETS, "worker": WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(),
          "after": Path(after.__file__).resolve(), "trials": TRIALS, "recent": pool.RECENT,
          "new-pairs": transfer.LABELS, "fitting": Path(forecast.shortlist.__file__).resolve()}
OUTPUT = "contact-pair-veto-index.json"
MODES = ("original", "filled", "margin-12", "learned-veto", "learned-positive")
MARGIN = forecast.trajectory.HEURISTIC_MARGIN
BASE = paired.BASE


def example(state, pair, orders):
    original = forecast.select_action(orders, state.short, state.long) or BASE
    filled = forecast.select_action((*orders, pair), state.short, state.long) or BASE
    if filled != pair:
        assert filled == original
        return None
    is_long = forecast.trajectory.heuristic_choice((*orders, pair), state.short) is None
    frames = state.long if is_long else state.short
    gain = frames[pair][-1][-1] - frames[original][-1][-1]
    assert gain >= 0
    shortened = after.encode(state.short[pair])[1:] - after.encode(state.short[original])[1:]
    last = (after.encode(frames[pair] * 3)[1:8] - after.encode(frames[original] * 3)[1:8]
            if is_long else np.zeros(7))
    inputs = np.concatenate(([1, is_long, original == BASE, min(gain, 400) / 400], shortened, last))
    return dict(state=state, original=original, pair=pair, inputs=inputs, gain=gain, long=is_long,
                original_points=state.points[original], filled_points=state.points[pair])


def training_examples(states):
    rows = []
    for battle in states:
        examples = []
        for pair in battle.pairs:
            orders = tuple((1, 0, index) for index in pair[1:])
            row = example(battle, pair, orders)
            if row:
                examples.append(row)
        if examples:
            rows.extend(dict(row, mass=1 / len(examples)) for row in examples)
    return rows


def fit(rows):
    states = [row["state"] for row in rows]
    folds = forecast.trajectory.fitting_folds(states)
    groups = np.asarray([state.seed % 4 for state in states])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    inputs = np.asarray([row["inputs"] for row in rows])
    targets = np.asarray([row["filled_points"] - row["original_points"] for row in rows])
    weights = np.asarray(list(folds.values())) * [row["mass"] for row in rows]
    penalty = np.diag([2] * 4 + [8] * (inputs.shape[1] - 4))
    (fitted,), timing = forecast.shortlist.fit([(inputs, weights, targets, penalty)], True)
    return folds, fitted, timing


def evaluate(row, weights):
    original, filled = row["original_points"], row["filled_points"]
    predicted = float(row["inputs"] @ weights / forecast.phase.WEIGHT_SCALE)
    return dict(seed=row["state"].seed, family=row["state"].family, opponent=row["state"].opponent,
                side=row["state"].side, long=row["long"], forecast_gain=row["gain"], predicted=predicted,
                policies=dict(zip(MODES, (original, filled, filled if row["gain"] >= MARGIN else original,
                                          original if predicted < -0.10 else filled,
                                          filled if predicted >= 0.10 else original), strict=True)))


def summary(rows):
    return dict(games=len({(r["seed"], r["opponent"], r["side"]) for r in rows}),
                comparisons=len(rows),
                policies={mode: dict(points=mean(row["policies"][mode] for row in rows),
                                     improved=sum(row["policies"][mode] > row["policies"]["original"] for row in rows),
                                     regressed=sum(row["policies"][mode] < row["policies"]["original"] for row in rows))
                          for mode in MODES})


def label(case):
    family, seed, deployment, opponent = paired.case_key(case)
    affected = {side: row for side, row in case["native"].items() if row["fill"]["action"][0] == 4
                and row["filled_slate"] != row["original_slate"]}
    if not affected:
        return case, {}, None
    path = Path(f"selected-{family}-{seed}-{opponent}.tsv")
    specification = ":".join(";".join(",".join(map(str, order)) for order in affected.get(side, {}).get("filled_slate", []))
                             for side in ("Allied", "Enemy"))
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--label-paired-moves", "--contact-context",
               "--preview-checkpoints=40,80,160,320,4294967295", f"--label-contact-orders={specification}"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, path.stem, threads=2)
    digest = paired.digest(path)
    observed = paired.read_table(path, dict(case, sha256=digest))
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, observed.values()))}"
    for side, orders in observed.items():
        expected = affected.get(side, {}).get("filled_slate", [])
        assert set(orders) == {BASE, *(tuple(a) for a in expected)}
    return case, observed, dict(table=path.name, sha256=digest, cpu_seconds=cpu)


def validate_fresh(case, sides, weights):
    family, seed, deployment, opponent = paired.case_key(case)
    output = []
    for side, labels in sides.items():
        record = case["native"][side]
        if len(labels) != 4:
            continue
        battle = swap.Battle("vacant-slot", family, seed, deployment, opponent, side,
                             {a: (row.features,) for a, row in labels.items() if a[0] == 1},
                             tuple(a for a in labels if a[0] == 4),
                             {a: (row.outcome + 1) / 2 for a, row in labels.items()},
                             {a: row.trajectory[:3] for a, row in labels.items()},
                             {a: row.trajectory[3:4] for a, row in labels.items()})
        pair, = battle.pairs
        row = example(battle, pair, tuple(battle.ordinary))
        assert row and row["original"] == tuple(record["original"]["action"])
        assert (2 * row["original_points"] - 1, 2 * row["filled_points"] - 1) == (
            record["original"]["outcome"], record["fill"]["outcome"])
        output.append(evaluate(row, weights))
    return output


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen pair veto assets differ from the request")
    old, difficult = swap.read_battles()
    recent = swap.paired_battles(pool.RECENT, "recent")
    new_pairs = swap.paired_battles(transfer.LABELS, "ridge-corpus")
    manifest = json.loads(TRIALS.read_bytes())
    layers = [{state.seed for state in layer} for layer in (old, difficult, recent, new_pairs)]
    layers.append({case["seed"] for case in manifest["screened"]})
    assert all(not first.intersection(second) for first, second in combinations(layers, 2))
    rows = training_examples([*old, *recent, *new_pairs])
    folds, weights, timing = fit(rows)
    results = defaultdict(list)
    for (fold, mask), fitted in zip(folds.items(), weights, strict=True):
        split, _, label_name = fold.partition("/")
        if label_name:
            results[split].extend(evaluate(row, fitted) for row, used in zip(rows, mask, strict=True) if not used)
    results["difficult"] = [evaluate(row, weights[0]) for row in training_examples(difficult)]
    records = []
    fresh = []
    with ThreadPoolExecutor(max_workers=2) as workers:
        for case, observed, artifact in workers.map(label, manifest["replayed"]):
            if artifact is None:
                continue
            outcomes = validate_fresh(case, observed, weights[0])
            records.append(dict(seed=case["seed"], opponent=case["opponent"], outcomes=outcomes, **artifact))
            fresh.extend(outcomes)
            print(f"Completed {artifact['table']} cpu_seconds={artifact['cpu_seconds']:.2f}", flush=True)
    expected_count = sum(row["fill"]["action"][0] == 4 and row["filled_slate"] != row["original_slate"]
                         for case in manifest["replayed"] for row in case["native"].values())
    assert len(fresh) == expected_count and fresh
    results["screened"] = fresh
    reports = {split: summary(rows) for split, rows in results.items()}
    record = dict(assets=frozen, fit_count=len(rows), weights=weights[0], timing=timing, reports=reports,
                  screened_games=manifest["screened_games"], native_labels=records)
    Path(OUTPUT).write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"screened_veto_points": reports["screened"]["policies"]["learned-veto"]["points"],
                      "policies": {scope: report["policies"] for scope, report in reports.items()}, "timing": timing}),
          flush=True)


if __name__ == "__main__":
    main()
