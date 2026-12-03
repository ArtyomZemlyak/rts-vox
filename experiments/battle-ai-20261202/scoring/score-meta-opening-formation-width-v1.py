"""Keep both fixed RTS candidates while previewing one extra formation."""

import json
import os
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
formation = import_module("score-meta-opening-formations-v1")
sparse, transfer, absolute = formation.sparse, formation.transfer, formation.absolute
ROOT, GATE, CONTROL, OPPONENTS = formation.ROOT, formation.GATE, formation.CONTROL, formation.OPPONENTS
EARLY, CONFIRM = 1, formation.CONFIRM
MODES = ("fixed-320", CONTROL, "wide-fixed", "wide-learned", "wide-oracle")
ASSETS = {**formation.ASSETS, "scorer": Path(__file__).resolve(), "formation_reader": formation.ASSETS["scorer"],
          "formation_labels": formation.LABELS}
OUTPUT = "meta-opening-formation-width-index.json"
MARGIN = 0.02


def load():
    groups, terminal = formation.sources()
    labels = json.loads(formation.LABELS.read_bytes())
    assert labels["assets"] == {k: transfer.digest(p) for k, p in formation.ASSETS.items()}
    records = {(r["seed"], r["roster"], *r["key"]): r for job in labels["jobs"] for r in job["rows"]}
    new = {}
    for job in labels["jobs"]:
        seed, roster = job["rows"][0]["seed"], job["rows"][0]["roster"]
        for info in job["tables"]:
            file = formation.LABELS.parent / info["table"]
            assert transfer.digest(file) == info["sha256"]
            if "rows" in info and info["table"].endswith("-formation-preview.tsv"):
                new.update({(seed, roster, *k): v for k, v in sparse.load_rows(file).items()})
    for group in groups:
        for row in group:
            major = row["seed"], row["roster"], *row["key"]
            prior = records[major]
            row["previous"] = prior
            for name, a in prior["actions"].items():
                for i, opponent in enumerate(OPPONENTS):
                    assert row["known"][opponent].setdefault(a, prior["outcomes"][name][i]) == prior["outcomes"][name][i]
            if not prior["slates"]:
                row["competing"] = {}
                continue
            # Use the same geometry rule as the two-candidate study, but keep both old slots.
            prior["features"] = formation.inputs(prior)
            zeros = np.zeros(len(next(iter(prior["features"].values()))))
            choice = formation.pick(prior, zeros)[-3]
            new_action = prior["slates"][choice][0]
            raw = new[(*major, new_action)]
            assert json.loads(raw["features"]) == row["original"]["context"]
            row["traces"][new_action] = json.loads(raw["phase_trace"])
            candidate_kind = choice.split("/")[0]
            assert row["known"]["v18"].setdefault(new_action, prior["raw_v18"][candidate_kind]) == prior["raw_v18"][candidate_kind]
            candidates = (*row["fixed"][1:], new_action)
            row["wide_candidate"] = candidate_kind
            row["competing"] = decisions(row, candidates)
    return groups, terminal


def decisions(row, candidates):
    traces = row["traces"]
    root = {"trace": traces[ROOT]}
    ordered = sorted(candidates, key=lambda a: (-(GATE.resolved(traces[a][EARLY]) == 1),
                                                -GATE.margin(root, {"trace": traces[a]}, EARLY), a))
    result = {}
    for a in ordered:
        work = traces[ROOT][CONFIRM][0] + traces[a][CONFIRM][0] + sum(t[EARLY][0] for b, t in traces.items() if b in candidates and b != a)
        assert 0 <= work <= 960
        result[a] = (formation.long.select(traces, [a], CONFIRM), work)
    return result


