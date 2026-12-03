"""Compare frozen opening shortlists and opponent forecasts on fresh RTS Vox maps."""

import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
horizon = import_module("score-meta-opening-horizon-v1")
absolute, corpus, transfer = horizon.absolute, horizon.corpus, horizon.transfer
extension = horizon.extension
LAB = transfer.contact.LAB
FROZEN_FIT = LAB / "runs/rts-vox-meta-opening-relative-fit-v1/nodes/node_0/meta-opening-relative-fit-index.json"
ASSETS = {**horizon.ASSETS, "horizon": horizon.ASSETS["scorer"],
          "scorer": Path(__file__).resolve(), "relative_fit": FROZEN_FIT,
          "feature_worker": transfer.WORKER,
          **{key: absolute.ASSETS[key] for key in ("opening_schema", "quantization", "audit")}}
OUTPUT = "meta-opening-horizon-transfer-index.json"
SEEDS = (20264741, 20264742)
MODES = ("v18", "fixed-320", "learned-320", "learned-both-160", "all-320", "shared-oracle")
EARLY, LATE = (horizon.HORIZONS.index(h) for h in (160, 320))


def frozen_policy():
    states, descriptions, manifest = absolute.read(json.loads(horizon.SOURCE.read_bytes()))
    assert {key[0] for key in states}.isdisjoint(SEEDS)
    keys = sorted(states)
    _, _, delta, _, available = absolute.fitting_inputs(states, keys, descriptions, manifest)
    far = np.asarray([states[key][0][10] >= 64 for key in keys])
    ranks = {}
    for approach in (False, True):
        use = far == approach
        expected = (delta[use].mean(axis=1) * available[use]).mean(axis=0)
        ranks[approach] = sorted(range(len(corpus.ACTIONS)), key=lambda a: (-expected[a], a))
    coefficient = np.asarray(json.loads(FROZEN_FIT.read_bytes())["weights"][0])
    return ranks, coefficient


