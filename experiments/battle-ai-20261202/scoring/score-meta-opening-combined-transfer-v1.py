"""Verify frozen combined-order selectors on the remaining RTS opening seeds."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
fit = import_module("score-meta-opening-combined-fit-v1")
combined, sparse, transfer, absolute = fit.combined, fit.sparse, fit.transfer, fit.absolute
MODEL = sparse.fresh.LAB / "runs/rts-vox-meta-combined-fit-v1/nodes/node_0" / fit.OUTPUT
ASSETS = {**fit.ASSETS, "scorer": Path(__file__).resolve(), "fit_reader": fit.ASSETS["scorer"],
          "frozen_model": MODEL}
OUTPUT = "meta-opening-combined-transfer-index.json"
SEEDS = tuple(seed for seed in sparse.SEEDS if seed not in combined.SEEDS)
MODES = fit.MODES[:-1]


def choose(row, geometry, priors, frozen):
    features, kinds = fit.inputs(row, geometry)
    alternatives = {i: priors[row["context"][10] >= 64].get(kind, 0.0) for i, kind in kinds.items()}
    predictions = [{i: x @ coef / absolute.VALUE_SCALE for i, x in features.items()} for coef in frozen]
    direct = next((i for i in kinds if kinds[i][1]), 0)
    indices = [0, direct, fit.cautious(alternatives, fit.MARGIN), *(fit.cautious(p, fit.MARGIN) for p in predictions)]
    return [row["pairs"][i] for i in indices]


def run(job, paths, priors, frozen, family=None):
    labelled, previous = job
    seed, mixed = labelled["seed"], labelled["mixed"]
    old = combined.labels.recorded(previous, "features")
    old_forecast = combined.labels.recorded(previous, "preview")
    features, table = combined.execute(seed, mixed, paths, "features",
                                       ("--meta-order-features", "--meta-order-context"), family=family)
    assert all(r["features"] == old[key]["features"] and r["candidate_features"] == old[key]["candidate_features"]
               for key, r in features.items() if key[-1] < len(sparse.corpus.ACTIONS))
    proposals, need = {}, {}
    for state in labelled["states"]:
        arena, side = state["arena"], state["side"]
        if family and transfer.ARENA.fullmatch(arena)[2] != family:
            continue
        key = arena, side
        geometry = {a: np.asarray(json.loads(features[(*key, a)]["candidate_features"]))
                    for a in range(combined.ACTION_COUNT)}
        available = [a for a in combined.COMBINED if geometry[a][0]]
        fixed = tuple(state["candidates"][0])
        options = [fixed, *(tuple(sorted((keep, a))) for a in available for keep in fixed)]
        context = json.loads(features[(*key, combined.BASELINE)]["features"])
        proposals[key] = choose(dict(context=context, fixed=fixed, pairs=options), geometry, priors, frozen)
        need[key] = {a for pair in proposals[key] for a in pair if a in combined.COMBINED}
    states, options, fresh_traces, tables = combined.add_hybrids(
        seed, mixed, paths, features, labelled["states"], family, only=need)
    assert all(set(options[key]) == required for key, required in need.items())
    tables["features"] = table
    cases = {}
    for (arena, side), state in states.items():
        key = arena, side
        all_traces = {a: json.loads(old_forecast[(*key, a)]["phase_trace"]) for a in state["actions"]}
        all_traces.update({a: fresh_traces[(*key, a)] for a in options[key]})
        root = all_traces[combined.BASELINE]
        decisions = [sparse.fresh.horizon.choose(root, pair, all_traces, sparse.fresh.LATE) for pair in proposals[key]]
        deployment, layout, _ = transfer.ARENA.fullmatch(arena).groups()
        cluster = SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(layout)
        for opponent, truth in state["terminal"].items():
            case = cases.setdefault((arena, opponent), dict(
                seed=cluster, generation_seed=seed, mixed=mixed, roster=absolute.ROSTERS[mixed],
                family=layout, deployment="approach" if deployment == "approach" else "close",
                opponent=opponent, arena=arena, states=[]))
            case["states"].append(dict(side=side, actions=[a for a, _ in decisions],
                                        work=[w for _, w in decisions], outcomes=[truth[a] for a, _ in decisions]))
    print(f"Completed {seed} mixed={mixed} states={len(states)} new={len(fresh_traces)}", flush=True)
    return dict(seed=seed, mixed=mixed, cases=list(cases.values()), tables=tables, hybrid_previews=len(fresh_traces))


def summarize(jobs):
    cases = [c for job in jobs for c in job["cases"]]
    output, comparisons = {}, {}
    for opponent in sparse.OPPONENTS:
        group = [c for c in cases if c["opponent"] == opponent]
        states = [s for c in group for s in c["states"]]
        output[opponent] = dict(points=absolute.points(group, MODES),
                                work={mode: sum(r["work"][i] for r in states) for i, mode in enumerate(MODES)})
        for arm in MODES[1:]:
            for base in MODES[:2] if arm in MODES[2:] else MODES[:1]:
                a, b = MODES.index(arm), MODES.index(base)
                comparisons[f"{opponent}/{arm}/{base}"] = dict(
                    **absolute.audit.paired(group, arm, base, MODES),
                    improved=sum(s["outcomes"][a] > s["outcomes"][b] for s in states),
                    regressed=sum(s["outcomes"][a] < s["outcomes"][b] for s in states))
    absolute.audit.adjust_holm(comparisons)
    groups = {name: {key: absolute.points(group, MODES)
                     for key, group in absolute.audit.grouped(cases, fields).items()}
              for name, fields in (("family", ("opponent", "family")), ("deployment", ("opponent", "deployment")),
                                   ("roster", ("opponent", "roster")))}
    return dict(overall=output, by=groups, comparisons=comparisons)


def controls():
    model = json.loads(MODEL.read_bytes())
    assert model["margin"] == fit.MARGIN
    assert model["assets"]["combined_labels"] == transfer.digest(fit.SOURCE)
    rows = fit.read_states()
    assert {row["seed"] for row in rows}.isdisjoint(SEEDS)
    return fit.distance_priors(rows, [True] * len(rows)), np.asarray(model["weights"])


def sources():
    old = {(d["seed"], d["mixed"]): d for d in json.loads(combined.labels.SOURCE.read_bytes())["jobs"]}
    selected = [d for d in json.loads(combined.value.SOURCE.read_bytes())["jobs"] if d["seed"] in SEEDS]
    return [(job, old[job["seed"], job["mixed"]]) for job in selected]


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen combined selector transfer inputs differ from the request")
    priors, model = controls()
    paths = combined.create_controls()
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = list(pool.map(lambda job: run(job, paths, priors, model), sources()))
    assert len(jobs) == 2 * len(SEEDS)
    summary = summarize(jobs)
    result = dict(assets=frozen, seeds=SEEDS, modes=MODES, jobs=jobs, summary=summary)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    points = {k: v["points"] for k, v in summary["overall"].items()}
    print(json.dumps({"objective": mean(v["learned"] - v["combine-fixed-route"] for v in points.values()),
                      "points": points}))


if __name__ == "__main__":
    main()
