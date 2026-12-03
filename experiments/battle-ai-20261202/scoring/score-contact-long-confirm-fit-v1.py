"""Fit the choice to spend more simulation time on a late order."""

import json
import os
import sys
from collections import Counter
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
labels = import_module("score-contact-long-confirm-labels-v1")
paired, BASE = labels.paired, labels.BASE
forecast = labels.repair.forecast
SCALE, WEIGHT_SCALE = forecast.phase.FEATURE_SCALE, forecast.phase.WEIGHT_SCALE
LIMITS = (4, 4, 4, 4, 80, 80, 8, 8, 8, 8, 1024, 1024, 8, 8)
KINDS = (0, 1, 2, 4)
MARGIN_UNITS = 400
SOURCE = labels.LAB / "runs/rts-vox-long-confirm-labels-v1/nodes/node_0" / labels.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "replay": Path(labels.__file__).resolve(),
          "solver": Path(forecast.shortlist.__file__).resolve()}
OUTPUT = "contact-long-confirm-fit-index.json"


def observation(row):
    values = (*row["trace"][1][3:5], *row["exchange"][1])
    return [min(value, limit) * SCALE // limit for value, limit in zip(values, LIMITS, strict=True)]


def load():
    cases = json.loads(SOURCE.read_bytes())["cases"]
    for case in cases:
        path = SOURCE.parent / case["table"]
        if paired.digest(path) != case["sha256"]:
            raise ValueError(f"Native late forecast digest differs in {path}")
        table = labels.read(path)
        for item in case["states"]:
            if not item["eligible"]:
                continue
            action = tuple(item["action"])
            base, branch = (table[item["side"]][a] for a in (BASE, action))
            confirmed = branch["win"] if labels.trial_choice(base["trace"][3], branch["trace"][3]) else base["win"]
            assert (item["base"], item["old"], item["confirmed"]) == (base["win"], branch["win"], confirmed)
            x = [SCALE, *(SCALE * (action[0] == k) for k in KINDS), *observation(base), *observation(branch)]
            yield dict(seed=case["seed"], cohort=case["cohort"], family=case["family"], opponent=case["opponent"],
                       side=item["side"], action=action, inputs=x, old=branch["win"], confirmed=confirmed)


def fit(rows):
    seeds = np.asarray([row["seed"] for row in rows])
    cohort = np.asarray([row["cohort"] for row in rows])
    families = np.asarray([row["family"] for row in rows])
    folds = {"full": np.ones(len(rows), dtype=bool),
             **{f"seed/{i}": seeds % 4 != i for i in sorted(set(seeds % 4))},
             **{f"cohort/{name}": cohort != name for name in sorted(set(cohort))},
             **{f"family/{name}": families != name for name in sorted(set(families))}}
    counts = Counter(seeds)
    sample_mass = np.asarray([1 / counts[seed] for seed in seeds])
    weights = np.asarray(list(folds.values())) * sample_mass
    inputs = np.asarray([row["inputs"] for row in rows], dtype=float) / SCALE
    deltas = np.asarray([(row["confirmed"] - row["old"]) / 2 for row in rows])
    penalty = np.diag([2] * 5 + [4] * (inputs.shape[1] - 5))
    gain, harm = np.maximum(0, deltas), np.maximum(0, -deltas)
    banks, timing = forecast.shortlist.fit([(inputs, weights, target, penalty) for target in (gain, harm)], True)
    return dict(zip(folds, zip(*banks, strict=True), strict=True)), dict(timing, examples=len(rows), map_starts=len(counts),
                                                                       positive=int(np.count_nonzero(gain)),
                                                                       negative=int(np.count_nonzero(harm)))


def decision(row, weights):
    benefit, harm = (sum(x * w for x, w in zip(row["inputs"], head, strict=True)) for head in weights)
    return 2 * max(0, benefit) - 3 * max(0, harm) >= 2 * MARGIN_UNITS * SCALE


def report(rows, active):
    predicted = [row["confirmed"] if confirm else row["old"] for row, confirm in zip(rows, active, strict=True)]
    return dict(games=len(rows), confirmations=sum(active), nominal_extra_ticks=320 * sum(active),
                points={"original": mean((row["old"] + 1) / 2 for row in rows),
                        "every": mean((row["confirmed"] + 1) / 2 for row in rows),
                        "learned": mean((outcome + 1) / 2 for outcome in predicted)},
                improved=sum(after > row["old"] for row, after in zip(rows, predicted, strict=True)),
                harmed=sum(after < row["old"] for row, after in zip(rows, predicted, strict=True)))


def split_key(row, group):
    value = row["seed"] % 4 if group == "seed" else row[group]
    return f"{group}/{value}"


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late forecast fit assets differ from the request")
    rows = list(load())
    fitted, timing = fit(rows)
    reports = {group: report(rows, [decision(row, fitted[split_key(row, group)]) for row in rows])
               for group in ("seed", "cohort", "family")}
    output = dict(assets=frozen, margin=MARGIN_UNITS / WEIGHT_SCALE, harm_cost=1.5, timing=timing,
                  weights=fitted["full"], reports=reports)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["seed"]["points"]["learned"], "reports": reports, "timing": timing}), flush=True)


if __name__ == "__main__":
    main()
