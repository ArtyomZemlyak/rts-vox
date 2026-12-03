"""Test a same-budget forecast that extends one of three RTS opening branches."""

import json
import os
import sys
from collections import Counter, defaultdict
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
direction = import_module("score-meta-directional-flanks-v1")
phases = import_module("score-contact-followup-horizon-fit-v1")
paired, release, transfer, absolute = direction.paired, direction.release, direction.transfer, direction.absolute
sparse = release.sparse
horizon = sparse.fresh.horizon
EARLY, LATE = (horizon.HORIZONS.index(ticks) for ticks in (160, 320))
BASELINE = release.combined.BASELINE
SOURCE = direction.SOURCE
HELD = direction.LAB / "runs/rts-vox-meta-directions-transfer-v1/nodes/node_0" / direction.OUTPUT["transfer"]
ASSETS = {**direction.assets("fit"), "scorer": Path(__file__).resolve(), "directions": direction.ASSETS["scorer"],
          "held_directions": HELD, "stage_features": Path(phases.__file__).resolve()}
OUTPUT = "meta-directional-staged-index.json"
MODES = ("fixed-320", "left-loaded", "heuristic-160", "learned-160")


def load(path, archive_path, sources=()):
    jobs = json.loads(path.read_bytes())["jobs"]
    archived = {(j["seed"], j["mixed"]): j for j in json.loads(archive_path.read_bytes())["jobs"]}
    auxiliary = {(j["seed"], j["mixed"]): (j, p.parent) for p in sources for j in json.loads(p.read_bytes())["jobs"]}
    rows = []
    for job in jobs:
        seed, mixed = job["seed"], job["mixed"]
        before = paired.archive(archived[seed, mixed], "preview", archive_path.parent)
        if (seed, mixed) in auxiliary:
            old, directory = auxiliary[seed, mixed]
            before.update(paired.archive(old, "flank-preview", directory))
        before.update(paired.archive(job, "flank-preview", path.parent))
        for state in job["states"]:
            key = state["arena"], state["side"]
            serving = set(a for i in state["fixed"][:2] for a in state["pairs"][i])
            if len(serving) != 3:
                serving = set(state["pairs"][0])
            branches = {a: json.loads(before[(*key, a)]["phase_trace"]) for a in serving | {BASELINE}}
            known = {opp: dict(zip(state["old_actions"], state["old_outcomes"][opp], strict=True)) for opp in direction.OPPONENTS}
            for opp, truth in state["outcomes"].items():
                for ch, result in zip(state["choices"], truth, strict=True):
                    if ch is not None:
                        assert known[opp].setdefault(ch[0], result) == result
            late = {a: horizon.choose(branches[BASELINE], [a], branches, LATE)[0] for a in serving}
            early = horizon.choose(branches[BASELINE], sorted(serving), branches, EARLY)[0]
            vectors = {}
            labels = np.zeros((len(direction.OPPONENTS), direction.STUDY.action_count))
            complete = {}
            for a in serving:
                geometry = np.clip(np.asarray(state["geometry"][str(a)]) / horizon.pairwise.CANDIDATE_SCALES, 0, 1)
                early_trace = [v for i in range(EARLY + 1) for v in phases.observation(branches[BASELINE][i], branches[a][i])]
                vectors[a] = np.concatenate(([1, a in direction.LOADED], np.asarray(state["context"]) / 127,
                                             geometry, early_trace))
                if all(late[a] in known[opp] for opp in direction.OPPONENTS):
                    complete[a] = vectors[a]
                    labels[:, a] = [(known[opp][late[a]] - known[opp][BASELINE]) / 2 for opp in direction.OPPONENTS]
            rows.append(dict(seed=seed, mixed=mixed, arena=key[0], side=key[1], family=state["family"],
                             deployment=state["deployment"], branches=branches, early=early, late=late, vectors=vectors,
                             inputs=complete, delta=labels, known=known, original=state))
    return rows


def nominate(row, weights):
    values = {a: x @ weights / absolute.VALUE_SCALE for a, x in row["vectors"].items()}
    action = max(values, key=lambda a: (values[a], -a), default=BASELINE)
    return action if values.get(action, 0) >= release.fit.MARGIN else BASELINE


def chosen(row, nominal):
    return row["late"].get(nominal, BASELINE)


def work(row, nominal):
    traces = row["branches"]
    ticks = traces[BASELINE][LATE][0] + sum(t[EARLY][0] for a, t in traces.items() if a != BASELINE)
    if nominal != BASELINE:
        ticks += traces[nominal][LATE][0] - traces[nominal][EARLY][0]
    assert ticks <= 960
    return ticks


