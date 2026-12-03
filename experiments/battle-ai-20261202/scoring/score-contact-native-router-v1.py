"""Learn which native RTS shortlist to forecast from pre-forecast observations."""

import csv
import json
import os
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
slate = import_module("score-contact-slate-transfer-v1")
ops = slate.slate.swap
contact = slate.contact
audit = import_module("score-contact-forecast-transfer-summary-v1")
LAB = contact.LAB
SOURCES = {
    "paired": LAB / "runs/rts-vox-contact-paired-slot-v1/nodes/node_0/forecast-paired-slot-index.json",
    "direct-pair": LAB / "runs/rts-vox-contact-expected-slot-v1/nodes/node_0/forecast-expected-slot-index.json",
    "fixed-swap": LAB / "runs/rts-vox-fixed-swap-native-v1/nodes/node_0/contact-fixed-swap-transfer-index.json",
    "whole-slate": LAB / "runs/rts-vox-slate-native-v1/nodes/node_0/contact-slate-transfer-index.json",
}
ASSETS = {"worker": slate.WORKER, "stock": contact.MODEL, "prior": slate.PRIOR,
          "scorer": Path(__file__).resolve(), "audit": Path(audit.__file__).resolve(), **SOURCES}
CONTROLS = ("fixed-three", "ordinary-three")
MODELS = ("summary-router", "feature-router")


def load_cases():
    cases = []
    seen = set()
    for cohort, path in SOURCES.items():
        report = json.loads(path.read_bytes())
        modes = tuple(report["policies"])
        assert report["states"] == 2 * len(report["cases"]) == 80
        audit.normalize(report["cases"], modes)
        seeds = {row["seed"] for row in report["cases"]}
        if seen & seeds:
            raise ValueError(f"Native router source {cohort} repeats a map start")
        seen.update(seeds)
        arms = tuple(modes.index(name) for name in CONTROLS)
        cases.extend((cohort, case, arms) for case in report["cases"])
    return cases


def read_observation(path, arena):
    observed = {"Allied": {}, "Enemy": {}}
    ticks = {}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            side = row["side"]
            command = tuple(json.loads(row["action"]))
            tick = int(row["tick"])
            static = json.loads(row["features"])
            context = json.loads(row["context"])
            assert side in observed and row["arena"] == arena and command not in observed[side]
            assert len(command) == 3 and (command == contact.BASE or command[0] in range(3))
            assert len(static) == ops.forecast.phase.FEATURE_COUNT
            assert len(static) + len(context) == ops.forecast.phase.CONTEXT_FEATURE_COUNT
            assert all(type(value) is int and abs(value) <= ops.SCALE for value in (*static, *context))
            assert ticks.setdefault(side, tick) == tick
            observed[side][command] = (ops.forecast.interactions.expand(static + context),)
    if set(ticks) != set(observed) or any(contact.BASE not in rows for rows in observed.values()):
        raise ValueError(f"Pre-forecast observation is incomplete in {path}")
    return ticks, observed


def encode(plans, fixed, ordinary, tick, prior):
    scale = ops.SCALE

    def frame(slate):
        ranks = [sum(a * b for a, b in zip(plans[action][0], prior, strict=True)) for action in slate]
        kinds = [sum(action[0] == kind for action in slate) for kind in range(3)]
        return ranks, kinds

    old, old_kinds = frame(fixed)
    new, new_kinds = frame(ordinary)
    unit = len(fixed) * ops.forecast.phase.WEIGHT_SCALE
    change = round(max(-scale, min(scale, (sum(new) - sum(old)) / max(1, unit))))
    common = len(set(fixed) & set(ordinary))
    summary = [scale, scale * common, scale * len(plans), min(max(tick, 0), 400) * scale // 400,
               change, *(scale * (after - before) for after, before in zip(new_kinds, old_kinds, strict=True))]
    difference = [0] * ops.WIDTH
    for commands, sign in ((ordinary, 1), (fixed, -1)):
        for action in commands:
            for i, value in enumerate(plans[action][0]):
                difference[i] += sign * value
    return summary, [*summary, *difference]


