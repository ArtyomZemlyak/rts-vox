"""Test a frozen combined-order selector on fresh RTS maps and a changing opponent."""

import json
import os
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean
from tempfile import TemporaryDirectory

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
held = import_module("score-meta-opening-combined-transfer-v1")
fit, combined, sparse, transfer, absolute = held.fit, held.combined, held.sparse, held.transfer, held.absolute
ASSETS = {**held.ASSETS, "scorer": Path(__file__).resolve(), "held_reader": held.ASSETS["scorer"],
          "fixed_reader": sparse.pair.ASSETS["scorer"]}
SEEDS = tuple(range(20264761, 20264767))
OPPONENTS = (*sparse.OPPONENTS, "salvo-or-pressure")
MODES = ("v18", "fixed-320", "combine-fixed-route", "learned-risk")
PRESSURE = next(action for action, parent in combined.COMBINED.items() if sparse.corpus.ACTIONS[parent] == "pressure")
PRESSURE_DISTANCE = 64
BASELINE = combined.BASELINE
OUTPUT = "meta-opening-combined-fresh-index.json"
PARTIAL_WORKER = sparse.fresh.LAB / "scoring/train_battle_meta_partial_plan_v1.exe"
CHECKPOINT_WORKER = sparse.fresh.LAB / "scoring/train_battle_meta_checkpoints_v1.exe"


def create_controls():
    paths = combined.create_controls()
    stride = sparse.corpus.INPUTS + 1
    weights = [0] * (combined.ACTION_COUNT * stride)
    weights[(sparse.SALVO + 1) * stride - 1] = PRESSURE_DISTANCE - 1
    weights[PRESSURE * stride + 10] = 127
    path = Path("fresh-salvo-or-pressure.tsv")
    path.write_text(",".join(map(str, weights)), encoding="ascii")
    paths[OPPONENTS[-1]] = path
    return paths


def nominees(descriptors, ranks, weights):
    root = {key[:2]: json.loads(row["features"]) for key, row in descriptors.items() if key[-1] == BASELINE}
    result = {}
    for key, context in root.items():
        geometry = {a: np.asarray(json.loads(descriptors[(*key, a)]["candidate_features"]))
                    for a in range(combined.ACTION_COUNT)}
        far = context[10] >= 64
        fixed = max((i for i, pair in enumerate(sparse.coverage.PAIRS) if all(geometry[a][0] for a in pair)),
                    key=lambda i: (ranks[far][i], -i))
        pair = sparse.coverage.PAIRS[fixed]
        options = [pair, *(tuple(sorted((keep, a))) for a in combined.COMBINED if geometry[a][0] for keep in pair)]
        row = dict(context=context, fixed=pair, pairs=options)
        inputs, kinds = fit.inputs(row, geometry)
        direct = next((i for i in kinds if kinds[i][1]), 0)
        prediction = {i: vector @ weights / absolute.VALUE_SCALE for i, vector in inputs.items()}
        risk = fit.cautious(prediction, fit.MARGIN)
        result[key] = (pair, options[direct], options[risk])
    return root, result


def measure(seed, mixed, paths, ranks, weights, family=None, *, partial_worker=None, action_flags=(),
            action_count=combined.ACTION_COUNT, nominate=nominees, checkpoint_dir=None):
    prefix = f"{seed}-{absolute.ROSTERS[mixed]}"
    assert checkpoint_dir is None or partial_worker is not None

    def execute(name, options, opponent="v18"):
        if partial_worker is None:
            assert not action_flags and action_count == combined.ACTION_COUNT
            return combined.execute(seed, mixed, paths, name, options, opponent, family)
        return sparse.execute(seed, mixed, paths, name, ("--meta-combined-orders", *action_flags, *options),
                              opponent, family, worker=partial_worker, action_count=action_count)

    desc, features = execute("features", ("--meta-order-features", "--meta-order-context"))
    context, pairs = nominate(desc, ranks, weights)
    plans = {}

    def run(name, actions, *, preview=False, opponent="v18"):
        schedule = sparse.plan(Path(f"fresh-{prefix}-{name}.tsv"), actions)
        plans[f"{name}-plan"] = dict(table=schedule.name, sha256=transfer.digest(schedule))
        opts = ("--meta-action-table", f"--meta-order-plan={schedule}")
        if preview:
            offsets = ",".join(map(str, sparse.CHECKPOINTS))
            opts += ("--meta-order-preview", f"--meta-order-checkpoints={offsets}")
        if partial_worker is not None:
            opts += ("--meta-order-plan-partial",)
        if checkpoint_dir is not None and (preview or opponent == "v18"):
            mode = "save" if preview else "resume"
            opts += (f"--meta-order-{mode}={checkpoint_dir}",)
        rows, artifact = execute(name, opts, opponent)
        assert rows.keys() == {(*key, a) for key, values in actions.items() for a in values}
        assert all(json.loads(row["features"]) == context[key[:2]] for key, row in rows.items())
        return rows, artifact

    menus = {key: {BASELINE, *(a for pair in options for a in pair)} for key, options in pairs.items()}
    preview, observations = run("fresh-preview", menus, preview=True)
    traces = {key: json.loads(row["phase_trace"]) for key, row in preview.items()}
    decision = {}
    for key, options in pairs.items():
        branches = {a: traces[(*key, a)] for a in menus[key]}
        assert all(len(trace) == len(sparse.CHECKPOINTS) for trace in branches.values())
        root = branches[BASELINE]
        decision[key] = [(BASELINE, 0), *(sparse.fresh.horizon.choose(root, pair, branches, sparse.fresh.LATE)
                                        for pair in options)]

    cases = {}
    tables = dict(features=features, preview=observations)
    requested = {key: {a for a, _ in order} for key, order in decision.items()}
    outcomes_by_opponent = {}
    for opponent in OPPONENTS:
        known = {}
        if opponent == "v18":
            known = sparse.resolved_outcomes(preview, {key: dict(actions=a) for key, a in requested.items()})
        if partial_worker is not None and opponent == "salvo-or-pressure":
            known = {key: value for key, value in outcomes_by_opponent["salvo"].items()
                     if context[key[0], "Enemy" if key[1] == "Allied" else "Allied"][10] < PRESSURE_DISTANCE}
        fallback = {BASELINE} if partial_worker is None else set()
        schedule = {key: {a for a in actions if (*key, a) not in known} or fallback
                    for key, actions in requested.items()}
        rows, tables[opponent] = run(f"fresh-{opponent}", schedule, opponent=opponent)
        outcomes = {key: int(row["win"]) for key, row in rows.items()}
        assert all(outcomes[key] == known[key] for key in outcomes.keys() & known.keys())
        outcomes.update(known)
        assert set(outcomes.values()) <= {-1, 0, 1}
        outcomes_by_opponent[opponent] = outcomes
        for (arena, side), order in decision.items():
            deployment, layout, _ = transfer.ARENA.fullmatch(arena).groups()
            case = cases.setdefault((arena, opponent), dict(seed=seed, mixed=mixed, roster=absolute.ROSTERS[mixed],
                                    arena=arena, family=layout, deployment=deployment, opponent=opponent, states=[]))
            case["states"].append(dict(side=side, pairs=pairs[arena, side], actions=[a for a, _ in order],
                                      work=[n for _, n in order], outcomes=[outcomes[arena, side, a] for a, _ in order]))
    print(json.dumps(dict(seed=seed, mixed=mixed, starts=len(decision), previews=len(preview),
                          replays={opp: tables[opp]["rows"] for opp in OPPONENTS},
                          cpu_seconds=sum(t["cpu_seconds"] for t in tables.values()))), flush=True)
    return dict(seed=seed, mixed=mixed, tables={**tables, **plans}, cases=list(cases.values()))


