"""Replay frozen second-order candidates at several forecast horizons."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
current = import_module("score-contact-current-followup-v1")
model, audit = current.model, current.audit
LAB = current.LAB
SOURCE = LAB / "runs/rts-vox-current-followup-v1/nodes/node_0" / current.OUTPUT
WORKER = LAB / "scoring/train_battle_contact_followup_horizon_v1.exe"
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": current.contact.MODEL,
          "source": SOURCE, "replay": Path(current.__file__).resolve(), "audit": Path(audit.__file__).resolve()}
OUTPUT = "contact-followup-horizon-index.json"
BASE = current.BASE
HORIZONS = (80, 160, 320)
NOMINATORS = ("fixed", "prior", "learned")
MARGIN = model.forecast.trajectory.HEURISTIC_MARGIN
MODES = ("fixed-three", "ridge-continue", *(f"{name}-{h}" for name in NOMINATORS for h in HORIZONS),
         "wide-80", "wide-160", "deferred-160")


def load_table(path):
    states = {side: {} for side in current.SIDES}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            actions = states[row["side"]]
            key = tuple(json.loads(row["action"]))
            if key in actions:
                raise ValueError(f"Duplicated second order in {path}")
            actions[key] = row
    return states


def choose_set(row, previous):
    nominees = tuple(tuple(a) for a in row["checked"][2:5])
    base_win = int(previous[BASE]["win"])
    helping = {a for a, record in previous.items() if int(record["win"]) > base_win}
    # Keep one early-score leader for diagnostic comparisons even if no policy offered it.
    largest = min(previous, key=lambda a: (-float(previous[a]["preview_score"]), a != BASE, a))
    return nominees, (set(nominees) | helping | {largest}) - {BASE}


def read_traces(path, previous, wanted):
    measured = load_table(path)
    result = {}
    for side, rows in measured.items():
        if set(rows) != wanted[side] | {BASE}:
            raise ValueError(f"Missing second-order labels in {path}/{side}")
        result[side] = {}
        for action, row in rows.items():
            old = previous[side][action]
            if {k: v for k, v in row.items() if k != "preview_trace"} != old:
                raise ValueError(f"Native replay or 80-tick checkpoint differs in {path}/{side}/{action}")
            trace = json.loads(row["preview_trace"])
            if int(row["tick"]) < 0:
                assert action == BASE and not trace
            else:
                assert len(trace) == len(HORIZONS)
                assert all(len(frame) == 9 and 0 <= frame[0] <= horizon for frame, horizon in zip(trace, HORIZONS, strict=True))
                assert all(left[0] <= right[0] for left, right in zip(trace, trace[1:]))
                assert (trace[0][0], trace[0][-1]) == (int(row["preview_ticks"]), float(row["preview_score"]))
            result[side][action] = trace
    return result


def select(candidates, traces, horizon):
    if not candidates:
        return BASE, (0, 0)
    i = HORIZONS.index(horizon)
    reference = traces[BASE][i]
    best = min(candidates, key=lambda a: (-traces[a][i][-1], a))
    gain = round(traces[best][i][-1] - reference[-1], 6)
    cost = reference[0], sum(traces[a][i][0] for a in candidates)
    return (best if gain >= MARGIN else BASE), cost


def evaluate(case):
    family, seed, deployment, opponent = model.paired.case_key(case)
    reference = SOURCE.parent / case["table"]
    if model.paired.digest(reference) != case["sha256"]:
        raise ValueError(f"Second-order source hash differs for {reference}")
    prior = load_table(reference)
    nominees, wanted = {}, {}
    for row in case["states"]:
        side = row["side"]
        nominees[side], wanted[side] = choose_set(row, prior[side])
    first = {row["side"]: row["first_action"] for row in case["states"]}
    first_keys = ":".join(",".join(map(str, first[side])) for side in current.SIDES)
    second_keys = ":".join(";".join(",".join(map(str, a)) for a in sorted(wanted[side])) for side in current.SIDES)
    name = f"followup-horizon-{family}-{seed}-{opponent}"
    raw = Path(f"{name}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(current.contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--expanded-menu", f"--followup-after-order={current.followup.DELAY}",
               f"--followup-first-orders={first_keys}", "--followup-after-continue", "--followup-checkpoints=160,320",
               f"--label-contact-orders={second_keys}"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, elapsed = current.contact.run_worker(command, name, threads=2)
    traces = read_traces(raw, prior, wanted)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, traces.values()))}"
    states = []
    for row in case["states"]:
        side = row["side"]
        offers = nominees[side]
        shortlist = tuple(sorted(set(offers) - {BASE}))
        trial = [select((a,) if a != BASE else (), traces[side], horizon)
                 for a in offers for horizon in HORIZONS]
        trial.extend((select(shortlist, traces[side], 80), select(shortlist, traces[side], 160),
                      select(shortlist, traces[side], 160) if tuple(row["first_action"]) == BASE else (BASE, (0, 0))))
        work = [row["work"][0], row["work"][1]]
        for _, (root_ticks, candidate_ticks) in trial:
            cost = list(row["work"][1])
            cost[0] += root_ticks
            cost[2] += candidate_ticks
            work.append(cost)
        outcomes = [*row["outcomes"][:2], *(int(prior[side][a]["win"]) for a, _ in trial)]
        for i, old in zip((2, 5, 8), (2, 3, 4), strict=True):
            assert outcomes[i] == row["outcomes"][old] and trial[i - 2][0] == tuple(row["actions"][old])
            assert sum(work[i][:3]) == sum(row["work"][old][:3])
        assert all(sum(work[i][:3]) - sum(work[1][:3]) <= 320 for i in (3, 6, 9, 11))
        assert len(outcomes) == len(MODES)
        useful = {a for a, record in prior[side].items() if int(record["win"]) > row["outcomes"][1]}
        admitted = [sum(round(traces[side][a][i][-1] - traces[side][BASE][i][-1], 6) >= MARGIN for a in useful)
                    for i in range(len(HORIZONS))]
        states.append(dict(side=side, first_action=row["first_action"], second_tick=row["second_tick"],
                           nominees=offers, actions=[BASE, BASE, *(a for a, _ in trial)], outcomes=outcomes, work=work,
                           helpful=len(useful), helpful_admitted=admitted))
    print(f"Completed {name} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(family=family, seed=seed, deployment=deployment, mixed=case["mixed"], opponent=opponent,
                cpu_seconds=elapsed, table=raw.name, sha256=model.paired.digest(raw), states=states)


def summarize(cases):
    rows = [r for case in cases for r in case["states"]]
    return dict(games=len(rows), opportunities=sum(row["helpful"] > 0 for row in rows),
                admitted={h: sum(r["helpful_admitted"][i] > 0 for r in rows) for i, h in enumerate(HORIZONS)},
                points={name: mean((row["outcomes"][i] + 1) / 2 for row in rows) for i, name in enumerate(MODES)})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: model.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late-horizon assets differ from the request")
    references = json.loads(SOURCE.read_bytes())["cases"]
    assert len(references) == 40 and len({case["seed"] for case in references}) == 20
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(evaluate, references))
    overall = summarize(cases)
    comparisons = {name: audit.compare(cases, name, "ridge-continue", MODES) for name in MODES}
    equal_budget = {f"{name}-160": audit.compare(cases, f"{name}-160", "wide-80", MODES) for name in NOMINATORS}
    audit.adjust_holm(equal_budget)
    strata = {field: {str(key): summarize([c for c in cases if c[field] == key])
                      for key in sorted({c[field] for c in cases})}
              for field in ("family", "deployment", "opponent", "mixed")}
    output = dict(assets=frozen, horizons=HORIZONS, overall=overall, comparisons=comparisons, equal_budget=equal_budget,
                  strata=strata, cpu_seconds=sum(case["cpu_seconds"] for case in cases), cases=cases)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["learned-160"], **overall}), flush=True)


if __name__ == "__main__":
    main()
