"""Fit direct opening orders from paired outcomes on identical starting states."""

import csv
import json
import os
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
corpus = import_module("score-meta-opening-counterfactuals-v1")
actor = import_module("score-contact-followup-actor-fit-v1")
from train_battle_meta_candidates import design_matrix
from train_battle_meta_rl import QUANTIZATION

transfer, audit = corpus.transfer, corpus.transfer.audit
SOURCE = transfer.contact.LAB / "runs/rts-vox-meta-opening-counterfactuals-v1/nodes/node_0" / corpus.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "reader": corpus.ASSETS["scorer"],
          "features": transfer.contact.SCRIPTS / "train_battle_meta_candidates.py",
          "opening_schema": transfer.contact.SCRIPTS / "train_battle_meta_opening.py",
          "quantization": transfer.contact.SCRIPTS / "train_battle_meta_rl.py",
          "solver": actor.ASSETS["solver"], "audit": actor.ASSETS["audit"]}
OUTPUT = "meta-opening-counterfactual-fit-index.json"
POLICY = "meta-opening-counterfactual-context.tsv"
BASELINE = 1
MODELS = ("context-native", "geometry-mean", "geometry-risk", "geometry-worst", "geometry-safe-pair")
MODES = ("v18", "fixed-distance", *MODELS, "paired-oracle", "no-loss-oracle")
ROSTERS = ("standard", "mixed")
MARGIN = 0.035
HARM_COST = 1.5
VALUE_SCALE = actor.fit.model.forecast.phase.WEIGHT_SCALE


def load_table(path):
    with path.open(newline="", encoding="utf-8") as file:
        rows = list(csv.DictReader(file, delimiter="\t"))
    out = {(r["arena"], r["side"], int(r["action"])): r for r in rows}
    assert len(out) == len(rows) == 20 * len(corpus.ACTIONS)
    return out


def read(data):
    assert tuple(data["actions"]) == corpus.ACTIONS
    states, descriptors, manifest = {}, {}, {}
    for job in data["jobs"]:
        seed, mixed = job["seed"], job["mixed"]
        paths = {name.rsplit("-", 1)[-1].removesuffix(".tsv"): SOURCE.parent / name for name in job["tables"]}
        assert set(paths) == {"features", *corpus.OPPONENTS}
        for path in paths.values():
            assert transfer.digest(path) == job["tables"][path.name]
        tables = {name: load_table(path) for name, path in paths.items()}
        for case in job["cases"]:
            arena, side = case["arena"], case["side"]
            key = seed, mixed, arena, side
            assert key not in manifest
            context = json.loads(tables["v18"][arena, side, BASELINE]["features"])
            assert len(context) == corpus.INPUTS
            results, available = {}, []
            for action in range(len(corpus.ACTIONS)):
                raw = arena, side, action
                desc = json.loads(tables["features"][raw]["candidate_features"])
                assert desc[0] in (0, 1)
                descriptors[(*key, action)] = desc
                if desc[0]:
                    available.append(action)
                for opponent in corpus.OPPONENTS:
                    row = tables[opponent][raw]
                    assert json.loads(row["features"]) == context and int(row["tick"]) == 0
                    win, score = int(row["win"]), float(row["score"])
                    assert win == case["outcomes"][opponent][action] and np.isfinite(score)
                    results.setdefault(opponent, []).append((win, score))
            assert available == case["available"] and BASELINE in available
            for opponent in corpus.OPPONENTS:
                assert all(outcome == results[opponent][BASELINE] for i, outcome in enumerate(results[opponent])
                           if i not in available)
            states[key] = context, results
            manifest[key] = dict(seed=seed, mixed=mixed, **case)
    return states, descriptors, manifest


def fitting_inputs(states, keys, descriptors, manifest):
    actions = len(corpus.ACTIONS)
    labels = np.asarray([[states[k][1][opponent] for opponent in corpus.OPPONENTS] for k in keys])
    delta = (labels[:, :, :, 0] - labels[:, :, BASELINE:BASELINE + 1, 0]) / 2
    score_delta = labels[:, :, :, 1] - labels[:, :, BASELINE:BASELINE + 1, 1]
    target = delta + 0.10 * np.tanh(score_delta / 140)
    available = np.asarray([[i in manifest[k]["available"] for i in range(actions)] for k in keys])
    base, geometry = design_matrix(states, keys, descriptors, actions)
    return base, geometry, delta, target, available


