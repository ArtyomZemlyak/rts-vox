"""Replay opening choices that combine a route with live salvo assignment."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
value = import_module("score-meta-opening-finalist-value-v1")
labels, sparse, fresh, transfer = value.labels, value.sparse, value.fresh, value.transfer
absolute = sparse.absolute
WORKER = sparse.fresh.LAB / "scoring/train_battle_meta_combined_opening_v1.exe"
ASSETS = {**value.ASSETS, "scorer": Path(__file__).resolve(), "worker": WORKER, "previous_worker": sparse.WORKER,
          "value_reader": value.ASSETS["scorer"]}
OUTPUT = "meta-opening-combined-labels-index.json"
BASELINE = value.BASELINE
PARENTS = tuple(sparse.corpus.ACTIONS.index(a) for a in ("left", "right", "pressure", "cover"))
COMBINED = {len(sparse.corpus.ACTIONS) + i: parent for i, parent in enumerate(PARENTS)}
ACTION_COUNT = len(sparse.corpus.ACTIONS) + len(COMBINED)
SEEDS = (20264751, 20264754, 20264756)
MODES = ("fixed-320", "combine-fixed-route", "replacement-oracle")


def create_controls():
    paths = {}
    stride = sparse.corpus.INPUTS + 1
    for name, action in (("v18", BASELINE), ("salvo", sparse.SALVO)):
        coeff = [0] * (ACTION_COUNT * stride)
        coeff[(action + 1) * stride - 1] = 10000
        path = Path(f"meta-opening-combined-fixed-{name}.tsv")
        path.write_text(",".join(map(str, coeff)), encoding="ascii")
        paths[name] = path
    return paths


def execute(seed, mixed, paths, name, options, opponent="v18", family=None):
    return sparse.execute(seed, mixed, paths, name, ("--meta-combined-orders", *options), opponent, family,
                          worker=WORKER, action_count=ACTION_COUNT)


def sources():
    previous = {(j["seed"], j["mixed"]): j for j in json.loads(labels.SOURCE.read_bytes())["jobs"]}
    fitted = json.loads(value.SOURCE.read_bytes())["jobs"]
    chosen = [(j, previous[j["seed"], j["mixed"]]) for j in fitted if j["seed"] in SEEDS]
    assert len(chosen) == 2 * len(SEEDS)
    return chosen


def add_hybrids(seed, mixed, controls, context_table, old_states, family, *, only=None):
    states = {(s["arena"], s["side"]): s for s in old_states
              if family is None or transfer.ARENA.fullmatch(s["arena"])[2] == family}
    descriptions = {key: json.loads(row["candidate_features"]) for key, row in context_table.items()}
    options = {key: tuple(a for a in COMBINED if descriptions[(*key, a)][0]) for key in states}
    if only is not None:
        assert only.keys() == options.keys()
        assert all(selected <= set(options[key]) for key, selected in only.items())
        options = {key: tuple(a for a in choices if a in only[key]) for key, choices in options.items()}
    assert all(descriptions[(*key, parent)][0] for key, choices in options.items()
               for parent in (COMBINED[a] for a in choices))
    expected = {(*key, a) for key, actions in options.items() for a in actions}
    if not expected:
        for state in states.values():
            state["terminal"] = {opp: dict(zip(state["actions"], y, strict=True))
                                 for opp, y in state["outcomes"].items()}
        return states, options, {}, {}
    prefix = f"{seed}-{absolute.ROSTERS[mixed]}"
    plan = sparse.plan(Path(f"combined-{prefix}-preview.tsv"), {key: a or (BASELINE,) for key, a in options.items()})
    offsets = ",".join(map(str, sparse.CHECKPOINTS))
    preview, observation = execute(seed, mixed, controls, "combined-preview",
                                   ("--meta-action-table", "--meta-order-preview", f"--meta-order-checkpoints={offsets}",
                                    f"--meta-order-plan={plan}"), family=family)
    assert preview.keys() == {(*key, a) for key, choices in options.items() for a in choices or (BASELINE,)}
    assert all(r["features"] == context_table[k]["features"] for k, r in preview.items())
    traces = {key: json.loads(preview[key]["phase_trace"]) for key in expected}
    tables = {"preview": observation, "preview_plan": {"table": plan.name, "sha256": transfer.digest(plan)}}
    for opponent in sparse.OPPONENTS:
        known = {key: result for key, trace in traces.items()
                 if opponent == "v18" and (result := fresh.extension.resolved(trace[fresh.LATE])) is not None}
        request = {key: tuple(a for a in actions if (*key, a) not in known) or (BASELINE,)
                   for key, actions in options.items()}
        schedule = sparse.plan(Path(f"combined-{prefix}-{opponent}-plan.tsv"), request)
        terminal, tables[opponent] = execute(seed, mixed, controls, f"combined-{opponent}",
                                             ("--meta-action-table", f"--meta-order-plan={schedule}"), opponent, family)
        tables[f"{opponent}_plan"] = {"table": schedule.name, "sha256": transfer.digest(schedule)}
        assert terminal.keys() == {(*key, a) for key, choices in request.items() for a in choices}
        assert all(r["features"] == context_table[k]["features"] for k, r in terminal.items())
        truth = {key: int(row["win"]) for key, row in terminal.items()}
        for key, state in states.items():
            old = dict(zip(state["actions"], state["outcomes"][opponent], strict=True))
            if (*key, BASELINE) in truth:
                assert truth[(*key, BASELINE)] == old[BASELINE]
            state.setdefault("terminal", {})[opponent] = {
                **old, **{a: (known if (*key, a) in known else truth)[(*key, a)] for a in options[key]}}
    return states, options, traces, tables


def evaluate(job, controls, family=None):
    collected, previous = job
    seed, mixed = collected["seed"], collected["mixed"]
    reference = labels.recorded(previous, "features")
    old_forecast = labels.recorded(previous, "preview")
    descriptions, features = execute(seed, mixed, controls, "features",
                                      ("--meta-order-features", "--meta-order-context"), family=family)
    assert all(row["candidate_features"] == reference[k]["candidate_features"] and row["features"] == reference[k]["features"]
               for k, row in descriptions.items() if k[-1] < len(sparse.corpus.ACTIONS))
    states, options, traces, tables = add_hybrids(seed, mixed, controls, descriptions, collected["states"], family)
    tables["features"] = features
    cases, observations = {}, []
    for key, s in states.items():
        arena, side = key
        fixed = tuple(s["candidates"][0])
        ordinary = {a: json.loads(old_forecast[(*key, a)]["phase_trace"]) for a in s["actions"]}
        all_traces = {**ordinary, **{a: traces[(*key, a)] for a in options[key]}}
        root = all_traces[BASELINE]
        lists = [fixed]
        for added in options[key]:
            lists.extend(tuple(sorted((keep, added))) for keep in fixed)
        # A fixed rule combines the first routed parent while keeping the other fixed candidate.
        index = {pair: i for i, pair in enumerate(lists)}
        switch = next((index[tuple(sorted((b, a)))] for a in options[key] for b in fixed
                       if COMBINED[a] in fixed and b != COMBINED[a]), 0)
        decided = [fresh.horizon.choose(root, pair, all_traces, fresh.LATE) for pair in lists]
        assert len(lists) == len(set(lists))
        deployment, layout, _ = transfer.ARENA.fullmatch(arena).groups()
        cluster = SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(layout)
        for opponent, truth in s["terminal"].items():
            outcomes = [truth[action] for action, _ in decided]
            oracle = max(range(len(decided)), key=lambda i: (outcomes[i], -i))
            case = cases.setdefault((arena, opponent), dict(
                seed=cluster, generation_seed=seed, mixed=mixed, roster=absolute.ROSTERS[mixed],
                family=layout, deployment="approach" if deployment == "approach" else "close",
                opponent=opponent, arena=arena, states=[]))
            case["states"].append(dict(side=side, actions=[decided[i][0] for i in (0, switch, oracle)],
                                        outcomes=[outcomes[i] for i in (0, switch, oracle)],
                                        work=[decided[i][1] for i in (0, switch, oracle)],
                                        old_ceiling=max(truth[a] for a in s["actions"]), expanded_ceiling=max(truth.values())))
        observations.append(dict(arena=arena, side=side, context=json.loads(descriptions[(*key, BASELINE)]["features"]),
                                 descriptors={a: json.loads(descriptions[(*key, a)]["candidate_features"]) for a in all_traces},
                                 fixed=fixed, phase_trace=all_traces, pairs=lists, chosen=decided, terminal=s["terminal"]))
    print(f"Completed {seed} mixed={mixed} states={len(states)} new={len(traces)}", flush=True)
    return dict(seed=seed, mixed=mixed, cases=list(cases.values()), observations=observations, tables=tables)


def summarize(jobs):
    result = {}
    cases = [c for job in jobs for c in job["cases"]]
    for opponent in sparse.OPPONENTS:
        group = [c for c in cases if c["opponent"] == opponent]
        states = [r for case in group for r in case["states"]]
        result[opponent] = dict(points=absolute.points(group, MODES),
                                old_ceiling=mean((r["old_ceiling"] + 1) / 2 for r in states),
                                expanded_ceiling=mean((r["expanded_ceiling"] + 1) / 2 for r in states),
                                added_windows=sum(r["expanded_ceiling"] > r["old_ceiling"] for r in states),
                                changed_games=sum(r["outcomes"][2] > r["outcomes"][0] for r in states),
                                work={mode: sum(r["work"][i] for r in states) for i, mode in enumerate(MODES)})
    return result


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen combined opening inputs differ from the request")
    paths = create_controls()
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = list(pool.map(lambda job: evaluate(job, paths), sources()))
    assert sum(len(job["observations"]) for job in jobs) == 120
    summary = summarize(jobs)
    result = dict(assets=frozen, modes=MODES, combined=COMBINED, jobs=jobs, summary=summary)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": mean(r["expanded_ceiling"] - r["old_ceiling"] for r in summary.values()),
                      "summary": summary}))


if __name__ == "__main__":
    main()