def fill(rows, nominations, controls):
    groups = defaultdict(list)
    for row, learned in zip(rows, nominations, strict=True):
        groups[row["seed"], row["mixed"]].append((row, learned))
    tables = []
    for (seed, mixed), group in groups.items():
        for opp in direction.OPPONENTS:
            requests = defaultdict(set)
            for row, learned in group:
                key = row["arena"], row["side"]
                for a in {chosen(row, row["early"]), chosen(row, learned)} - row["known"][opp].keys():
                    exact = horizon.extension.resolved(row["branches"][a][LATE]) if opp == "v18" else None
                    if exact is None:
                        requests[key].add(a)
                    else:
                        row["known"][opp][a] = exact
            if not requests:
                continue
            name = f"stage-fill-{opp}"
            plan = sparse.plan(Path(f"{name}-{seed}-{absolute.ROSTERS[mixed]}.tsv"), requests)
            measured, table = sparse.execute(seed, mixed, controls, name,
                                              ("--meta-combined-orders", *direction.STUDY.flags, "--meta-action-table",
                                               f"--meta-order-plan={plan}", "--meta-order-plan-partial"), opp,
                                              worker=release.WORKER, action_count=direction.STUDY.action_count)
            assert measured.keys() == {(*key, a) for key, actions in requests.items() for a in actions}
            for row, _ in group:
                key = row["arena"], row["side"]
                for a in requests.get(key, ()):
                    record = measured[(*key, a)]
                    assert json.loads(record["features"]) == row["original"]["context"]
                    row["known"][opp][a] = int(record["win"])
            tables.extend((table, dict(table=plan.name, sha256=transfer.digest(plan))))
    return tables


def summarize(rows, nominations):
    cases = []
    ticks = Counter()
    picked = Counter()
    for row, model in zip(rows, nominations, strict=True):
        state = row["original"]
        for mode, a in zip(MODES[2:], (row["early"], model), strict=True):
            ticks[mode] += work(row, a)
            picked[f"{mode}/{chosen(row, a)}"] += 1
        ticks["fixed-320"] += state["old_work"][1]
        ticks["left-loaded"] += state["choices"][state["fixed"][0]][1]
        for opp in direction.OPPONENTS:
            outcomes = [state["old_outcomes"][opp][1], state["outcomes"][opp][state["fixed"][0]],
                        row["known"][opp][chosen(row, row["early"])], row["known"][opp][chosen(row, model)]]
            cases.append(dict(seed=row["seed"], family=row["family"], opponent=opp, states=[dict(outcomes=outcomes)]))
    scores = {name: {key: absolute.points(group, MODES)
                     for key, group in absolute.audit.grouped(cases, fields).items()}
              for name, fields in (("opponent", ("opponent",)), ("family", ("opponent", "family")))}
    comparisons = {key: {reference: absolute.audit.paired(group, "learned-160", reference, MODES)
                         for reference in MODES[:-1]}
                   for key, group in [("pooled", cases), *absolute.audit.grouped(cases, ("opponent",)).items()]}
    return dict(scores=scores, comparison=comparisons, forecast_ticks=dict(ticks), selected_actions=dict(picked))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen staged-direction inputs differ from the request")
    train = load(SOURCE, direction.TRAIN_ARCHIVE, direction.AUXILIARY)
    held = load(HELD, direction.HELD_ARCHIVE)
    assert len(train) == len(held) == 240
    assert {row["seed"] for row in train}.isdisjoint(row["seed"] for row in held)
    folds = {"full": [True] * len(train), **{f"seed/{seed}": [row["seed"] != seed for row in train] for seed in direction.TRAIN}}
    weights, timing = direction.fit.fit(train, folds)
    predictions = [nominate(row, weights[f"seed/{row['seed']}"][1]) for row in train]
    held_predictions = [nominate(row, weights["full"][1]) for row in held]
    controls = paired.create_controls(direction.STUDY.action_count)
    tables = [*fill(train, predictions, controls), *fill(held, held_predictions, controls)]
    trained, transfer_summary = summarize(train, predictions), summarize(held, held_predictions)
    incomplete = sum(len(row["vectors"]) - len(row["inputs"]) for row in train)
    output = dict(assets=frozen, modes=MODES, training=trained, transfer=transfer_summary, timing=timing,
                  weights=weights["full"][1], missing_training_candidates=incomplete, tables=tables)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    objective = transfer_summary["comparison"]["pooled"]["fixed-320"]["delta_points"]
    print(json.dumps(dict(objective=objective, points=transfer_summary["scores"]["opponent"],
                          matched=transfer_summary["comparison"]["pooled"], timing=timing)), flush=True)


if __name__ == "__main__":
    main()