def complete(group, paths, terminal):
    seed, mixed, roster = (group[0][key] for key in ("seed", "mixed", "roster"))
    counts, tables = Counter(), []
    for i, opponent in enumerate(OPPONENTS):
        requests = {}
        archived = terminal.get(f"sparse-opening-{seed}-{roster}-decision-bottlenecks-{opponent}.tsv", {})
        for row in group:
            key, known = row["key"], row["known"][opponent]
            other = key[0], "Allied" if key[1] == "Enemy" else "Enemy"
            for a in sorted({a for a, _ in row["competing"].values()}):
                if a in known:
                    counts[f"{opponent}/prior"] += 1
                elif (old := archived.get((*key, a))) is not None:
                    assert json.loads(old["features"]) == row["original"]["context"]
                    known[a] = int(old["win"])
                    counts[f"{opponent}/prior"] += 1
                elif i == 0 and (exact := GATE.resolved(row["traces"][a][CONFIRM])) is not None:
                    known[a] = exact
                    counts[f"{opponent}/resolved"] += 1
                elif opponent == OPPONENTS[-1] and row["opponent_contexts"][other][10] < formation.paired.fresh.PRESSURE_DISTANCE:
                    known[a] = row["known"]["salvo"][a]
                    counts[f"{opponent}/same-policy"] += 1
                else:
                    requests.setdefault(key, []).append(a)
                    counts[f"{opponent}/simulated"] += 1
        if not requests:
            continue
        name = f"formation-width-{opponent}"
        plan = sparse.plan(Path(f"{name}-{seed}-{roster}.tsv"), requests)
        measured, info = sparse.execute(seed, mixed, paths, name,
                                        ("--meta-combined-orders", *formation.FLAGS, "--meta-action-table",
                                         "--meta-order-plan-partial", f"--meta-order-plan={plan}"),
                                        opponent, worker=formation.WORKER, action_count=formation.COUNT)
        assert measured.keys() == {(*key, a) for key, actions in requests.items() for a in actions}
        tables.extend((dict(table=plan.name, sha256=transfer.digest(plan)), info))
        for row in group:
            for a in requests.get(row["key"], ()):
                raw = measured[*row["key"], a]
                assert json.loads(raw["features"]) == row["original"]["context"]
                row["known"][opponent][a] = int(raw["win"])
    for row in group:
        choices = row["competing"]
        row["width_points"] = {a: [row["known"][opp][selected] for opp in OPPONENTS] for a, (selected, _) in choices.items()}
    return tables, counts


def inputs(row):
    if not row["competing"]:
        return {}
    fixed = next(iter(row["competing"]))
    traces, prior = row["traces"], row["previous"]
    context = np.asarray(prior["context"])[[8, 9, 10, 18, 19, 20, 21]] / 127
    scale = formation.router.actors.horizon.pairwise.CANDIDATE_SCALES

    def describe(a):
        geometry = np.clip(np.asarray(prior["geometry"][str(a)]) / scale, 0, 1)
        r40, r80 = traces[ROOT][:2]
        a40, a80 = traces[a][:2]
        phase = formation.baseline.staged.phases.observation
        early = np.asarray(phase(r80, a80))
        delta = early - phase(r40, a40)
        kind = np.asarray([a == prior["candidates"].get(name, -1) for name in formation.NAMES], dtype=float)
        return np.concatenate((kind, geometry, early, delta))

    reference = describe(fixed)
    return {a: np.concatenate(([1], context, reference, describe(a) - reference))
            for a in row["competing"] if a != fixed}


def fit(rows):
    examples = []
    for i, row in enumerate(rows):
        if not row["competing"]:
            continue
        reference = row["width_points"][next(iter(row["competing"]))]
        for a, vector in row["features"].items():
            target = (sum(row["width_points"][a]) - sum(reference)) / 6
            examples.append((i, vector, target, 1 / len(row["features"])))
    owners, x, target, mass = map(np.asarray, zip(*examples, strict=True))
    folds = ["full", *formation.direction.TRAIN]
    weights = np.asarray([[f != r["seed"] for r in rows] for f in folds])[:, owners] * mass
    penalty = np.eye(x.shape[1]) * 6
    penalty[0, 0] = 4
    solver = absolute.actor.fit.model.forecast.shortlist
    solved, timing = solver.fit([(x, weights, target, penalty)], True)
    return dict(zip(folds, solved[0], strict=True)), dict(timing, examples=len(examples))


