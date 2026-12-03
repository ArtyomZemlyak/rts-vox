"""Compare formation changes in the same 960-tick RTS opening budget."""

import json
import os
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
router = import_module("score-meta-opening-budget-router-v1")
direction, sparse, transfer, absolute = router.direction, router.sparse, router.transfer, router.absolute
paired, baseline, long = router.actors.paired, router.baseline, router.long
ROOT, OPPONENTS, GATE = router.ROOT, router.OPPONENTS, router.gate
EARLY, CONFIRM = router.EARLY, router.CONFIRM
WORKER = direction.LAB / "scoring/train_battle_meta_formation_options_v1.exe"
STOCK_ACTIONS = direction.STUDY.action_count
NAMES = ("covered", "approach", "volley", "withdraw")
COUNT = STOCK_ACTIONS + len(NAMES)
FLAGS = (*direction.STUDY.flags, "--meta-formation-options")
LABEL_OUTPUT = "meta-opening-formation-labels-index.json"
OUTPUT = "meta-opening-formations-index.json"
LABELS = direction.LAB / "runs/rts-vox-meta-formation-labels-v1/nodes/node_0" / LABEL_OUTPUT
ASSETS = {**router.ASSETS, "scorer": Path(__file__).resolve(), "router_reader": router.ASSETS["scorer"],
          "fixed_budget_labels": router.LABELS, "formation_worker": WORKER}
CONTROL = "fixed-160-400"
MODES = ("fixed-320", CONTROL, *NAMES, "geometry", "learned", "oracle")
ROLE_SCALE = np.asarray([600, 4, 2400, 1, 1, 4, 400, 4, 9600, 4])
MARGIN = 0.02


def sources():
    train, held, late, terminal = router.archive()
    budget = json.loads(router.LABELS.read_bytes())
    assert budget["assets"] == {k: transfer.digest(p) for k, p in router.ASSETS.items()}
    controls, additional = {}, {}
    for job in budget["jobs"]:
        for r in job["rows"]:
            controls[r["seed"], r["roster"], *r["key"]] = r
        seed, roster = job["rows"][0]["seed"], job["rows"][0]["roster"]
        for meta in job["tables"]:
            if "rows" in meta and meta["table"].endswith("-budget-preview.tsv"):
                path = router.LABELS.parent / meta["table"]
                assert transfer.digest(path) == meta["sha256"]
                for key, row in sparse.load_rows(path).items():
                    additional[(seed, roster, *key)] = json.loads(row["phase_trace"])
    groups = [*baseline.balanced_sample(train), *baseline.balanced_sample(held)]
    for group in groups:
        for row in group:
            major = row["seed"], row["roster"], *row["key"]
            control = controls[major]
            row["control"] = control
            for a in row["fixed"]:
                short = row["traces"][a]
                frames = late.get((*major, a)) or additional.get((*major, a))
                if frames is None:
                    assert GATE.resolved(short[-1]) is not None
                    frames = [*short, short[-1]]
                assert frames[:CONFIRM] == short and len(frames) == CONFIRM + 1
                row["traces"][a] = frames
            for mode, a in control["choices"].items():
                for i, opponent in enumerate(OPPONENTS):
                    assert row["known"][opponent].setdefault(a, control["outcomes"][mode][i]) == control["outcomes"][mode][i]
    return groups, terminal


def staged(traces, pair):
    root = {"trace": traces[ROOT]}
    first, second = sorted(pair, key=lambda a: (-(GATE.resolved(traces[a][EARLY]) == 1),
                                                -GATE.margin(root, {"trace": traces[a]}, EARLY), a))
    chosen = long.select(traces, (first,), CONFIRM)
    work = traces[ROOT][CONFIRM][0] + traces[first][CONFIRM][0] + traces[second][EARLY][0]
    assert work <= 960
    return chosen, work


