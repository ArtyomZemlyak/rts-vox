"""Diagnose late RTS outcomes and compare reallocating the existing extension budget."""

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

sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-pair-pool-transfer-v1")
after, pool = transfer.after, transfer.pool
conflict, forecast, paired = pool.conflict, pool.forecast, pool.paired
contact = conflict.contact
WORKER = contact.LAB / "scoring/train_battle_contact_slate_fill_v1.exe"
SOURCES = {"recent": pool.RECENT, "ridge": transfer.LABELS}
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(),
          "transfer": Path(transfer.__file__).resolve(), "after": Path(after.__file__).resolve(),
          "pool": Path(pool.__file__).resolve(), "after-fit": transfer.AFTER_FIT,
          "pair-fit": transfer.FIT, "ridge-fit": transfer.ASSETS["ridge"],
          "prior": transfer.ASSETS["prior"], **SOURCES}
OUTPUT = "contact-extended-branch-index.json"
CHECKPOINTS = (40, 80, 160, 240, 320, 400, 480, 560, 640, 720, 4294967295)
MARGIN = forecast.trajectory.HEURISTIC_MARGIN
BASE = paired.BASE


def sources():
    selection = {"recent": {20264026, 20264028, 20264029}, "ridge": {20264069, 20264075}}
    for role, path in SOURCES.items():
        rows = [case for case in json.loads(path.read_bytes())["cases"] if case["seed"] in selection[role]]
        assert len(rows) == 2 * len(selection[role])
        for case in rows:
            yield path.parent, case


def repeat(job):
    root, case = job
    expected = paired.read_table(root / case["table"], case)
    family, seed, deployment, opponent = paired.case_key(case)
    path = Path(f"extended-{family}-{seed}-{opponent}.tsv")
    offsets = ",".join(map(str, CHECKPOINTS))
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--label-paired-moves", "--contact-context",
               f"--preview-checkpoints={offsets}", "--preview-exchange"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, path.stem, threads=2)
    observed = {side: {} for side in expected}
    old_offsets = [CHECKPOINTS.index(i) for i in (40, 80, 160, 320, CHECKPOINTS[-1])]
    ticks = {row["side"]: row["tick"] for row in case["states"]}
    prefix = "approach" if deployment == "approach" else "generated"
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            side = row["side"]
            order = tuple(json.loads(row["action"]))
            trace = json.loads(row["trajectory"])
            exchange = json.loads(row["exchange"])
            assert row["arena"] == f"{prefix}_{family}_{seed}_00" and int(row["tick"]) == ticks[side]
            assert order not in observed[side] and order in expected[side]
            assert len(trace) == len(exchange) == len(CHECKPOINTS)
            assert all(len(frame) == 8 for frame in trace) and all(len(frame) == 12 for frame in exchange)
            old = expected[side][order]
            assert old.outcome == int(row["win"]) and [trace[i] for i in old_offsets] == old.trajectory
            observed[side][order] = (trace, exchange)
    assert all(orders.keys() == expected[side].keys() for side, orders in observed.items())
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, observed.values()))}"
    return case, expected, observed, dict(table=path.name, sha256=paired.digest(path), cpu_seconds=cpu)


def game(case, side, expected):
    family, seed, deployment, opponent = paired.case_key(case)
    return pool.swap.Battle("diagnostic", family, seed, deployment, opponent, side,
                            {a: (row.features,) for a, row in expected.items() if a[0] in range(3)},
                            tuple(sorted(a for a in expected if a[0] == 4)),
                            {a: (row.outcome + 1) / 2 for a, row in expected.items()},
                            {a: row.trajectory[:3] for a, row in expected.items()},
                            {a: row.trajectory[3:4] for a, row in expected.items()})