def report(rows, chooser):
    cases, totals, decisions_count = [], Counter(), Counter()
    for row in rows:
        choices = row["competing"]
        prior = row["previous"]
        work = dict(prior["forecast_ticks"])
        outcomes = dict(prior["outcomes"])
        chosen = [CONTROL] * 3
        if choices:
            fixed = next(iter(choices))
            weights = np.asarray(chooser(row))
            scores = {a: float(vector @ weights / absolute.VALUE_SCALE) for a, vector in row["features"].items()}
            best = min(scores, key=lambda a: (-scores[a], a), default=fixed)
            model = best if scores.get(best, 0) >= MARGIN else fixed
            oracle = max(choices, key=lambda a: (sum(row["width_points"][a]), a == fixed))
            chosen = [fixed, model, oracle]
            outcomes.update(row["width_points"])
            work.update({a: n for a, (_, n) in choices.items()})
            latest = next(a for a in choices if a not in row["fixed"])
            decisions_count["new-offered"] += 1
            decisions_count["learned-changed-finalist"] += model != fixed
            for mode, a in zip(MODES[2:], chosen, strict=True):
                decisions_count[f"{mode}/extend-new"] += a == latest
                decisions_count[f"{mode}/choose-new"] += choices[a][0] == latest
        decision = ["fixed-320", CONTROL, *chosen]
        for mode, a in zip(MODES, decision, strict=True):
            totals[mode] += work[a]
        for i, opponent in enumerate(OPPONENTS):
            cases.append(dict(seed=row["seed"], family=row["family"], opponent=opponent,
                              states=[dict(outcomes=[outcomes[a][i] for a in decision])]))
    groups = {field: {key: absolute.points(group, MODES) for key, group in absolute.audit.grouped(cases, (field,)).items()}
              for field in ("family", "opponent")}
    comparisons = {key: {control: absolute.audit.paired(group, "wide-learned", control, MODES)
                         for control in MODES[:3]}
                   for key, group in [("pooled", cases), *absolute.audit.grouped(cases, ("family",)).items()]}
    return dict(groups=groups, comparison=comparisons, forecast_ticks=dict(totals), chosen=dict(decisions_count),
                points=absolute.points(cases, MODES))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen wide forecast inputs differ from the request")
    groups, terminal = load()
    controls = formation.paired.create_controls(formation.COUNT)
    with ThreadPoolExecutor(max_workers=3) as pool:
        collected = list(pool.map(lambda group: complete(group, controls, terminal), groups))
    samples = [r for group in groups for r in group]
    training = [r for r in samples if r["seed"] in formation.direction.TRAIN]
    held = [r for r in samples if r["seed"] in formation.direction.HOLDOUT]
    assert len(training) == len(held) == 60
    for row in samples:
        row["features"] = inputs(row)
    weights, timing = fit(training)
    result = report(held, lambda row: weights["full"])
    tables = [t for files, _ in collected for t in files]
    coverage = Counter()
    for _, counts in collected:
        coverage.update(counts)
    cpu = sum(t.get("cpu_seconds", 0) for t in tables)
    output = dict(assets=frozen, training=report(training, lambda row: weights[row["seed"]]),
                  transfer=result, timing=timing, weights=weights["full"], tables=tables, coverage=dict(coverage), cpu_seconds=cpu)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=result["comparison"]["pooled"][CONTROL]["delta_points"],
                          matches=result["comparison"]["pooled"], points=result["points"], timing=timing)), flush=True)


if __name__ == "__main__":
    main()