def collect(rows, paths, terminal):
    seed, mixed, roster = (rows[0][key] for key in ("seed", "mixed", "roster"))
    tables, counts = [], Counter()

    def execute(name, flags, opponent="v18"):
        measured, info = sparse.execute(seed, mixed, paths, name, ("--meta-combined-orders", *FLAGS, *flags),
                                        opponent, worker=WORKER, action_count=COUNT)
        tables.append(info)
        return measured

    def replay(name, requests, flags, opponent="v18"):
        if not requests:
            return {}
        plan = sparse.plan(Path(f"formation-{seed}-{roster}-{name}.tsv"), requests)
        tables.append(dict(table=plan.name, sha256=transfer.digest(plan)))
        measured = execute(name, ("--meta-action-table", "--meta-order-plan-partial", f"--meta-order-plan={plan}", *flags), opponent)
        assert measured.keys() == {(*key, a) for key, actions in requests.items() for a in actions}
        return measured

    described = execute("features", ("--meta-order-features", "--meta-order-context"))
    preview_requests = {}
    for row in rows:
        key = row["key"]
        geometry = {a: json.loads(described[*key, a]["candidate_features"]) for a in range(COUNT)}
        assert json.loads(described[*key, ROOT]["features"]) == row["original"]["context"]
        assert all(geometry[a] == row["original"]["geometry"][str(a)] for a in range(STOCK_ACTIONS))
        options = {name: STOCK_ACTIONS + i for i, name in enumerate(NAMES) if geometry[STOCK_ACTIONS + i][0]}
        counts.update(options.keys())
        for name, a in options.items():
            moves, attacks = geometry[a][1], geometry[a][5]
            assert (moves == 0 and attacks == 2) if name == "volley" else moves > 0
        features = {a: json.loads(described[*key, a]["role_features"])
                    for a in (*row["fixed"], *options.values())}
        row.update(geometry=geometry, role_features=features, candidates=options)
        if options:
            preview_requests[key] = set(options.values())
    ticks = ",".join(map(str, long.CHECKPOINTS[:CONFIRM + 1]))
    preview = replay("formation-preview", preview_requests, ("--meta-order-preview", f"--meta-order-checkpoints={ticks}"))
    counts["preview_rows"] = len(preview)
    for row in rows:
        key, (_, a, b) = row["key"], row["fixed"]
        traces, control = row["traces"], row["control"]
        for option in row["candidates"].values():
            raw = preview[*key, option]
            assert json.loads(raw["features"]) == row["original"]["context"]
            trace = json.loads(raw["phase_trace"])
            assert len(trace) == CONFIRM + 1
            traces[option] = trace
        assert staged(traces, (a, b)) == (control["choices"]["main"], control["forecast_ticks"]["main"])
        plans = {f"{name}/{i}": (option, anchor) for name, option in row["candidates"].items() for i, anchor in enumerate((a, b))}
        row["slates"] = plans
        row["decisions"] = {name: staged(traces, pair) for name, pair in plans.items()}

    for i, opponent in enumerate(OPPONENTS):
        requests = {}
        archived = terminal.get(f"sparse-opening-{seed}-{roster}-decision-bottlenecks-{opponent}.tsv", {})
        for row in rows:
            key, known = row["key"], row["known"][opponent]
            other = key[0], "Allied" if key[1] == "Enemy" else "Enemy"
            actions = {a for a, _ in row["decisions"].values()}
            if i == 0:
                actions.update(row["candidates"].values())
            for a in sorted(actions):
                if a in known:
                    counts[f"{opponent}/prior"] += 1
                elif (raw := archived.get((*key, a))) is not None:
                    assert json.loads(raw["features"]) == row["original"]["context"]
                    known[a] = int(raw["win"])
                    counts[f"{opponent}/prior"] += 1
                elif i == 0 and (exact := GATE.resolved(row["traces"][a][CONFIRM])) is not None:
                    known[a] = exact
                    counts[f"{opponent}/resolved"] += 1
                elif opponent == OPPONENTS[-1] and row["opponent_contexts"][other][10] < paired.fresh.PRESSURE_DISTANCE:
                    known[a] = row["known"]["salvo"][a]
                    counts[f"{opponent}/same-policy"] += 1
                else:
                    requests.setdefault(key, []).append(a)
                    counts[f"{opponent}/simulated"] += 1
        replayed = replay(f"formation-{opponent}", requests, (), opponent)
        for row in rows:
            for a in requests.get(row["key"], ()):
                raw = replayed[*row["key"], a]
                assert json.loads(raw["features"]) == row["original"]["context"]
                row["known"][opponent][a] = int(raw["win"])
    results = []
    for row in rows:
        control = row["control"]
        actions = {name: a for name, (a, _) in row["decisions"].items()}
        outcomes = {name: [row["known"][opp][a] for opp in OPPONENTS] for name, a in actions.items()}
        outcomes.update({"fixed-320": control["outcomes"]["full"], CONTROL: control["outcomes"]["main"]})
        work = {name: n for name, (_, n) in row["decisions"].items()}
        work.update({"fixed-320": control["forecast_ticks"]["full"], CONTROL: control["forecast_ticks"]["main"]})
        results.append(dict(seed=seed, roster=roster, key=row["key"], family=row["family"], deployment=row["deployment"],
                            context=row["original"]["context"], geometry=row["geometry"], role_features=row["role_features"],
                            fixed=row["fixed"], candidates=row["candidates"], slates=row["slates"], actions=actions,
                            outcomes=outcomes, forecast_ticks=work,
                            raw_v18={name: row["known"]["v18"][a] for name, a in row["candidates"].items()}))
    cpu = sum(t.get("cpu_seconds", 0) for t in tables)
    print(json.dumps(dict(seed=seed, roster=roster, starts=len(rows), coverage=counts, cpu_seconds=cpu)), flush=True)
    return dict(rows=results, tables=tables, counts=dict(counts), cpu_seconds=cpu)


