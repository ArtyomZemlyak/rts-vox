"""Label orders rejected by the RTS opening selector and test equal-budget alternatives."""

import json
import os
import sys
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
staged = import_module("score-meta-directional-staged-v1")
direction, paired, sparse = staged.direction, staged.paired, staged.sparse
absolute, transfer, horizon = staged.absolute, staged.transfer, staged.horizon
BASELINE, LATE = staged.BASELINE, staged.LATE
OPPONENTS = direction.OPPONENTS
MODES = ("fixed-320", "mean-value", "multi-opponent-value")
OUTPUT = "meta-opening-decision-bottlenecks-index.json"
ASSETS = {**staged.ASSETS, "scorer": Path(__file__).resolve(), "staged_reader": Path(staged.__file__).resolve()}
REPLACE_MARGIN = 0.025


def load(path, source, auxiliary=()):
    archived = {(j["seed"], j["mixed"]): j for j in json.loads(source.read_bytes())["jobs"]}
    extra = {(j["seed"], j["mixed"]): (j, p.parent)
             for p in auxiliary for j in json.loads(p.read_bytes())["jobs"]}
    jobs = []
    for job in json.loads(path.read_bytes())["jobs"]:
        seed, mixed = job["seed"], job["mixed"]
        original = archived[seed, mixed]
        initial = {(case["arena"], state["side"]): state for case in original["cases"] if case["opponent"] == "v18"
                   for state in case["states"]}
        previews = paired.archive(original, "preview", source.parent)
        if (seed, mixed) in extra:
            data, folder = extra[seed, mixed]
            previews.update(paired.archive(data, "flank-preview", folder))
        previews.update(paired.archive(job, "flank-preview", path.parent))
        states = []
        contexts = {(state["arena"], state["side"]): state["context"] for state in job["states"]}
        for state in job["states"]:
            key = state["arena"], state["side"]
            fixed = tuple(initial[key]["pairs"][0])
            expanded = {BASELINE, *fixed, *(a for i in state["fixed"][:2] for a in state["pairs"][i])}
            traces = {a: json.loads(previews[(*key, a)]["phase_trace"]) for a in expanded}
            best, work = horizon.choose(traces[BASELINE], fixed, traces, LATE)
            assert (best, work) == (state["old_actions"][1], state["old_work"][1])
            assert all(state["geometry"][str(a)][0] for a in expanded)
            known = {opp: dict(zip(state["old_actions"], state["old_outcomes"][opp], strict=True)) for opp in OPPONENTS}
            for opp, truth in state["outcomes"].items():
                for choice, result in zip(state["choices"], truth, strict=True):
                    if choice is not None:
                        assert known[opp].setdefault(choice[0], result) == result
            states.append(dict(key=key, family=state["family"], deployment=state["deployment"],
                               seed=seed, mixed=mixed, roster=absolute.ROSTERS[mixed],
                               fixed=(BASELINE, *fixed), expanded=sorted(expanded),
                               incumbent=best, work=work, traces=traces, known=known, original=state,
                               opponent_contexts=contexts))
        jobs.append(states)
    return jobs


def balanced_sample(groups):
    strata = defaultdict(list)
    for group in groups:
        for row in group:
            strata[row["seed"], row["family"], row["deployment"]].append(row)
    by_job = defaultdict(list)
    families = {family: i for i, family in enumerate(sorted({key[1] for key in strata}))}
    for (seed, family, deployment), options in sorted(strata.items()):
        assert len(options) == 4
        ordered = sorted(options, key=lambda row: (row["mixed"], row["key"][1]))
        pick = ordered[(seed + families[family] + 2 * (deployment == "approach")) % len(ordered)]
        by_job[seed, pick["mixed"]].append(pick)
    return list(by_job.values())


