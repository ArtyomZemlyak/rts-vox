"""Label RTS opening trials that assign two flank routes and a cooperative salvo."""

import json
import os
import sys
from collections import Counter
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
fresh = import_module("score-meta-opening-combined-fresh-v1")
fit, combined, sparse, transfer, absolute = fresh.fit, fresh.combined, fresh.sparse, fresh.transfer, fresh.absolute
LAB = sparse.fresh.LAB
SOURCE = LAB / "runs/rts-vox-meta-combined-fresh-v1/nodes/node_0" / fresh.OUTPUT
WORKER = LAB / "scoring/train_battle_meta_paired_flanks_v1.exe"
ASSETS = {**fresh.ASSETS, "scorer": Path(__file__).resolve(), "fresh_reader": fresh.ASSETS["scorer"],
          "fresh_results": SOURCE, "paired_worker": WORKER}
OUTPUT = "meta-paired-flanks-index.json"
TRAIN = fresh.SEEDS[::2]
HOLDOUT = fresh.SEEDS[1::2]
BASELINE = fresh.BASELINE
STEADY, REACTIVE = PAIR_ACTIONS = (combined.ACTION_COUNT, combined.ACTION_COUNT + 1)
ACTION_COUNT = combined.ACTION_COUNT + len(PAIR_ACTIONS)
OPPONENTS = fresh.OPPONENTS
MODES = ("fixed-320", "combine-fixed-route", "steady-flanks", "reactive-flanks", "learned-flanks")


def create_controls(action_count=ACTION_COUNT):
    controls = fresh.create_controls()
    extension = ",0" * ((action_count - combined.ACTION_COUNT) * (sparse.corpus.INPUTS + 1))
    for path in controls.values():
        path.write_text(path.read_text(encoding="ascii") + extension, encoding="ascii")
    return controls


def archive(job, name, directory=SOURCE.parent):
    table = job["tables"][name]
    path = directory / table["table"]
    assert transfer.digest(path) == table["sha256"]
    return sparse.load_rows(path)


def variants(state, geo):
    fixed = tuple(state["pairs"][1])
    if not geo[STEADY][0]:
        return [fixed], [0, 0]
    keep = min(fixed, key=lambda a: (geo[a][1], a))
    pairs = [fixed, *(tuple(sorted((a, action))) for action in PAIR_ACTIONS for a in fixed)]
    return pairs, [pairs.index(tuple(sorted((keep, action)))) for action in PAIR_ACTIONS]


def inputs(context, pairs, geometry):
    features = np.asarray(context) / 127
    scale = sparse.fresh.horizon.pairwise.CANDIDATE_SCALES
    descriptions = {a: np.clip(v / scale, 0, 1) for a, v in geometry.items()}
    old = set(pairs[0])
    actions = np.eye(combined.ACTION_COUNT)
    result = {}
    for i, pair in enumerate(pairs[1:], 1):
        keep, added = pair
        removed, = old - {keep}
        route = descriptions[added]
        result[i] = np.concatenate(([1, added == REACTIVE], features, actions[keep], actions[removed], route,
                                    route - descriptions[removed], descriptions[keep]))
    return result


def check_geometry(geo):
    assert geo[STEADY] == geo[REACTIVE]
    assert not geo[STEADY][0] or geo[STEADY][1] == 2


@dataclass(frozen=True)
class OpeningStudy:
    worker: Path
    flags: tuple[str, ...]
    new_actions: tuple[int, ...]
    variants: Callable
    inputs: Callable
    check_geometry: Callable

    @property
    def action_count(self):
        return combined.ACTION_COUNT + len(self.new_actions)


PAIRED_STUDY = OpeningStudy(WORKER, ("--meta-paired-flanks",), PAIR_ACTIONS, variants, inputs, check_geometry)


def source_jobs(seeds):
    return [job for job in json.loads(SOURCE.read_bytes())["jobs"] if job["seed"] in seeds]