def inputs(row):
    context = np.asarray(row["context"])[[8, 9, 10, 18, 19, 20, 21]] / 127
    scale = router.actors.horizon.pairwise.CANDIDATE_SCALES

    def describe(a):
        g = np.asarray(row["geometry"][str(a)]) / scale
        r = np.asarray(row["role_features"][str(a)]) / ROLE_SCALE
        return np.clip(np.concatenate((g, r)), 0, 1)

    old = set(row["fixed"][1:])
    vectors = {}
    for name, (new, retained) in row["slates"].items():
        removed, = old - {retained}
        tag = np.asarray([name.startswith(k + "/") for k in NAMES], dtype=float)
        other = describe(retained)
        proposed, replaced = describe(new), describe(removed)
        vectors[name] = np.concatenate(([1], tag, context, other, proposed, proposed - replaced))
    return vectors


def fit(rows):
    examples = [(i, vector, (np.mean(row["outcomes"][name]) - np.mean(row["outcomes"][CONTROL])) / 2,
                 1 / len(row["features"]))
                for i, row in enumerate(rows) for name, vector in row["features"].items()]
    owners, x, target, mass = map(np.asarray, zip(*examples, strict=True))
    folds = ["full", *direction.TRAIN]
    by_seed = np.asarray([[key != r["seed"] for r in rows] for key in folds])[:, owners] * mass
    penalty = np.eye(x.shape[1]) * 6
    penalty[0, 0] = 4
    solver = absolute.actor.fit.model.forecast.shortlist
    solved, timing = solver.fit([(x, by_seed, target, penalty)], True)
    return dict(zip(folds, solved[0], strict=True)), dict(timing, examples=len(examples))


def pick(row, weights):
    def rank(name):
        new, anchor = row["slates"][name]
        a, b = [row["geometry"][str(i)] for i in (new, anchor)]
        return (-max(a[4], b[4]), -max(a[5], b[5]), a[3] + b[3], a[2] + b[2], name)

    choices = [min((name for name in row["slates"] if name.startswith(kind + "/")), key=rank, default=CONTROL)
               for kind in NAMES]
    geometry = min(row["slates"], key=rank, default=CONTROL)
    score = {name: float(vector @ np.asarray(weights) / absolute.VALUE_SCALE)
             for name, vector in row["features"].items()}
    best = min(score, key=lambda name: (-score[name], name), default=CONTROL)
    learned = best if score.get(best, 0) >= MARGIN else CONTROL
    oracle = max((CONTROL, *row["slates"]), key=lambda name: (sum(row["outcomes"][name]), name == CONTROL))
    return "fixed-320", CONTROL, *choices, geometry, learned, oracle


