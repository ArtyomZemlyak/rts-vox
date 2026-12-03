"""Learn where to spend a fixed opening forecast budget on five RTS map families."""

import json
import os
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from tempfile import TemporaryDirectory

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
long = import_module("score-meta-opening-ridge-horizon-v1")
actors, baseline, direction = long.actors, long.baseline, long.direction
sparse, transfer, absolute = long.sparse, long.transfer, long.absolute
gate, ROOT, OPPONENTS = long.gate, long.ROOT, long.OPPONENTS
LAB, WORKER = direction.LAB, actors.WORKER
SOURCE = LAB / "runs/rts-vox-meta-ridge-horizon-v1/nodes/node_0" / long.OUTPUT
LABEL_OUTPUT = "meta-opening-budget-labels-index.json"
OUTPUT = "meta-opening-budget-router-index.json"
LABELS = LAB / "runs/rts-vox-meta-budget-labels-v1/nodes/node_0" / LABEL_OUTPUT
ASSETS = {**long.ASSETS, "scorer": Path(__file__).resolve(), "horizon_reader": long.ASSETS["scorer"],
          "recorded_late": SOURCE}
EARLY, LATE = 2, baseline.LATE
CONFIRM = LATE + 1
MODES = ("fixed-320", "fixed-160-400", "learned-branch", "learned-budget", "oracle")
MARGIN = 0.025


def archive():
    measured = json.loads(SOURCE.read_bytes())
    assert measured["assets"] == {k: transfer.digest(p) for k, p in long.ASSETS.items()}
    late = {(row["seed"], row["roster"], row["arena"], row["side"], int(action)): trace[:CONFIRM + 1]
            for row in measured["cases"] for action, trace in row["full_traces"].items()}
    labeled = json.loads(actors.SOURCE.read_bytes())
    assert labeled["assets"] == {k: transfer.digest(p) for k, p in baseline.ASSETS.items()}
    terminal = {}
    for info in labeled["tables"]:
        file = actors.SOURCE.parent / info["table"]
        assert transfer.digest(file) == info["sha256"]
        if file.name.startswith("sparse-opening-"):
            terminal[file.name] = sparse.load_rows(file)
    train = baseline.load(baseline.staged.SOURCE, direction.TRAIN_ARCHIVE, direction.AUXILIARY)
    held = baseline.load(baseline.staged.HELD, direction.HELD_ARCHIVE)
    return train, held, late, terminal


def physical_choices(row):
    traces, (_, a, b) = row["traces"], row["fixed"]
    root = {"trace": traces[ROOT]}
    ordered = sorted((a, b), key=lambda action: (-(gate.resolved(traces[action][EARLY]) == 1),
                                                 -gate.margin(root, {"trace": traces[action]}, EARLY), action))
    assert row["incumbent"] == long.select(traces, ordered, LATE)
    decided = [long.select(traces, [a], CONFIRM) for a in ordered]
    ticks = [traces[ROOT][CONFIRM][0] + traces[a][CONFIRM][0] + traces[b][EARLY][0]
             for a, b in (ordered, ordered[::-1])]
    choices, work = dict(zip(("main", "swap", "full"), (*decided, row["incumbent"]), strict=True)), dict(
        zip(("main", "swap", "full"), (*ticks, row["work"]), strict=True))
    assert all(0 <= t <= 960 for t in work.values())
    return ordered, choices, work