def validation_folds(keys, manifest):
    folds = {"full": [True] * len(keys)}
    for seed in sorted({k[0] for k in keys}):
        folds[f"seed/{seed}"] = [k[0] != seed for k in keys]
    for family in transfer.FAMILIES:
        folds[f"family/{family}"] = [manifest[k]["family"] != family for k in keys]
    if {k[1] for k in keys} == {False, True}:
        for mixed, label in enumerate(ROSTERS):
            folds[f"roster/{label}"] = [k[1] != mixed for k in keys]
    return folds


def static_policies(folds, delta, available, far):
    static = {}
    for name, choices in folds.items():
        fixed = []
        for value in (False, True):
            use = np.asarray(choices) & (far == value)
            if not any(use):
                fixed.append(BASELINE)
                continue
            # An ineligible action would continue with the same v18 pack.
            expected = (delta[use].mean(axis=1) * available[use]).mean(axis=0)
            fixed.append(int(np.argmax(expected)) if expected.max() > 0 else BASELINE)
        static[name] = fixed
    return static


def train(states, keys, descriptors, manifest):
    base, geometry, delta, target, available = fitting_inputs(states, keys, descriptors, manifest)
    folds = validation_folds(keys, manifest)
    selected = np.asarray(list(folds.values()))
    mass = available / available.sum(axis=1, keepdims=True)
    w = (selected[:, :, None] * mass).reshape(len(folds), -1)
    mean_target = target.mean(axis=1)
    safe_gain = np.where(np.all(delta >= 0, axis=1), np.maximum(0, delta.mean(axis=1)), 0)
    worst_loss = np.maximum(0, -delta.min(axis=1))
    batches = []
    for matrix, labels in ((base, mean_target), (geometry, mean_target),
                           (geometry, np.maximum(delta, 0).mean(axis=1)),
                           (geometry, np.maximum(-delta, 0).mean(axis=1)),
                           (geometry, target[:, 0]), (geometry, target[:, 1]),
                           (geometry, safe_gain), (geometry, worst_loss)):
        x = matrix.reshape(-1, matrix.shape[-1])
        penalty = np.eye(x.shape[1]) * 2.5
        batches.append((x, w, labels.ravel(), penalty))
    weights, timing = actor.fit.model.forecast.shortlist.fit(batches, True)
    banks = {key: tuple(np.asarray(head[i]) for head in weights) for i, key in enumerate(folds)}
    far = np.asarray([states[k][0][10] >= 64 for k in keys])
    static = static_policies(folds, delta, available, far)
    return banks, static, (base, geometry, delta, available, far), timing


def native_context(coefficients):
    width = corpus.INPUTS + 1
    exported = np.rint(coefficients.reshape(len(corpus.ACTIONS), width) * (QUANTIZATION / VALUE_SCALE)).astype(int)
    exported[BASELINE, -1] += int(np.ceil(MARGIN * QUANTIZATION))
    assert np.abs(exported).max() <= 1_000_000
    return exported


def export_context(coefficients):
    exported = native_context(coefficients)
    path = Path(POLICY)
    path.write_text(",".join(map(str, exported.ravel())), encoding="ascii")
    return transfer.digest(path)


def selected(scores, mask):
    adjusted = scores - scores[BASELINE]
    action = int(np.argmax(np.where(mask, adjusted, -np.inf)))
    return action if mask[action] and adjusted[action] >= MARGIN else BASELINE


