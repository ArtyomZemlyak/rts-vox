"""Transfer frozen second-order gates using selective native labels on disjoint starts."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
fit = import_module("score-contact-followup-horizon-fit-v1")
horizons, model, audit = fit.horizons, fit.model, fit.audit
current, BASE = horizons.current, fit.BASE
SOURCE = horizons.LAB / "runs/rts-vox-slate-replication-v1/nodes/node_0/contact-slate-replication-index.json"
FITTED = horizons.LAB / "runs/rts-vox-followup-horizon-fit-v1/nodes/node_0" / fit.OUTPUT
OUTPUT = "contact-followup-horizon-transfer-index.json"
PHYSICAL = ("arena", "side", "first_tick", "first_action", "tick", "action", "features", "context")
MODES = (*fit.MODES, "fixed-160", "prior-160", "learned-80", "learned-320", "deferred-160")


def source_table(case):
    family, seed, _, opponent = model.paired.case_key(case)
    return SOURCE.parent / f"forecast-slate-batch-{family}-{seed}-{opponent}.tsv"


ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "fitted": FITTED, "scout": Path(horizons.__file__).resolve(),
          "selection": Path(fit.__file__).resolve(), "worker": horizons.WORKER, "older-fit": current.FITTED,
          "stock": current.contact.MODEL, "prior": current.followup.PRIOR, "training": fit.SOURCE,
          "audit": Path(audit.__file__).resolve(),
          **{path.name: path for path in map(source_table, json.loads(SOURCE.read_bytes())["cases"])}}


def nominate(case, side, options, prior, older):
    orders = {a: model.Order(model.forecast.interactions.expand(
        json.loads(row["features"]) + json.loads(row["context"])), 0.0, 0) for a, row in options.items()}
    battle = model.Battle("horizon-transfer", *model.paired.case_key(case), side, orders)
    choices = model.choices(battle.orders, prior, older["static"], older["gate"])
    return tuple(choices[name][0] for name in ("fixed-80", "prior-80", "direct-80"))


def compare(state, phase, labels, nominees, weights, fixed_index, first_index):
    selected = set(nominees) - {BASE}
    if set(labels) != selected | {BASE}:
        raise ValueError(f"Native replay missed a selected order on {state['side']}")
    traces, points = {}, {}
    for action, row in labels.items():
        if {key: row[key] for key in PHYSICAL} != phase[action]:
            raise ValueError(f"Scout and labeled order differ on {state['side']}/{action}")
        traces[action] = json.loads(row["preview_trace"])
        points[action] = int(row["win"])
        assert len(traces[action]) == (len(horizons.HORIZONS) if int(row["tick"]) >= 0 else 0)
    assert points[BASE] == state["outcomes"][first_index]
    fixed, prior, learned = nominees
    wide = horizons.select(selected, traces, 80)
    long = horizons.select({learned} - {BASE}, traces, 160)
    row = dict(state=dict(first_action=state["actions"][first_index], nominees=nominees), traces=traces)
    learnt = [(fit.select(row, h, weights[str(h)][name]), wide[1] if h == 80 else long[1])
              for name in ("nominated", "augmented") for h in fit.TRAIN_HORIZONS]
    extended = [horizons.select({a} - {BASE}, traces, h) for a, h in
                ((fixed, 160), (prior, 160), (learned, 80), (learned, 320))]
    deferred = horizons.select(selected, traces, 160) if tuple(row["state"]["first_action"]) == BASE else (BASE, (0, 0))
    trial = [wide, long, *learnt, *extended, deferred]
    work = [state["work"][fixed_index], state["work"][first_index]]
    for _, (root_ticks, candidate_ticks) in trial:
        cost = list(work[1])
        cost[0] += root_ticks
        cost[2] += candidate_ticks
        work.append(cost)
    outcomes = [state["outcomes"][fixed_index], points[BASE], *(points[a] for a, _ in trial)]
    return dict(side=state["side"], first_action=row["state"]["first_action"], nominees=nominees,
                actions=[BASE, BASE, *(a for a, _ in trial)], outcomes=outcomes, work=work)


def evaluate(case, prior, older, weights, fixed_index, first_index):
    family, seed, deployment, opponent = model.paired.case_key(case)
    name = f"followup-horizon-transfer-{family}-{seed}-{opponent}"
    scout, raw = Path(f"{name}-scout.tsv"), Path(f"{name}-label.tsv")
    reference = {state["side"]: state for state in case["states"]}
    first_keys = ":".join(",".join(map(str, reference[side]["actions"][first_index])) for side in current.SIDES)
    tail = [str(seed), "1", deployment, "--family", family, "--expanded-menu",
            f"--followup-after-order={current.followup.DELAY}", f"--followup-first-orders={first_keys}", "--followup-after-continue"]
    if case["mixed"]:
        tail.append("--mixed-armies")
    if opponent == "v18":
        tail.append("--self-play")
    prefix = [str(horizons.WORKER), "--probe-adaptive-contact", str(current.contact.MODEL)]
    stdout, scout_cpu = current.contact.run_worker([*prefix, str(scout), *tail, "--followup-features-only"],
                                                   scout.stem, threads=2)
    features = horizons.load_table(scout)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, features.values()))}"
    nominees = {side: nominate(case, side, features[side], prior, older) for side in current.SIDES}
    requested = ":".join(";".join(",".join(map(str, a)) for a in sorted(set(nominees[side]) - {BASE}))
                         for side in current.SIDES)
    stdout, label_cpu = current.contact.run_worker([*prefix, str(raw), *tail, "--followup-checkpoints=160,320",
                                                   f"--label-contact-orders={requested}"], raw.stem, threads=2)
    labels = horizons.load_table(raw)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, labels.values()))}"
    with source_table(case).open(newline="", encoding="utf-8") as file:
        earlier = {r["side"]: r for r in csv.DictReader(file, delimiter="\t") if int(r["policy"]) == first_index}
    states = []
    for side in current.SIDES:
        old, base = earlier[side], labels[side][BASE]
        assert (base["first_tick"], base["first_action"], base["win"], base["score"]) == (
            old["tick"], old["action"], old["win"], old["score"])
        states.append(compare(reference[side], features[side], labels[side], nominees[side],
                              weights, fixed_index, first_index))
    print(f"Completed {name} cpu_seconds={scout_cpu + label_cpu:.2f}", flush=True)
    return dict(family=family, seed=seed, deployment=deployment, mixed=case["mixed"], opponent=opponent,
                states=states, cpu_seconds={"scout": scout_cpu, "label": label_cpu},
                tables={p.name: model.paired.digest(p) for p in (scout, raw)})


def summarize(cases):
    states = [state for case in cases for state in case["states"]]
    return {name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)}


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: model.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late-horizon transfer assets differ from the request")
    train = json.loads(fit.SOURCE.read_bytes())["cases"]
    source = json.loads(SOURCE.read_bytes())
    cases = source["cases"]
    if len(cases) != 40 or {case["seed"] for case in train} & {case["seed"] for case in cases}:
        raise ValueError("Transfer needs 40 disjoint configurations")
    modes = tuple(source["policies"])
    audit.normalize(cases, modes)
    assets = (list(map(int, current.followup.PRIOR.read_text(encoding="ascii").strip().split(","))),
              json.loads(current.FITTED.read_bytes())["models"]["recorded"], json.loads(FITTED.read_bytes())["weights"],
              modes.index("fixed-three"), modes.index("ridge-slate"))
    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(lambda case: evaluate(case, *assets), cases))
    overall = summarize(results)
    comparisons = {name: audit.compare(results, name, "ridge-continue", MODES) for name in MODES}
    audit.adjust_holm({name: comparisons[name] for name in (*fit.MODES[4:], "learned-320")})
    strata = {field: {str(key): summarize([c for c in results if c[field] == key])
                      for key in sorted({c[field] for c in results})}
              for field in ("family", "deployment", "opponent", "mixed")}
    output = dict(assets=frozen, modes=MODES, games=2 * len(results), overall=overall, comparisons=comparisons, strata=strata,
                  cpu_seconds={name: sum(c["cpu_seconds"][name] for c in results) for name in ("scout", "label")}, cases=results)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["nominated-160"], "points": overall}), flush=True)


if __name__ == "__main__":
    main()