def complete(rows, paths):
    seed, mixed = rows[0]["seed"], rows[0]["mixed"]
    contexts = rows[0]["opponent_contexts"]
    tables = []
    counted = Counter()
    for opponent in OPPONENTS:
        requests = defaultdict(set)
        for row in rows:
            key, known = row["key"], row["known"][opponent]
            other = key[0], "Allied" if key[1] == "Enemy" else "Enemy"
            for a in row["expanded"]:
                if a in known:
                    counted[f"{opponent}/archived"] += 1
                elif opponent == "v18" and (exact := horizon.extension.resolved(row["traces"][a][LATE])) is not None:
                    known[a] = exact
                    counted[f"{opponent}/resolved"] += 1
                elif opponent == OPPONENTS[-1] and contexts[other][10] < paired.fresh.PRESSURE_DISTANCE:
                    known[a] = row["known"]["salvo"][a]
                    counted[f"{opponent}/same-policy"] += 1
                else:
                    requests[key].add(a)
                    counted[f"{opponent}/simulated"] += 1
        if not requests:
            continue
        name = f"decision-bottlenecks-{opponent}"
        plan = sparse.plan(Path(f"{name}-{seed}-{absolute.ROSTERS[mixed]}.tsv"), requests)
        measured, info = sparse.execute(seed, mixed, paths, name,
                                        ("--meta-combined-orders", *direction.STUDY.flags, "--meta-action-table",
                                         f"--meta-order-plan={plan}", "--meta-order-plan-partial"), opponent,
                                        worker=direction.STUDY.worker, action_count=direction.STUDY.action_count)
        assert measured.keys() == {(*key, a) for key, actions in requests.items() for a in actions}
        for row in rows:
            key = row["key"]
            for a in requests.get(key, ()):
                record = measured[(*key, a)]
                assert json.loads(record["features"]) == contexts[key]
                result = int(record["win"])
                assert result in (-1, 0, 1)
                row["known"][opponent][a] = result
        tables.extend((info, dict(table=plan.name, sha256=transfer.digest(plan))))
    for row in rows:
        row["points"] = {a: np.asarray([(row["known"][opp][a] + 1) / 2 for opp in OPPONENTS])
                         for a in row["expanded"]}
    print(json.dumps(dict(seed=seed, mixed=mixed, rows=len(rows), coverage=counted,
                          cpu_seconds=sum(t.get("cpu_seconds", 0) for t in tables))), flush=True)
    return tables, counted


def vectors(row):
    context = np.asarray(row["original"]["context"]) / 127
    traces, descriptors = row["traces"], row["original"]["geometry"]
    scale = horizon.pairwise.CANDIDATE_SCALES
    roots = traces[BASELINE][:LATE + 1]

    def describe(a):
        geometry = np.clip(np.asarray(descriptors[str(a)]) / scale, 0, 1)
        frames = [staged.phases.observation(r, t) for r, t in zip(roots, traces[a][:LATE + 1], strict=True)]
        return np.concatenate(([a == BASELINE], geometry, *frames))

    incumbent = describe(row["incumbent"])
    return {a: np.concatenate(([1], context, incumbent, describe(a) - incumbent))
            for a in row["fixed"] if a != row["incumbent"]}


def fit(rows):
    seeds = [r["seed"] for r in rows]
    samples = [(i, vector, r["points"][a] - r["points"][r["incumbent"]], 1 / len(r["features"]))
               for i, r in enumerate(rows) for a, vector in r["features"].items()]
    owners, x, delta, mass = map(np.asarray, zip(*samples, strict=True))
    folds = ["full", *sorted(set(seeds))]
    selected = np.asarray([[key != seed for seed in seeds] for key in folds])
    mask = selected[:, owners] * mass
    penalty = np.eye(x.shape[1]) * 4
    penalty[0, 0] = 2
    solver = absolute.actor.fit.model.forecast.shortlist
    weights, timing = solver.fit([(x, mask, target, penalty) for target in delta.T], True)
    return dict(zip(folds, zip(*weights, strict=True), strict=True)), dict(timing, examples=len(samples))


def select(row, weights):
    incumbent = row["incumbent"]
    predictions = {a: np.clip(weights @ x / absolute.VALUE_SCALE, -1, 1) for a, x in row["features"].items()}
    criteria = (np.mean, lambda x: (x.mean() + x.min()) / 2)
    chosen = [incumbent]
    for criterion in criteria:
        ranked = {a: float(criterion(values)) for a, values in predictions.items()}
        a = min(ranked, key=lambda a: (-ranked[a], a), default=incumbent)
        chosen.append(a if ranked.get(a, 0) >= REPLACE_MARGIN else incumbent)
    return chosen