def evaluate(keys, manifest, matrices, banks, static, fold):
    base, geometry, delta, valid, far = matrices
    states_by_case = {}
    native = {name: native_context(bank[0]) for name, bank in banks.items()}
    for i, key in enumerate(keys):
        scenario = manifest[key]
        name = fold(key, scenario)
        _, nominal, gain, harm, rules, v18, safe_gain, worst_loss = banks[name]
        first = static[name][int(far[i])]
        first = first if valid[i, first] else BASELINE
        features = np.rint(base[i, 0, :corpus.INPUTS + 1] * 127).astype(int)
        plain = int(np.argmax(native[name] @ features))
        plain = plain if valid[i, plain] else BASELINE
        descriptors = geometry[i] @ np.asarray([nominal, gain, harm, rules, v18, safe_gain, worst_loss]).T / VALUE_SCALE
        net, good, bad, a, b, good_on_pair, loss_on_either = descriptors.T
        risk = np.maximum(0, good) - HARM_COST * np.maximum(0, bad)
        robust = np.minimum(a - a[BASELINE], b - b[BASELINE])
        paired_risk = np.maximum(0, good_on_pair) - HARM_COST * np.maximum(0, loss_on_either)
        mean_delta = delta[i].mean(axis=0)
        safe = valid[i] & np.all(delta[i] >= 0, axis=0)
        best = int(np.argmax(np.where(valid[i], mean_delta, -np.inf)))
        no_loss = int(np.argmax(np.where(safe, mean_delta, -np.inf)))
        actions = (BASELINE, first, plain, selected(net, valid[i]),
                   selected(risk, valid[i]), selected(robust, valid[i]), selected(paired_risk, valid[i]), best, no_loss)
        seed, mixed, arena, side = key
        family, distance = scenario["family"], scenario["deployment"]
        cluster = corpus.SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(family)
        for opponent in corpus.OPPONENTS:
            identity = seed, mixed, arena, opponent
            record = states_by_case.setdefault(identity, dict(seed=cluster, generation_seed=seed, mixed=mixed, arena=arena,
                                                              roster=ROSTERS[mixed], deployment=distance, family=family,
                                                              opponent=opponent, states=[]))
            y = scenario["outcomes"][opponent]
            record["states"].append(dict(side=side, outcomes=[y[action] for action in actions], actions=actions))
    return list(states_by_case.values())


def points(cases, modes=MODES):
    rows = [s for c in cases for s in c["states"]]
    return {k: mean((s["outcomes"][i] + 1) / 2 for s in rows) for i, k in enumerate(modes)}


def summarize(cases, modes=MODES, models=MODELS):
    comparisons = {}
    for opponent in corpus.OPPONENTS:
        selected_cases = [c for c in cases if c["opponent"] == opponent]
        for arm in models:
            for baseline in modes[:2]:
                states = [s for c in selected_cases for s in c["states"]]
                a, b = modes.index(arm), modes.index(baseline)
                comparisons[f"{opponent}/{arm}/{baseline}"] = dict(**audit.paired(selected_cases, arm, baseline, modes),
                    improved_games=sum(s["outcomes"][a] > s["outcomes"][b] for s in states),
                    regressed_games=sum(s["outcomes"][a] < s["outcomes"][b] for s in states))
    audit.adjust_holm(comparisons)
    groups = {name: {k: points(v, modes) for k, v in audit.grouped(cases, fields).items()}
              for name, fields in (("opponent", ("opponent",)), ("opponent_deployment", ("opponent", "deployment")),
                                   ("opponent_family", ("opponent", "family")), ("opponent_roster", ("opponent", "roster")))}
    states = [s for c in cases for s in c["states"]]
    return dict(points=points(cases, modes), groups=groups, comparisons=comparisons,
                actions={k: {name: sum(s["actions"][i] == a for s in states) for a, name in enumerate(corpus.ACTIONS)}
                         for i, k in enumerate(modes)}, cases=cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen opening fit inputs differ from the request")
    states, desc, manifest = read(json.loads(SOURCE.read_bytes()))
    keys = sorted(states)
    assert len(keys) == 120
    banks, static, matrices, timing = train(states, keys, desc, manifest)
    splits = {"seed": lambda key, _: f"seed/{key[0]}", "family": lambda _, scenario: f"family/{scenario['family']}",
              "roster": lambda key, _: f"roster/{ROSTERS[key[1]]}"}
    reports = {name: summarize(evaluate(keys, manifest, matrices, banks, static, fold)) for name, fold in splits.items()}
    native_digest = export_context(banks["full"][0])
    result = dict(assets=frozen, modes=MODES, reports=reports, timing=timing, margin=MARGIN, harm_cost=HARM_COST,
                  weights=[coef.tolist() for coef in banks["full"]], native={POLICY: native_digest})
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["groups"]["opponent"]["v18"]["context-native"],
                      "points": {k: v["groups"]["opponent"] for k, v in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