def measure(job, controls):
    seed, mixed, opponent = job
    if opponent == "features":
        rows, name, sha256, elapsed = corpus.worker(seed, mixed, controls, opponent)
        return job, dict(table=name, sha256=sha256, rows=len(rows), cpu_seconds=elapsed), rows
    roster = absolute.ROSTERS[mixed]
    table = Path(f"meta-opening-transfer-{seed}-{roster}-{opponent}.tsv")
    offsets = ",".join(map(str, horizon.HORIZONS))
    command = [str(horizon.WORKER), "--rollout-meta", str(controls["v18"]), str(controls[opponent]),
               str(table), "-", str(seed), "1", "0", str(transfer.STOCK), "--meta-order-actions",
               f"--meta-order-ticks={corpus.ORDER_TICKS}", f"--meta-order-checkpoints={offsets}",
               "--meta-action-table"]
    if mixed:
        command.append("--mixed-armies")
    with subprocess.Popen(command, env={**os.environ, "RTS_ML_THREADS": "2"}, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as child:
        try:
            stdout, stderr = child.communicate(timeout=1200)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate()
            raise
        if child.returncode or stdout.strip() != f"META_ACTIONS 20 {len(corpus.ACTIONS)}":
            raise RuntimeError(f"{table.stem}: {child.returncode}: {stdout[-400:]} {stderr[-800:]}")
        elapsed = transfer.contact.cpu_time(child)
    rows = {}
    for key, row in absolute.load_table(table).items():
        arena = transfer.ARENA.fullmatch(key[0])
        assert arena and int(arena[3]) == seed and arena[2] in transfer.FAMILIES
        assert key[1] in transfer.SIDES and int(row["tick"]) == 0
        outcome = int(row["win"])
        context = json.loads(row["features"])
        trace = json.loads(row["phase_trace"])
        assert outcome in (-1, 0, 1) and len(context) == corpus.INPUTS
        assert all(type(value) is int and 0 <= value <= 127 for value in context)
        assert len(trace) == len(horizon.HORIZONS)
        assert all(len(entry) == 9 and 0 <= entry[0] <= cap
                   for entry, cap in zip(trace, horizon.HORIZONS, strict=True))
        assert all(a[0] <= b[0] for a, b in zip(trace, trace[1:]))
        assert all(entry[1] == outcome for entry in trace if extension.resolved(entry) is not None)
        rows[key] = context, outcome, trace
    print(f"Finished {table.name} rows={len(rows)} CPU={elapsed:.2f}s", flush=True)
    return job, dict(table=table.name, sha256=transfer.digest(table), rows=len(rows), cpu_seconds=elapsed), rows


def choose_with_two_opponents(traces, options):
    roots = {opponent: branches[absolute.BASELINE] for opponent, branches in traces.items()}
    margins = {}
    for action in options:
        alternatives = [(dict(trace=roots[opponent]), dict(trace=branches[action]))
                        for opponent, branches in traces.items()]
        if all(extension.late_gate(root, route, EARLY) for root, route in alternatives):
            margins[action] = min(extension.margin(root, route, EARLY) for root, route in alternatives)
    choice = min(margins, key=lambda a: (-margins[a], a), default=absolute.BASELINE)
    work = sum(branches[a][EARLY][0] for branches in traces.values() for a in (absolute.BASELINE, *options))
    assert work <= (1 + len(options)) * len(traces) * horizon.HORIZONS[EARLY]
    return choice, work


def score(tables, fixed_ranks, coefficients):
    cases, work, shortlist = {}, dict.fromkeys(MODES[1:-1], 0), {}
    for seed in SEEDS:
        for mixed in (False, True):
            desc = tables[seed, mixed, "features"]
            opponents = {name: tables[seed, mixed, name] for name in corpus.OPPONENTS}
            assert all(table.keys() == desc.keys() for table in opponents.values())
            keys = sorted({key[:2] for key in desc})
            state = {key: (opponents["v18"][(*key, absolute.BASELINE)][0], None) for key in keys}
            _, design = absolute.design_matrix(state, keys, desc, len(corpus.ACTIONS))
            learned = design @ coefficients
            for i, (arena, side) in enumerate(keys):
                _, family, _ = transfer.ARENA.fullmatch(arena).groups()
                approach = state[arena, side][0][10] >= 64
                available = [a for a in range(len(corpus.ACTIONS)) if desc[arena, side, a][0]]
                alternatives = [a for a in available if a != absolute.BASELINE]
                fixed = [a for a in fixed_ranks[approach] if a in alternatives][:2]
                ranked = sorted(alternatives, key=lambda a: (-learned[i, a], a))[:2]
                assert len(fixed) == len(ranked) == 2 and absolute.BASELINE in available
                traces, outcomes = {}, {}
                for opponent, table in opponents.items():
                    rows = [table[arena, side, a] for a in range(len(corpus.ACTIONS))]
                    assert all(row[0] == state[arena, side][0] for row in rows)
                    outcomes[opponent] = [row[1] for row in rows]
                    traces[opponent] = {a: row[2] for a, row in enumerate(rows)}
                branches = traces["v18"]
                root = branches[absolute.BASELINE]
                arms = (horizon.choose(root, fixed, branches, LATE),
                        horizon.choose(root, ranked, branches, LATE),
                        choose_with_two_opponents(traces, ranked),
                        horizon.choose(root, alternatives, branches, LATE))
                oracle = max(available, key=lambda a: (sum(y[a] for y in outcomes.values()), -a))
                actions = [absolute.BASELINE, *(a for a, _ in arms), oracle]
                costs = {name: ticks for name, (_, ticks) in zip(MODES[1:-1], arms, strict=True)}
                for name, ticks in costs.items():
                    work[name] += ticks
                shortlist[f"{absolute.ROSTERS[mixed]}/{arena}/{side}"] = dict(fixed=fixed, learned=ranked, ticks=costs)
                for opponent, labels in outcomes.items():
                    case = cases.setdefault((mixed, arena, opponent), dict(
                        seed=SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(family),
                        generation_seed=seed, mixed=mixed, arena=arena, roster=absolute.ROSTERS[mixed],
                        deployment="approach" if arena.startswith("approach") else "close",
                        family=family, opponent=opponent, states=[]))
                    case["states"].append(dict(side=side, actions=actions, outcomes=[labels[a] for a in actions]))
    assert len(cases) == 80 and all(len(case["states"]) == 2 for case in cases.values())
    return absolute.summarize(list(cases.values()), MODES, MODES[2:-1]), work, shortlist


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen opening transfer inputs differ from the request")
    ranks, coefficients = frozen_policy()
    controls = corpus.policies()
    jobs = [(seed, mixed, name) for seed in SEEDS for mixed in (False, True)
            for name in ("features", *corpus.OPPONENTS)]
    with ThreadPoolExecutor(max_workers=3) as pool:
        measured = list(pool.map(lambda job: measure(job, controls), jobs))
    report, work, shortlist = score({job: rows for job, _, rows in measured}, ranks, coefficients)
    result = dict(assets=frozen, seeds=SEEDS, modes=MODES, work=work, shortlist=shortlist,
                  tables=[dict(seed=seed, mixed=mixed, kind=kind, **metadata)
                          for (seed, mixed, kind), metadata, _ in measured], report=report)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    points = report["groups"]["opponent"]
    print(json.dumps({"objective": points["v18"]["learned-320"] - points["v18"]["fixed-320"],
                      "points": points, "work": work}), flush=True)


if __name__ == "__main__":
    main()