def collect(rows, paths, late_archive, terminal_archive):
    seed, mixed, roster = (rows[0][key] for key in ("seed", "mixed", "roster"))
    tables, counts = [], Counter()

    def replay(name, requests, options, opponent="v18"):
        plan = sparse.plan(Path(f"budget-{seed}-{roster}-{name}.tsv"), requests)
        measured, info = sparse.execute(seed, mixed, paths, f"budget-{name}",
                                        ("--meta-combined-orders", *direction.STUDY.flags, "--meta-action-table",
                                         f"--meta-order-plan={plan}", "--meta-order-plan-partial", *options),
                                        opponent, worker=WORKER, action_count=direction.STUDY.action_count)
        assert measured.keys() == {(*key, a) for key, actions in requests.items() for a in actions}
        tables.extend((dict(table=plan.name, sha256=transfer.digest(plan)), info))
        return measured

    with TemporaryDirectory(prefix="budget-router-", dir=LAB) as scratch:
        cache = Path(scratch) / "cache"
        preview = {}
        for row in rows:
            short = row["traces"]
            trace = {}
            for a in row["fixed"]:
                frames = late_archive.get((seed, roster, *row["key"], a))
                if frames is not None:
                    assert frames[:CONFIRM] == short[a]
                    counts["archived_previews"] += 1
                elif gate.resolved(short[a][LATE]) is not None:
                    frames = [*short[a], short[a][-1]]
                    counts["already_resolved_previews"] += 1
                else:
                    preview.setdefault(row["key"], []).append(a)
                    counts["simulated_previews"] += 1
                    continue
                trace[a] = frames
            row["previous"] = short
            row["traces"] = trace
        checkpoints = ",".join(map(str, long.CHECKPOINTS[:CONFIRM + 1]))
        extended = replay("preview", preview, ("--meta-order-preview", f"--meta-order-checkpoints={checkpoints}",
                                               f"--meta-order-save={cache}")) if preview else {}
        for row in rows:
            for a in preview.get(row["key"], ()):
                raw = extended[(*row["key"], a)]
                assert json.loads(raw["features"]) == row["original"]["context"]
                frames = json.loads(raw["phase_trace"])
                assert len(frames) == CONFIRM + 1 and frames[:CONFIRM] == row["previous"][a]
                row["traces"][a] = frames
            order, choices, work = physical_choices(row)
            row.update(nominees=order, choices=choices, forecast_ticks=work)

        for opponent in OPPONENTS:
            requests = {}
            old = terminal_archive.get(f"sparse-opening-{seed}-{roster}-decision-bottlenecks-{opponent}.tsv", {})
            for row in rows:
                key, existing = row["key"], row["known"][opponent]
                other = key[0], "Allied" if key[1] == "Enemy" else "Enemy"
                for a in sorted(set(row["choices"].values())):
                    if a in existing:
                        counts[f"{opponent}/prior"] += 1
                    elif (record := old.get((*key, a))) is not None:
                        assert json.loads(record["features"]) == row["original"]["context"]
                        existing[a] = int(record["win"])
                        counts[f"{opponent}/prior"] += 1
                    elif opponent == "v18" and (exact := gate.resolved(row["traces"][a][CONFIRM])) is not None:
                        existing[a] = exact
                        counts[f"{opponent}/resolved"] += 1
                    elif opponent == OPPONENTS[-1] and row["opponent_contexts"][other][10] < actors.paired.fresh.PRESSURE_DISTANCE:
                        existing[a] = row["known"]["salvo"][a]
                        counts[f"{opponent}/same-policy"] += 1
                    else:
                        requests.setdefault(key, []).append(a)
                        counts[f"{opponent}/simulated"] += 1
            if not requests:
                continue
            flags = (f"--meta-order-resume={cache}",) if opponent == "v18" and preview else ()
            records = replay(opponent, requests, flags, opponent)
            counts["reused_ticks"] += tables[-1].get("checkpoint_ticks_reused", 0)
            for row in rows:
                for a in requests.get(row["key"], ()):
                    record = records[(*row["key"], a)]
                    assert json.loads(record["features"]) == row["original"]["context"]
                    row["known"][opponent][a] = int(record["win"])
    packed = []
    for row in rows:
        packed.append(dict(seed=seed, roster=roster, family=row["family"], deployment=row["deployment"], key=row["key"],
                           nominees=row["nominees"], choices=row["choices"], forecast_ticks=row["forecast_ticks"],
                           context=row["original"]["context"], geometry=row["original"]["geometry"],
                           early={a: frames[:EARLY + 1] for a, frames in row["traces"].items()},
                           outcomes={mode: [row["known"][opp][a] for opp in OPPONENTS] for mode, a in row["choices"].items()}))
    cpu = sum(t.get("cpu_seconds", 0) for t in tables)
    print(json.dumps(dict(seed=seed, roster=roster, starts=len(rows), coverage=counts, cpu_seconds=cpu)), flush=True)
    return dict(rows=packed, tables=tables, counts=dict(counts), cpu_seconds=cpu)


def inputs(row):
    early = {int(a): trace for a, trace in row["early"].items()}
    context = np.asarray(row["context"])[[8, 9, 10, 20]] / 127
    scale = actors.horizon.pairwise.CANDIDATE_SCALES

    def signature(a):
        x, y = early[a][1:]
        root_x, root_y = early[ROOT][1:]
        geometry = np.clip(np.asarray(row["geometry"][str(a)]) / scale, 0, 1)
        current = np.asarray(baseline.staged.phases.observation(root_y, y))
        previous = np.asarray(baseline.staged.phases.observation(root_x, x))
        terminal = gate.resolved(y)
        return np.concatenate(([terminal == 1, terminal == -1], geometry, current, current - previous))

    a, b = row["nominees"]
    left, right = signature(a), signature(b)
    diff = right - left
    return (np.concatenate(([1], context, left, diff)),
            np.concatenate(([1], context, left, diff, np.abs(diff))))