def collect(job, controls, weights=None, family=None, *, study=PAIRED_STUDY, archive_root=SOURCE.parent,
            auxiliary=None):
    seed, mixed = job["seed"], job["mixed"]
    prefix = f"{seed}-{absolute.ROSTERS[mixed]}"
    artifacts = {}

    def execute(name, options, opponent="v18"):
        rows, artifacts[name] = sparse.execute(seed, mixed, controls, name,
                                              ("--meta-combined-orders", *study.flags, *options),
                                              opponent, family, worker=study.worker, action_count=study.action_count)
        return rows

    def replay(name, requests, options, opponent="v18"):
        schedule = sparse.plan(Path(f"paired-{prefix}-{name}.tsv"), requests)
        artifacts[f"{name}-plan"] = dict(table=schedule.name, sha256=transfer.digest(schedule))
        rows = execute(name, ("--meta-action-table", f"--meta-order-plan={schedule}",
                              "--meta-order-plan-partial", *options), opponent)
        assert rows.keys() == {(*key, a) for key, actions in requests.items() for a in actions}
        assert all(json.loads(r["features"]) == states[key[:2]]["context"] for key, r in rows.items())
        return rows

    described = execute("features", ("--meta-order-features", "--meta-order-context"))
    older = archive(job, "features", archive_root)
    assert all(older[key] == row for key, row in described.items() if key[-1] < combined.ACTION_COUNT or key in older)
    states, preview_requests = {}, {}
    old_traces = {key: json.loads(row["phase_trace"]) for key, row in archive(job, "preview", archive_root).items()}
    if auxiliary is not None:
        extra, directory = auxiliary
        for key, row in archive(extra, "flank-preview", directory).items():
            assert row["features"] == older[(*key[:2], BASELINE)]["features"]
            trace = json.loads(row["phase_trace"])
            assert old_traces.setdefault(key, trace) == trace
    for case in job["cases"]:
        if case["opponent"] != "v18" or (family is not None and case["family"] != family):
            continue
        for state in case["states"]:
            key = case["arena"], state["side"]
            geo = {a: json.loads(described[(*key, a)]["candidate_features"]) for a in range(study.action_count)}
            study.check_geometry(geo)
            context = json.loads(described[(*key, BASELINE)]["features"])
            pairs, fixed = study.variants(state, geo)
            x = study.inputs(context, pairs, geo)
            learned = 0 if weights is None else fit.cautious({i: row @ weights / absolute.VALUE_SCALE
                                                              for i, row in x.items()}, fit.MARGIN)
            trial = list(range(len(pairs))) if weights is None else sorted({0, *fixed, learned})
            states[key] = dict(context=context, geometry=geo, pairs=pairs, fixed=fixed, learned=learned,
                               tested=trial, old_actions=state["actions"], old_work=state["work"],
                               deployment=case["deployment"], family=case["family"])
            preview_requests[key] = {a for i in trial for a in pairs[i] if (*key, a) not in old_traces}
    assert len(states) == (4 if family else 20)
    checkpoints = ",".join(map(str, sparse.CHECKPOINTS))
    preview = replay("flank-preview", preview_requests, ("--meta-order-preview", f"--meta-order-checkpoints={checkpoints}"))
    traces = {**old_traces, **{key: json.loads(row["phase_trace"]) for key, row in preview.items()}}
    to_finish = {}
    for key, state in states.items():
        tested = state["tested"]
        branches = {a: traces[(*key, a)] for a in {BASELINE, *(a for i in tested for a in state["pairs"][i])}}
        choices = {i: sparse.fresh.horizon.choose(branches[BASELINE], state["pairs"][i], branches, sparse.fresh.LATE)
                   for i in tested}
        assert choices[0] == (state["old_actions"][2], state["old_work"][2])
        state["choices"] = [choices.get(i) for i in range(len(state["pairs"]))]
        to_finish[key] = {a for a, _ in choices.values()}

    outcomes = {}
    for opponent in OPPONENTS:
        known = {key: int(r["win"]) for key, r in archive(job, opponent, archive_root).items()}
        if auxiliary is not None:
            for key, row in archive(extra, f"flank-{opponent}", directory).items():
                assert row["features"] == older[(*key[:2], BASELINE)]["features"]
                assert known.setdefault(key, int(row["win"])) == int(row["win"])
        for case in job["cases"]:
            if case["opponent"] == opponent:
                for state in case["states"]:
                    for a, y in zip(state["actions"], state["outcomes"], strict=True):
                        known[case["arena"], state["side"], a] = y
        if opponent == "v18":
            for key, actions in to_finish.items():
                for a in actions:
                    exact = sparse.fresh.extension.resolved(traces[(*key, a)][sparse.fresh.LATE])
                    if exact is not None:
                        assert known.setdefault((*key, a), exact) == exact
        if opponent == fresh.OPPONENTS[-1]:
            for (arena, side), actions in to_finish.items():
                other = "Enemy" if side == "Allied" else "Allied"
                context = json.loads(described[arena, other, BASELINE]["features"])
                if context[10] < fresh.PRESSURE_DISTANCE:
                    for a in actions:
                        key = arena, side, a
                        assert known.setdefault(key, outcomes["salvo"][key]) == outcomes["salvo"][key]
        requests = {key: {a for a in actions if (*key, a) not in known} for key, actions in to_finish.items()}
        measured = replay(f"flank-{opponent}", requests, (), opponent)
        known.update({key: int(row["win"]) for key, row in measured.items()})
        outcomes[opponent] = known

    result = []
    for (arena, side), s in states.items():
        truth = {opp: [values[arena, side, choice[0]] if choice else None for choice in s["choices"]]
                 for opp, values in outcomes.items()}
        result.append(dict(arena=arena, side=side, **s, outcomes=truth,
                           old_outcomes={opp: [values[arena, side, a] for a in s["old_actions"]]
                                         for opp, values in outcomes.items()}))
    print(json.dumps(dict(seed=seed, mixed=mixed, states=len(states), reachable=sum(bool(s["fixed"][0]) for s in result),
                          previews=len(preview), replays={opp: artifacts[f"flank-{opp}"]["rows"] for opp in OPPONENTS},
                          cpu_seconds=sum(a.get("cpu_seconds", 0) for a in artifacts.values()))), flush=True)
    return dict(seed=seed, mixed=mixed, states=result, tables=artifacts)