def observe(job, prior):
    cohort, case, arms = job
    family, seed, deployment, opponent = ops.paired.case_key(case)
    prefix = "approach" if deployment == "approach" else "generated"
    name = f"router-{family}-{seed}-{opponent}"
    raw = Path(f"{name}.tsv")
    command = [str(ASSETS["worker"]), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--expanded-menu", "--preview-ticks=1", "--contact-context"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, elapsed = contact.run_worker(command, name)
    ticks, observed = read_observation(raw, f"{prefix}_{family}_{seed}_00")
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, observed.values()))}"
    rows = []
    for state in case["states"]:
        side = state["side"]
        if ticks[side] != state["tick"]:
            raise ValueError(f"Deadline differs from the native match in {name}/{side}")
        candidates = {action: values for action, values in observed[side].items() if action != contact.BASE}
        fixed = ops.forecast.cascade.fixed_rank(candidates, 3)
        ordinary = ops.forecast.cascade.ml_rank(candidates, prior, 3)
        for i, shortlist in zip(arms, (fixed, ordinary), strict=True):
            assert int(state["work"][i][4]) == len(shortlist)
            assert state["actions"][i] in (contact.BASE, *shortlist), (name, side, i, state)
        points = [(state["outcomes"][i] + 1) / 2 for i in arms]
        if set(fixed) == set(ordinary) and points[0] != points[1]:
            raise ValueError(f"Different outcomes from the same slate in {name}/{side}")
        rows.append(dict(cohort=cohort, family=family, seed=seed, deployment=deployment, opponent=opponent, side=side,
                         tick=ticks[side], inputs=encode(candidates, fixed, ordinary, ticks[side], prior), points=points,
                         work=[sum(state["work"][i][:3]) for i in arms], observed=len(candidates)))
    raw_hash = ops.paired.digest(raw)
    print(f"Completed {name} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(rows=rows, cpu_seconds=elapsed, observation=raw.name, sha256=raw_hash)


def train(rows):
    folds = {"full": np.ones(len(rows), dtype=bool)}
    for field in ("cohort", "family", "deployment", "opponent"):
        groups = np.asarray([row[field] for row in rows])
        folds.update({f"{field}/{group}": groups != group for group in sorted(set(groups))})
    groups = np.asarray([row["seed"] % 4 for row in rows])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    target = np.asarray([row["points"][1] - row["points"][0] for row in rows])
    weights = np.stack(list(folds.values()))
    batches = []
    for variant in range(len(MODELS)):
        x = np.asarray([row["inputs"][variant] for row in rows]) / ops.SCALE
        penalty = np.diag([4] * len(rows[0]["inputs"][0]) + [20] * (x.shape[1] - len(rows[0]["inputs"][0])))
        batches.append((x, weights, target, penalty))
    models, timing = ops.forecast.shortlist.fit(batches, True)
    predictions = {}
    for i, (fold, mask) in enumerate(folds.items()):
        split, _, label = fold.partition("/")
        if not label:
            continue
        for row, seen in zip(rows, mask, strict=True):
            if seen:
                continue
            selected = {
                name: int(sum(a * b for a, b in zip(values, model[i], strict=True)) > 0)
                for name, values, model in zip(MODELS, row["inputs"], models, strict=True)
            }
            predictions.setdefault(split, []).append(dict(**row, selected=selected))
    return predictions, {name: weights[0] for name, weights in zip(MODELS, models, strict=True)}, timing


def summarize(rows):
    policies = {name: {"points": mean(row["points"][i] for row in rows), "forecast_ticks": sum(row["work"][i] for row in rows)}
                for i, name in enumerate(CONTROLS)}
    for model in MODELS:
        policies[model] = dict(points=mean(row["points"][row["selected"][model]] for row in rows),
                               forecast_ticks=sum(row["work"][row["selected"][model]] for row in rows),
                               selected_ordinary=sum(row["selected"][model] for row in rows))
    return dict(games=len(rows), map_starts=len({row["seed"] for row in rows}), policies=policies,
                oracle=mean(max(row["points"]) for row in rows), differing=sum(row["points"][0] != row["points"][1] for row in rows))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: ops.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Native strategy router inputs differ from the frozen request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    with ThreadPoolExecutor(max_workers=2) as pool:
        observations = list(pool.map(lambda job: observe(job, prior), load_cases()))
    rows = [row for observed in observations for row in observed["rows"]]
    predictions, weights, timing = train(rows)
    reports = {}
    for split, held in predictions.items():
        strata = {field: {label: summarize([row for row in held if row[field] == label])
                          for label in sorted({row[field] for row in held})}
                  for field in ("cohort", "family", "deployment", "opponent")}
        reports[split] = dict(**summarize(held), strata=strata)
    cpu_seconds = sum(result["cpu_seconds"] for result in observations)
    output = dict(assets=frozen, reports=reports, weights=weights, observations=observations,
                  observation_cpu_seconds=cpu_seconds, timing=timing)
    Path("contact-native-router-index.json").write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"router_points": reports["cohort"]["policies"]["feature-router"]["points"],
                      "observation_cpu_seconds": cpu_seconds,
                      "reports": {split: row["policies"] for split, row in reports.items()}}), flush=True)


if __name__ == "__main__":
    main()
