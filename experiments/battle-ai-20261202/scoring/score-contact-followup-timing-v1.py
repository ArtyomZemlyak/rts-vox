"""Compare matched second-order searches when the reassessment is delayed."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
plan = import_module("score-contact-two-order-planning-v1")
phases, BASE, long, audit = plan.phases, plan.BASE, plan.long, plan.audit
FIRST, SEQUENCES = plan.FIRST, plan.SEQUENCES
EARLY, LATE = phases.current.followup.DELAY, 120
ASSETS = {"scorer": Path(__file__).resolve(), "first_policy": FIRST, "second_policy": SEQUENCES,
          "early_previews": plan.second.SOURCE, "plan_reader": plan.ASSETS["scorer"],
          **{key: plan.ASSETS[key] for key in ("selection", "reader", "worker", "stock", "audit")}}
OUTPUT = "contact-followup-timing-index.json"
MODES = ("continue", f"delay-{EARLY}", f"delay-{LATE}", "timing-oracle")


def later(case, first):
    family, seed, deployment, mixed, opponent = (case[k] for k in phases.KEYS)
    path = Path(f"timing-{LATE}-{seed}-{opponent}.tsv")
    keys = ":".join(",".join(map(str, first[side])) for side in phases.SIDES)
    args = [str(plan.replay.WORKER), "--probe-adaptive-contact", str(phases.ASSETS["stock"]), str(path),
            str(seed), "1", deployment, "--family", family, "--expanded-menu",
            f"--followup-after-order={LATE}", f"--followup-first-orders={keys}", "--followup-after-continue",
            "--followup-fixed-routes=3", "--followup-checkpoints=160,320"]
    if mixed:
        args.append("--mixed-armies")
    if opponent == "v18":
        args.append("--self-play")
    stdout, cpu = phases.current.contact.run_worker(args, path.stem, threads=2)
    records = phases.horizons.load_table(path)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, records.values()))}"
    return records, {path.name: long.paired.digest(path)}, cpu


def early_ticks(case):
    archive = plan.second.SOURCE
    data = case["tables"]
    filename, = (name for name in data if name.endswith("-preview.tsv"))
    prior = long.read_verified(archive.parent / filename, data[filename])
    return {side: int(prior[side][BASE]["tick"]) for side in phases.SIDES}


def evaluate(job, first_index):
    case, known, earlier = job
    reference = plan.prior_rows(case, first_index, first_index)
    first = {side: json.loads(reference[side, first_index]["action"]) for side in phases.SIDES}
    records, hashes, cpu = later(case, first)
    before = early_ticks(earlier)
    states = []
    for row in known["states"]:
        side = row["side"]
        rows = records[side]
        after = int(rows[BASE]["tick"])
        expected = reference[side, first_index]
        if after >= 0:
            assert after >= int(expected["tick"]) + LATE
        order, work, final, points = plan.fixed_result(rows, expected)
        unchanged = plan.second.MODES.index("continue")
        old = plan.second.MODES.index("fixed-160-2")
        early_outcome = row["outcomes"][old]
        assert row["outcomes"][unchanged] == int(rows[BASE]["win"])
        late_work = [a + b for a, b in zip(row["work"][unchanged], work, strict=True)]
        best = points > early_outcome
        states.append(dict(side=side, first_action=first[side], second_tick=[before[side], after],
                           actions=[BASE, row["actions"][old], order, order if best else row["actions"][old]],
                           work=[row["work"][unchanged], row["work"][old], late_work,
                                 late_work if best else row["work"][old]],
                           outcomes=[row["outcomes"][unchanged], early_outcome, points, max(early_outcome, points)],
                           finalists=final))
    print(f"Completed {case['seed']}-{case['opponent']} delay={LATE} cpu_seconds={cpu:.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, tables=hashes, cpu_seconds=cpu)


def summarize(results):
    audit.normalize(results, MODES)
    states = [state for case in results for state in case["states"]]
    return dict(games=len(states), second_decisions=[sum(s["second_tick"][i] >= 0 for s in states) for i in (0, 1)],
                points={k: mean((s["outcomes"][i] + 1) / 2 for s in states) for i, k in enumerate(MODES)},
                forecast_ticks={k: sum(sum(s["work"][i][:3]) for s in states) for i, k in enumerate(MODES[:3])},
                family={kind: {k: audit.compare(rows, k, MODES[1], MODES)["points"][k] for k in MODES}
                        for kind, rows in audit.grouped(results, ("family",)).items()},
                comparison=audit.compare(results, MODES[2], MODES[1], MODES))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen follow-up timing inputs differ from the request")
    initial = json.loads(FIRST.read_bytes())
    known = json.loads(SEQUENCES.read_bytes())["cases"]
    prior = json.loads(plan.second.SOURCE.read_bytes())["cases"]
    initial_cases = {long.paired.case_key(c): c for c in initial["cases"]}
    earlier_cases = {long.paired.case_key(c): c for c in prior}
    work = [(initial_cases[long.paired.case_key(c)], c, earlier_cases[long.paired.case_key(c)]) for c in known]
    assert len(work) == 40 and len({c["seed"] for c in known}) == 20
    first = initial["modes"].index("ridge-slate")
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda job: evaluate(job, first), work))
    summary = summarize(cases)
    result = dict(assets=frozen, modes=MODES, delays=[EARLY, LATE], summary=summary, cases=cases,
                  cpu_seconds=sum(c["cpu_seconds"] for c in cases))
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["points"][MODES[2]], "points": summary["points"],
                      "cpu_seconds": result["cpu_seconds"]}), flush=True)


if __name__ == "__main__":
    main()