def summarize(jobs, model=False, modes=MODES, new_actions=PAIR_ACTIONS):
    cases = {}
    if not model:
        modes = modes[:-1]
    for job in jobs:
        for s in job["states"]:
            selected = (*s["fixed"], s["learned"]) if model else s["fixed"]
            for opponent, truth in s["outcomes"].items():
                original = s["old_outcomes"][opponent]
                case = cases.setdefault((job["mixed"], s["arena"], opponent), dict(seed=job["seed"], opponent=opponent,
                                        family=s["family"], deployment=s["deployment"], roster=absolute.ROSTERS[job["mixed"]],
                                        states=[]))
                case["states"].append(dict(outcomes=[original[1], original[2], *(truth[i] for i in selected)],
                                           actions=[*s["old_actions"][1:3], *(s["choices"][i][0] for i in selected)],
                                           ticks=[*s["old_work"][1:3], *(s["choices"][i][1] for i in selected)],
                                           best_known=max(original[1], *(v for v in truth if v is not None))))
    cases = list(cases.values())
    groups = {name: {key: absolute.points(group, modes)
                     for key, group in absolute.audit.grouped(cases, fields).items()}
              for name, fields in (("opponent", ("opponent",)), ("family", ("opponent", "family")),
                                   ("deployment", ("opponent", "deployment")), ("roster", ("opponent", "roster")))}
    pairs = {}
    for opp in ("pooled", *OPPONENTS):
        selected = [c for c in cases if opp == "pooled" or c["opponent"] == opp]
        pairs[opp] = {mode: absolute.audit.paired(selected, mode, "combine-fixed-route", modes) for mode in modes[2:]}
    all_states = [s for c in cases for s in c["states"]]
    actions = {mode: dict(Counter(s["actions"][i] for s in all_states if s["actions"][i] in new_actions))
               for i, mode in enumerate(modes)}
    by_opponent = {opp: [s for c in cases if c["opponent"] == opp for s in c["states"]] for opp in OPPONENTS}
    ceilings = {opp: mean((s["best_known"] + 1) / 2 for s in rows) for opp, rows in by_opponent.items()}
    work = {mode: sum(s["ticks"][i] for s in by_opponent["v18"]) for i, mode in enumerate(modes)}
    return dict(groups=groups, comparison=pairs, ceiling=ceilings, paired_action_counts=actions, forecast_ticks=work)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen paired-flank inputs differ from the request")
    controls = create_controls()
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = list(pool.map(lambda job: collect(job, controls), source_jobs(TRAIN)))
    assert sum(len(job["states"]) for job in jobs) == 40 * len(TRAIN)
    summary = summarize(jobs)
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, seeds=TRAIN, modes=MODES[:-1], jobs=jobs, summary=summary),
                                          indent=2) + "\n", encoding="utf-8")
    gain = mean(summary["ceiling"][opp] - summary["groups"]["opponent"][opp]["combine-fixed-route"] for opp in OPPONENTS)
    print(json.dumps(dict(objective=gain, points=summary["groups"]["opponent"], ceiling=summary["ceiling"],
                          actions=summary["paired_action_counts"])), flush=True)


if __name__ == "__main__":
    main()