def ceilings(rows):
    sums = Counter()
    for row in rows:
        points = row["points"]
        current = points[row["incumbent"]]
        fixed = np.stack([points[a] for a in row["fixed"]])
        expanded = np.stack([points[a] for a in row["expanded"]])
        deltas = expanded - current
        sums.update(dict(incumbent=current.mean(), fixed_oracle=fixed.mean(axis=1).max(),
                         expanded_oracle=expanded.mean(axis=1).max(), per_opponent_oracle=expanded.max(axis=0).mean(),
                         conflicting_starts=int(np.any((deltas.max(axis=1) > 0) & (deltas.min(axis=1) < 0))),
                         improved_fixed_starts=int(fixed.mean(axis=1).max() > current.mean() + 1e-12),
                         improved_outside_fixed_starts=int(expanded.mean(axis=1).max() > fixed.mean(axis=1).max() + 1e-12)))
    scores = {k: float(sums[k] / len(rows)) for k in ("incumbent", "fixed_oracle", "expanded_oracle", "per_opponent_oracle")}
    return dict(starts=len(rows), **scores, **{k: int(v) for k, v in sums.items() if k.endswith("_starts")})


def report(rows, weights, fold):
    cases, changes = [], Counter()
    for row in rows:
        picks = select(row, np.asarray(weights[fold(row)]))
        for mode, a in zip(MODES, picks, strict=True):
            changes[mode] += a != row["incumbent"]
        for i, opp in enumerate(OPPONENTS):
            outcomes = [int(2 * row["points"][a][i] - 1) for a in picks]
            cases.append(dict(seed=row["seed"], family=row["family"], deployment=row["deployment"], opponent=opp,
                              roster=row["roster"], states=[dict(outcomes=outcomes)]))
    groups = {name: {key: absolute.points(group, MODES) for key, group in absolute.audit.grouped(cases, fields).items()}
              for name, fields in (("opponent", ("opponent",)), ("family", ("family",)),
                                   ("deployment", ("deployment",)), ("roster", ("roster",)))}
    comparisons = {key: {mode: absolute.audit.paired(group, mode, MODES[0], MODES) for mode in MODES[1:]}
                   for key, group in [("pooled", cases), *absolute.audit.grouped(cases, ("opponent",)).items()]}
    limits = {"pooled": ceilings(rows)}
    for field in ("family", "deployment", "roster"):
        limits[field] = {k: ceilings(group) for k, group in absolute.audit.grouped(rows, (field,)).items()}
    return dict(groups=groups, comparison=comparisons, forecast_ticks=sum(r["work"] for r in rows),
                changed_orders=dict(changes), ceilings=limits)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen opening decision corpus differs from the request")
    train_groups = balanced_sample(load(staged.SOURCE, direction.TRAIN_ARCHIVE, direction.AUXILIARY))
    held_groups = balanced_sample(load(staged.HELD, direction.HELD_ARCHIVE))
    paths = paired.create_controls(direction.STUDY.action_count)
    with ThreadPoolExecutor(max_workers=2) as pool:
        collected = list(pool.map(lambda group: complete(group, paths), [*train_groups, *held_groups]))
    train, held = ([row for group in groups for row in group] for groups in (train_groups, held_groups))
    assert len(train) == len(held) == 60
    assert {row["seed"] for row in train} == set(direction.TRAIN)
    assert {row["seed"] for row in held} == set(direction.HOLDOUT)
    for row in [*train, *held]:
        row["features"] = vectors(row)
    weights, timing = fit(train)
    training = report(train, weights, lambda row: row["seed"])
    result = report(held, weights, lambda _: "full")
    counts = Counter()
    for _, counted in collected:
        counts.update(counted)
    tables = [t for files, _ in collected for t in files]
    index = dict(assets=frozen, training=training, transfer=result, timing=timing, weights=weights["full"],
                 coverage=dict(counts), tables=tables, cpu_seconds=sum(t.get("cpu_seconds", 0) for t in tables))
    Path(OUTPUT).write_text(json.dumps(index, indent=2) + "\n", encoding="utf-8")
    objective = result["comparison"]["pooled"][MODES[-1]]["delta_points"]
    print(json.dumps(dict(objective=objective, ceilings=result["ceilings"]["pooled"],
                          comparison=result["comparison"]["pooled"], timing=timing, coverage=counts)), flush=True)


if __name__ == "__main__":
    main()