def summary(jobs):
    cases = [case for job in jobs for case in job["cases"]]
    groups = {name: {key: absolute.points(group, MODES)
                     for key, group in absolute.audit.grouped(cases, fields).items()}
              for name, fields in (("opponent", ("opponent",)), ("family", ("opponent", "family")),
                                   ("deployment", ("opponent", "deployment")), ("roster", ("opponent", "roster")))}
    comparisons = {}
    for name in ("pooled", *OPPONENTS):
        group = [c for c in cases if name == "pooled" or c["opponent"] == name]
        rows = [s for c in group for s in c["states"]]
        changes = Counter((s["outcomes"][3] > s["outcomes"][1]) - (s["outcomes"][3] < s["outcomes"][1])
                          for s in rows)
        comparisons[name] = dict(**absolute.audit.paired(group, "learned-risk", "fixed-320", MODES),
                                 improved=changes[1], regressed=changes[-1], bouts=len(rows),
                                 changes_to_selected_order=sum(s["actions"][3] != s["actions"][1] for s in rows),
                                 forecast_ticks={mode: sum(s["work"][i] for s in rows) for i, mode in enumerate(MODES)})
    return dict(groups=groups, primary=comparisons["pooled"], by_opponent={opp: comparisons[opp] for opp in OPPONENTS})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    flags = sys.argv[2:]
    assert flags in ([], ["--partial-plans"], ["--checkpoint-plans"]), flags
    use_checkpoints = flags == ["--checkpoint-plans"]
    partial_worker = CHECKPOINT_WORKER if use_checkpoints else PARTIAL_WORKER if flags else None
    assets = {**ASSETS, "partial_worker": partial_worker} if flags else ASSETS
    if frozen != {key: transfer.digest(path) for key, path in assets.items()}:
        raise ValueError("Frozen fresh-transfer inputs differ from the request")
    assert set(SEEDS).isdisjoint((*sparse.corpus.SEEDS, *sparse.fresh.SEEDS, *sparse.SEEDS))
    _, models = held.controls()
    ranks, _ = sparse.pair.frozen_controls()
    paths = create_controls()

    def run(job):
        if not use_checkpoints:
            return measure(*job, paths, ranks, models[-1], partial_worker=partial_worker)
        root = sparse.fresh.LAB.resolve()
        with TemporaryDirectory(prefix="opening-checkpoint-", dir=root) as scratch:
            directory = Path(scratch).resolve()
            assert directory.is_relative_to(root)
            return measure(*job, paths, ranks, models[-1], partial_worker=partial_worker, checkpoint_dir=directory / "cache")

    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = list(pool.map(run, [(seed, mixed) for seed in SEEDS for mixed in (False, True)]))
    result = summary(jobs)
    assert result["primary"]["bouts"] == 40 * len(SEEDS) * len(OPPONENTS)
    assert result["groups"]["opponent"]["v18"]["v18"] == 0.5
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, seeds=SEEDS, modes=MODES, opponents=OPPONENTS,
                                           jobs=jobs, summary=result), indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=result["primary"]["delta_points"], points=result["groups"]["opponent"],
                          primary=result["primary"])), flush=True)


if __name__ == "__main__":
    main()