def realloc(battle, offered, traces, coefficients):
    old = forecast.select_action(offered, battle.short, battle.long) or BASE
    selected = forecast.trajectory.heuristic_choice(offered, battle.short)
    decisions = dict(heuristic=old, long_score=old, long_learned=old)
    candidates = []
    if selected is None and min(traces[BASE][0][2][3:5]) > 0:
        start = traces[BASE][0][2][-1]
        candidates = [a for a in offered if min(traces[a][0][2][3:5]) > 0
                      and -MARGIN <= traces[a][0][2][-1] - start < MARGIN]
    if not candidates:
        return decisions, [], None, battle.points[old]
    # The current extension costs one control and one branch per candidate, each 160 additional ticks.
    # Split exactly that planned budget over one control and one chosen branch.
    offset = 160 + 80 * (1 + len(candidates))
    index = CHECKPOINTS.index(offset)
    reference = traces[BASE][0][index][-1]

    def score(order):
        return traces[order][0][2][-1]

    def learned(order):
        return float(after.encode(traces[order][0][:3]) @ coefficients)

    passing = [a for a in candidates if traces[a][0][index][-1] - reference >= MARGIN]
    for name, estimate in (("long_score", score), ("long_learned", learned)):
        proposed = min(candidates, key=lambda a: (-estimate(a), a))
        decisions[name] = proposed if proposed in passing else BASE
    ceiling = max(battle.points[a] for a in (*passing, BASE))
    return decisions, candidates, offset, ceiling


def assess(case, expected, observed, prior, ridge, refit, expanded, after_fit):
    results = []
    for side, rows in expected.items():
        state = game(case, side, rows)
        slate = pool.score(pool.build(state, prior), ridge, refit, expanded)
        happened = observed[side]
        base = happened[BASE][0]
        branches = {}
        for policy in ("ridge-slate", "expanded-refit"):
            offered = slate["choices"][policy]
            decisions, eligible, offset, ceiling = realloc(state, offered, happened, after_fit)
            branches[policy] = dict(orders=offered, actions=decisions,
                                    points={mode: state.points[order] for mode, order in decisions.items()},
                                    extended=eligible, planned_long_horizon=offset, oracle_with_same_budget=ceiling)
        late = []
        for order, outcome in sorted(state.points.items()):
            if outcome <= state.points[BASE]:
                continue
            trace, exchange = happened[order]
            if trace[4][-1] - base[4][-1] >= MARGIN:
                continue
            gains = [round(point[-1] - previous[-1], 6) for point, previous in zip(trace, base, strict=True)]
            late.append(dict(action=order, points=outcome, first_visible=next(
                (h for h, gain in zip(CHECKPOINTS, gains, strict=True) if gain >= MARGIN), None),
                             gains=gains, exchange_160=exchange[2], exchange_320=exchange[4]))
        results.append(dict(side=side, baseline_points=state.points[BASE], branches=branches, late=late))
    return results


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late forecast assets differ from the request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    ridge = json.loads(ASSETS["ridge-fit"].read_bytes())["weights"]["ridge-slate"]
    weights = json.loads(ASSETS["pair-fit"].read_bytes())["weights"]
    after_fit = json.loads(ASSETS["after-fit"].read_bytes())["weights"]["paired"]
    cases = []
    with ThreadPoolExecutor(max_workers=3) as workers:
        for case, expected, observed, artifact in workers.map(repeat, sources()):
            states = assess(case, expected, observed, prior, ridge, weights["ridge-refit"], weights["expanded-refit"], after_fit)
            record = {key: case[key] for key in ("family", "seed", "deployment", "mixed", "opponent")}
            cases.append(dict(**record, **artifact, states=states))
            print(f"Completed {artifact['table']} cpu_seconds={artifact['cpu_seconds']:.2f}", flush=True)
    rows = [row for case in cases for row in case["states"]]
    report = {}
    for label in ("ridge-slate", "expanded-refit"):
        groups = [row["branches"][label] for row in rows]
        report[label] = dict(points={mode: mean(row["points"][mode] for row in groups) for mode in groups[0]["points"]},
                             ceiling=mean(row["oracle_with_same_budget"] for row in groups),
                             extended_states=sum(bool(row["extended"]) for row in groups))
    late = [order for row in rows for order in row["late"]]
    result = dict(assets=frozen, checkpoints=CHECKPOINTS, states=len(rows), report=report,
                  late_orders=len(late), unobserved_advantage=sum(row["first_visible"] is None for row in late), cases=cases)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"late_orders": len(late), "states": len(rows), "report": report,
                      "diagnostic_reallocated_points": report["expanded-refit"]["points"]["long_learned"]}),
          flush=True)


if __name__ == "__main__":
    main()