def report(rows, chooser):
    cases, totals, nominations, enacted, raw = [], Counter(), Counter(), Counter(), Counter()
    for row in rows:
        picks = pick(row, chooser(row))
        for mode, choice in zip(MODES, picks, strict=True):
            totals[mode] += row["forecast_ticks"][choice]
            label = choice.split("/")[0]
            nominations[f"{mode}/{label}"] += 1
            if choice in row["slates"] and row["actions"][choice] == row["slates"][choice][0]:
                enacted[f"{mode}/{label}"] += 1
        raw.update({kind: value > row["outcomes"][CONTROL][0] for kind, value in row["raw_v18"].items()})
        for i, opponent in enumerate(OPPONENTS):
            cases.append(dict(seed=row["seed"], family=row["family"], roster=row["roster"], opponent=opponent,
                              deployment=row["deployment"], states=[dict(outcomes=[row["outcomes"][name][i] for name in picks])]))
    groups = {field: {key: absolute.points(group, MODES) for key, group in absolute.audit.grouped(cases, (field,)).items()}
              for field in ("family", "opponent", "deployment", "roster")}
    comparisons = {key: {control: absolute.audit.paired(group, "learned", control, MODES)
                         for control in ("fixed-320", CONTROL, "geometry")}
                   for key, group in [("pooled", cases), *absolute.audit.grouped(cases, ("family",)).items()]}
    return dict(groups=groups, comparison=comparisons, forecast_ticks=dict(totals), nominated=dict(nominations),
                executed_variants=dict(enacted), direct_v18_improvements=dict(raw), points=absolute.points(cases, MODES))


def main():
    phase = sys.argv[2]
    assert phase in ("label", "fit")
    assets = ASSETS if phase == "label" else {**ASSETS, "formation_labels": LABELS}
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in assets.items()}:
        raise ValueError("Frozen formation inputs differ from the request")
    if phase == "label":
        jobs, terminal = sources()
        controls = paired.create_controls(COUNT)
        with ThreadPoolExecutor(max_workers=3) as pool:
            collected = list(pool.map(lambda group: collect(group, controls, terminal), jobs))
        counts = Counter()
        for result in collected:
            counts.update(result["counts"])
        cpu = sum(result["cpu_seconds"] for result in collected)
        assert sum(len(job["rows"]) for job in collected) == 120
        Path(LABEL_OUTPUT).write_text(json.dumps(dict(assets=frozen, jobs=collected, coverage=dict(counts), cpu_seconds=cpu),
                                               indent=2) + "\n", encoding="utf-8")
        print(json.dumps(dict(objective=sum(counts[k] for k in NAMES), coverage=counts, cpu_seconds=cpu)), flush=True)
        return
    labels = json.loads(LABELS.read_bytes())
    assert labels["assets"] == {k: v for k, v in frozen.items() if k != "formation_labels"}
    for job in labels["jobs"]:
        for table in job["tables"]:
            assert transfer.digest(LABELS.parent / table["table"]) == table["sha256"]
    samples = [r for job in labels["jobs"] for r in job["rows"]]
    training = [r for r in samples if r["seed"] in direction.TRAIN]
    held = [r for r in samples if r["seed"] in direction.HOLDOUT]
    assert len(training) == len(held) == 60
    for row in samples:
        row["features"] = inputs(row)
    weights, timing = fit(training)
    test = report(held, lambda _: weights["full"])
    output = dict(assets=frozen, training=report(training, lambda row: weights[row["seed"]]), transfer=test,
                  coverage=labels["coverage"], timing=timing, weights=weights["full"])
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=test["comparison"]["pooled"][CONTROL]["delta_points"],
                          matches=test["comparison"]["pooled"], points=test["points"], timing=timing)), flush=True)


if __name__ == "__main__":
    main()