def train(rows):
    seeds = [r["seed"] for r in rows]
    folds = ["full", *sorted(set(seeds))]
    selected = np.asarray([[f != seed for seed in seeds] for f in folds])
    masks = []
    for i, option in enumerate(("swap", "full")):
        x = np.stack([r["vectors"][i] for r in rows])
        target = np.asarray([(np.mean(r["outcomes"][option]) - np.mean(r["outcomes"]["main"])) / 2 for r in rows])
        penalty = np.eye(x.shape[1]) * 8
        penalty[0, 0] = 4
        masks.append((x, selected, target, penalty))
    solver = absolute.actor.fit.model.forecast.shortlist
    weights, timing = solver.fit(masks, True)
    return dict(zip(folds, zip(*weights, strict=True), strict=True)), timing


def pick(row, weights):
    swap, full = [float(x @ np.asarray(w) / absolute.VALUE_SCALE) for x, w in zip(row["vectors"], weights, strict=True)]
    branch = "swap" if swap >= MARGIN else "main"
    routed = "full" if full >= MARGIN and full > swap else branch
    truth = row["outcomes"]
    oracle = max(("main", "swap", "full"), key=lambda a: (sum(truth[a]), a == "main", -row["forecast_ticks"][a]))
    return "full", "main", branch, routed, oracle


def report(rows, chooser):
    cases, totals, schedules, improvements = [], Counter(), Counter(), Counter()
    for row in rows:
        selected = pick(row, chooser(row))
        for mode, option in zip(MODES, selected, strict=True):
            totals[mode] += row["forecast_ticks"][option]
            schedules[f"{mode}/{option}"] += 1
            delta = sum(row["outcomes"][option]) - sum(row["outcomes"]["main"])
            improvements[f"{mode}/{(delta > 0) - (delta < 0):+d}"] += 1
        for i, opponent in enumerate(OPPONENTS):
            truth = [row["outcomes"][a][i] for a in selected]
            cases.append(dict(seed=row["seed"], family=row["family"], deployment=row["deployment"], roster=row["roster"],
                              opponent=opponent, states=[dict(outcomes=truth)]))
    groups = {field: {key: absolute.points(group, MODES) for key, group in absolute.audit.grouped(cases, (field,)).items()}
              for field in ("family", "opponent", "deployment", "roster")}
    comparisons = {key: {mode: {control: absolute.audit.paired(group, mode, control, MODES) for control in MODES[:2]}
                         for mode in MODES[2:-1]}
                   for key, group in [("pooled", cases), *absolute.audit.grouped(cases, ("family",)).items()]}
    return dict(groups=groups, comparison=comparisons, forecast_ticks=dict(totals), schedules=dict(schedules),
                improvements=dict(improvements), points=absolute.points(cases, MODES))


def main():
    phase = sys.argv[2]
    assert phase in ("label", "fit")
    assets = ASSETS if phase == "label" else {**ASSETS, "labels": LABELS}
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in assets.items()}:
        raise ValueError("Frozen budget router inputs differ from the request")
    if phase == "label":
        train_groups, held_groups, late, terminal = archive()
        controls = actors.paired.create_controls(direction.STUDY.action_count)
        with ThreadPoolExecutor(max_workers=3) as pool:
            jobs = list(pool.map(lambda group: collect(group, controls, late, terminal), [*train_groups, *held_groups]))
        assert sum(len(job["rows"]) for job in jobs) == 480
        coverage = Counter()
        for job in jobs:
            coverage.update(job["counts"])
        data = dict(assets=frozen, jobs=jobs, coverage=dict(coverage), cpu_seconds=sum(j["cpu_seconds"] for j in jobs))
        Path(LABEL_OUTPUT).write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(dict(objective=480, coverage=coverage, cpu_seconds=data["cpu_seconds"])), flush=True)
        return
    label = json.loads(LABELS.read_bytes())
    assert label["assets"] == {k: v for k, v in frozen.items() if k != "labels"}
    for job in label["jobs"]:
        for table in job["tables"]:
            assert transfer.digest(LABELS.parent / table["table"]) == table["sha256"]
    samples = [row for job in label["jobs"] for row in job["rows"]]
    train_rows = [row for row in samples if row["seed"] in direction.TRAIN]
    held = [row for row in samples if row["seed"] in direction.HOLDOUT]
    assert len(train_rows) == len(held) == 240
    for row in samples:
        row["vectors"] = inputs(row)
    weights, timing = train(train_rows)
    training = report(train_rows, lambda row: weights[row["seed"]])
    result = report(held, lambda _: weights["full"])
    data = dict(assets=frozen, timing=timing, training=training, transfer=result, weights=weights["full"],
                informative={str(option): {family: sum(row["family"] == family and
                                                        sum(row["outcomes"][option]) != sum(row["outcomes"]["main"])
                                                        for row in train_rows) for family in transfer.FAMILIES}
                             for option in ("swap", "full")})
    Path(OUTPUT).write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=result["comparison"]["pooled"]["learned-budget"]["fixed-160-400"]["delta_points"],
                          matches=result["comparison"]["pooled"], points=result["points"], timing=timing)), flush=True)


if __name__ == "__main__":
    main()
