"""Replay the same RTS opening shortlist against a second response model."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
value = import_module("score-meta-opening-finalist-value-v1")
sparse, transfer, fresh, labels = value.sparse, value.transfer, value.fresh, value.labels
BASELINE = value.BASELINE
ASSETS = {**value.ASSETS, "scorer": Path(__file__).resolve(), "value_reader": value.ASSETS["scorer"]}
OUTPUT = "meta-opening-response-preview-index.json"
MODES = ("v18-preview", "salvo-preview", "both-agree", "both-mean", "confirm-switch", "shared-oracle")
LATE = fresh.LATE


def supported(root, candidate):
    a, b = [fresh.extension.resolved(trace[LATE]) for trace in (root, candidate)]
    return not (a is not None and b is not None and b < a or b == -1 and a != -1)


def joint(roots, branches, candidates):
    proposals = {}
    for action in candidates:
        traces = [branches[opp][action] for opp in sparse.OPPONENTS]
        alternatives = list(zip(roots, traces, strict=True))
        passes = [fresh.extension.late_gate({"trace": root}, {"trace": branch}, LATE)
                  for root, branch in alternatives]
        margins = [fresh.extension.margin({"trace": root}, {"trace": branch}, LATE)
                   for root, branch in alternatives]
        proposals[action] = passes, margins, all(supported(root, branch) for root, branch in alternatives)
    agrees = [a for a, (passes, _, _) in proposals.items() if all(passes)]
    same = min(agrees, key=lambda a: (-min(proposals[a][1]), a), default=BASELINE)
    blended = {a: mean(max(-200, min(200, v)) for v in margins)
               for a, (passes, margins, safe) in proposals.items() if any(passes) and safe}
    blended = {a: v for a, v in blended.items() if v >= fresh.extension.fit.ph.MARGIN}
    return same, min(blended, key=lambda a: (-blended[a], a), default=BASELINE)


def evaluate(job, controls, family=None):
    seed, mixed = job["seed"], job["mixed"]
    roster = sparse.absolute.ROSTERS[mixed]
    states = {(s["arena"], s["side"]): s for s in job["states"]
              if family is None or transfer.ARENA.fullmatch(s["arena"])[2] == family}
    source = next(j for j in json.loads(labels.SOURCE.read_bytes())["jobs"] if j["seed"] == seed and j["mixed"] == mixed)
    existing = labels.recorded(source, "preview")
    requested = {key: (BASELINE, *s["candidates"][0]) for key, s in states.items()}
    plan = sparse.plan(Path(f"response-{seed}-{roster}.tsv"), requested)
    caps = ",".join(map(str, sparse.CHECKPOINTS))
    preview, table = sparse.execute(seed, mixed, controls, "salvo-preview",
                                    ("--meta-action-table", "--meta-order-preview",
                                     f"--meta-order-checkpoints={caps}", f"--meta-order-plan={plan}"), "salvo", family)
    assert preview.keys() == {(*key, a) for key, actions in requested.items() for a in actions}
    cases = {}
    for (arena, side), options in requested.items():
        state = states[arena, side]
        actions = tuple(options[1:])
        truths = {opp: dict(zip(state["actions"], state["outcomes"][opp], strict=True)) for opp in sparse.OPPONENTS}
        assert all(preview[arena, side, a]["features"] == existing[arena, side, a]["features"] for a in options)
        traces = {opp: {a: json.loads(rows[arena, side, a]["phase_trace"]) for a in options}
                  for opp, rows in zip(sparse.OPPONENTS, (existing, preview), strict=True)}
        for opponent, branch in traces.items():
            assert all(fresh.extension.resolved(series[LATE]) in (None, truths[opponent][a])
                       for a, series in branch.items())
        roots = [traces[opp][BASELINE] for opp in sparse.OPPONENTS]
        (v18, v18_work), (salvo, salvo_work) = [fresh.horizon.choose(root, actions, traces[opp], LATE)
                                              for root, opp in zip(roots, sparse.OPPONENTS, strict=True)]
        same, blend = joint(roots, traces, actions)
        oracle = max(options, key=lambda a: (sum(y[a] for y in truths.values()), a == v18, -a))
        picked = [v18, salvo, same, blend, blend if v18 != BASELINE else BASELINE, oracle]
        work = [v18_work, salvo_work, v18_work + salvo_work, v18_work + salvo_work,
                v18_work + (salvo_work if v18 != BASELINE else 0), 0]
        deployment, layout, _ = transfer.ARENA.fullmatch(arena).groups()
        cluster = sparse.SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(layout)
        for opponent, y in truths.items():
            case = cases.setdefault((arena, opponent), dict(
                seed=cluster, generation_seed=seed, mixed=mixed, roster=roster, arena=arena, family=layout,
                deployment="approach" if deployment == "approach" else "close", opponent=opponent, states=[]))
            case["states"].append(dict(side=side, actions=picked, outcomes=[y[a] for a in picked], work=work))
    print(f"Completed {seed} {roster} rows={len(preview)} CPU={table['cpu_seconds']:.2f}", flush=True)
    return dict(seed=seed, mixed=mixed, cases=list(cases.values()), **table, plan=plan.name, plan_sha256=transfer.digest(plan))


def summarize(jobs):
    cases = [c for job in jobs for c in job["cases"]]
    absolute = sparse.absolute
    work = {mode: sum(r["work"][i] for c in cases if c["opponent"] == "v18" for r in c["states"])
            for i, mode in enumerate(MODES[:-1])}
    scores = {}
    for opp in sparse.OPPONENTS:
        group = [c for c in cases if c["opponent"] == opp]
        tests = {mode: absolute.audit.paired(group, mode, MODES[0], MODES) for mode in MODES[1:-1]}
        absolute.audit.adjust_holm(tests)
        scores[opp] = dict(points=absolute.points(group, MODES), tests=tests,
                           family={key: absolute.points(rows, MODES)
                                   for key, rows in absolute.audit.grouped(group, ("family",)).items()})
    return dict(scores=scores, work=work)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen response forecast inputs differ from the request")
    data = json.loads(value.SOURCE.read_bytes())
    controls = sparse.create_controls()
    with ThreadPoolExecutor(max_workers=3) as pool:
        measured = list(pool.map(lambda job: evaluate(job, controls), data["jobs"]))
    summary = summarize(measured)
    result = dict(assets=frozen, modes=MODES, jobs=measured, summary=summary)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    points = summary["scores"]["salvo"]["points"]
    print(json.dumps({"objective": points["both-mean"] - points["v18-preview"], **summary}))


if __name__ == "__main__":
    main()
