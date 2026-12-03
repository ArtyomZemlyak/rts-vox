"""Measure whether a second order changes the preferred first order."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
second = import_module("score-contact-followup-two-finalists-v1")
ridge = import_module("score-contact-followup-ridge-menu-v1")
replay = import_module("score-contact-followup-actor-replay-v1")
phases, BASE, long, audit = second.phases, second.BASE, second.long, second.audit
LAB = long.LAB
FIRST = second.transfer.SOURCE
SEQUENCES = LAB / "runs/rts-vox-followup-two-finalists-v1/nodes/node_0" / second.OUTPUT
RECORDED = LAB / "runs/rts-vox-contact-recorded-followups-v1/nodes/node_0/contact-recorded-followups-index.json"
ASSETS = {"scorer": Path(__file__).resolve(), "first_policy": FIRST, "second_policy": SEQUENCES,
          "recorded": RECORDED, "second_policy_reader": second.ASSETS["scorer"],
          "selection": second.ASSETS["selection"], "reader": Path(ridge.__file__).resolve(),
          "worker": replay.WORKER, "stock": phases.ASSETS["stock"], "audit": second.ASSETS["audit"]}
OUTPUT = "contact-two-order-planning-index.json"
MODES = ("fixed-first", "learned-first", "fixed-sequence", "learned-sequence", "first-oracle", "sequence-oracle")


def recorded_audit():
    rows = []
    for case in json.loads(RECORDED.read_bytes())["cases"]:
        runs = [long.read_verified(RECORDED.parent / r["table"], r["sha256"]) for r in case["replays"]]
        if len(runs) != 2:
            continue
        for side in phases.SIDES:
            a, b = [t[side] for t in runs]
            if a[BASE]["first_action"] == b[BASE]["first_action"]:
                continue
            assert a[BASE]["first_tick"] == b[BASE]["first_tick"]
            values = [(int(t[BASE]["win"]), max(int(r["win"]) for r in t.values())) for t in (a, b)]
            immediate, possible = zip(*values, strict=True)
            rows.append(dict(seed=case["seed"], family=case["family"], opponent=case["opponent"], side=side,
                             immediate=immediate, possible=possible))
    return dict(games=len(rows), first_points=mean((max(r["immediate"]) + 1) / 2 for r in rows),
                second_from_initial_best=mean((max(v for i, v in zip(r["immediate"], r["possible"], strict=True)
                                                    if i == max(r["immediate"])) + 1) / 2 for r in rows),
                second_from_either=mean((max(r["possible"]) + 1) / 2 for r in rows),
                reversals=sum((r["immediate"][0] - r["immediate"][1]) * (r["possible"][0] - r["possible"][1]) < 0
                              for r in rows), cases=rows)


def prior_rows(case, fixed, learned):
    table = FIRST.parent / case["table"]
    assert long.paired.digest(table) == case["sha256"]
    with table.open(newline="", encoding="utf-8") as file:
        rows = csv.DictReader(file, delimiter="\t")
        return {(row["side"], int(row["policy"])): row for row in rows if int(row["policy"]) in (fixed, learned)}


def replay_fixed(case, initial):
    path = Path(f"first-fixed-second-{case['seed']}-{case['opponent']}.tsv")
    flags = ("--followup-fixed-routes=3", "--followup-checkpoints=160,320")
    labels, cpu = phases.run(case, path, initial, flags, True, worker=replay.WORKER)
    return labels, {path.name: long.paired.digest(path)}, cpu


def fixed_result(rows, expected):
    root = rows[BASE]
    assert (root["first_tick"], root["first_action"], root["win"], root["score"]) == (
        expected["tick"], expected["action"], expected["win"], expected["score"])
    decoded, routes = ridge.decode(rows)
    assert set(routes) == {a for a in rows if a[0] == 1} and len(routes) <= 3
    result, work, final = ridge.choose(decoded, routes, sorted(routes))
    return result, work, final, int(rows[result]["win"])


def evaluate(job, first_ids):
    (case, recent), (fixed, learned) = job, first_ids
    old = prior_rows(case, fixed, learned)
    state = {r["side"]: r for r in case["states"]}
    after = {r["side"]: r for r in recent["states"]}
    changed = {side for side in phases.SIDES if state[side]["actions"][fixed] != state[side]["actions"][learned]}
    first = {side: state[side]["actions"][fixed] for side in phases.SIDES}
    fixed_rows, tables, cpu = replay_fixed(case, first) if changed else ({}, {}, 0.0)
    current = second.MODES.index("fixed-160-2")
    continued = second.MODES.index("continue")
    out = []
    for side in phases.SIDES:
        first_state, current_state = state[side], after[side]
        initial = [first_state["outcomes"][fixed], first_state["outcomes"][learned]]
        first_work = [first_state["work"][fixed], first_state["work"][learned]]
        fixed_action, fixed_final, fixed_points = (tuple(current_state["actions"][current]),
                                                   current_state["finalists"][1], current_state["outcomes"][current])
        extra = [a - b for a, b in zip(current_state["work"][current], current_state["work"][continued], strict=True)]
        if fixed_rows:
            trial = fixed_result(fixed_rows[side], old[side, fixed])
            if side not in changed:
                assert trial == (fixed_action, extra, list(map(tuple, fixed_final)), fixed_points)
            fixed_action, extra, fixed_final, fixed_points = trial
        both = [fixed_points, current_state["outcomes"][current]]
        later = [a + b for a, b in zip(first_work[0], extra, strict=True)]
        work = [*first_work, later, current_state["work"][current]]
        first_oracle = int(initial[1] > initial[0])
        sequence_oracle = int(both[1] > both[0])
        out.append(dict(side=side, changed=side in changed, first_orders=[first_state["actions"][i] for i in first_ids],
                        actions=[BASE, BASE, fixed_action, current_state["actions"][current],
                                 BASE, [fixed_action, current_state["actions"][current]][sequence_oracle]],
                        outcomes=[*initial, *both, max(initial), max(both)],
                        work=[*work, work[first_oracle], work[2 + sequence_oracle]],
                        finalists=[fixed_final, current_state["finalists"][1]]))
    print(f"Completed {case['seed']}-{case['opponent']} changed={len(changed)} cpu_seconds={cpu:.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=out, tables=tables, cpu_seconds=cpu)


def summarize(results):
    audit.normalize(results, MODES)
    states = [state for case in results for state in case["states"]]
    comparisons = {f"{arm}/{base}": audit.compare(results, arm, base, MODES)
                   for arm, base in (("fixed-sequence", "fixed-first"), ("learned-sequence", "fixed-sequence"),
                                     ("learned-sequence", "learned-first"))}
    audit.adjust_holm(comparisons)
    return dict(games=len(states), changed=sum(s["changed"] for s in states),
                points={k: mean((s["outcomes"][i] + 1) / 2 for s in states) for i, k in enumerate(MODES)},
                ticks={k: sum(sum(s["work"][i][:3]) for s in states) for i, k in enumerate(MODES[:4])},
                fixed_beats_after_learned_first_win=sum(row["outcomes"][0] < row["outcomes"][1]
                                                        and row["outcomes"][2] > row["outcomes"][3] for row in states),
                learned_beats_after_fixed_first_win=sum(row["outcomes"][0] > row["outcomes"][1]
                                                        and row["outcomes"][2] < row["outcomes"][3] for row in states),
                tied_first_distinct_second=sum(row["changed"] and row["outcomes"][0] == row["outcomes"][1]
                                               and row["outcomes"][2] != row["outcomes"][3] for row in states),
                comparisons=comparisons)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen two-order planning inputs differ from the request")
    former = recorded_audit()
    initial = json.loads(FIRST.read_bytes())
    existing = json.loads(SEQUENCES.read_bytes())
    assert tuple(existing["modes"]) == second.MODES
    reference = {long.paired.case_key(c): c for c in initial["cases"]}
    work = [(reference[long.paired.case_key(c)], c) for c in existing["cases"]]
    assert len(work) == 40 and len({case["seed"] for case, _ in work}) == 20
    first_ids = tuple(initial["modes"].index(mode) for mode in ("fixed-three", "ridge-slate"))
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda job: evaluate(job, first_ids), work))
    summary = summarize(cases)
    report = dict(assets=frozen, modes=MODES, recorded=former, summary=summary, cases=cases,
                  cpu_seconds=sum(c["cpu_seconds"] for c in cases))
    Path(OUTPUT).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["points"]["sequence-oracle"], "points": summary["points"],
                      "recorded": {k: v for k, v in former.items() if k != "cases"},
                      "cpu_seconds": report["cpu_seconds"]}), flush=True)


if __name__ == "__main__":
    main()
