"""Compare matched RTS orders that change the mover, waypoint or first shot."""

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
paired, baseline, horizon = direction.paired, router.baseline, router.actors.horizon
LAB, ROOT, OPPONENTS = direction.LAB, router.ROOT, router.OPPONENTS
WORKER = LAB / "scoring/train_battle_meta_role_variants_v1.exe"
STOCK_ACTIONS = direction.STUDY.action_count
FACTORS = ("mover", "waypoint", "target")
COUNT = STOCK_ACTIONS + 2 * len(FACTORS)
FLAGS = (*direction.STUDY.flags, "--meta-role-variants")
LABEL_OUTPUT = "meta-opening-role-labels-index.json"
OUTPUT = "meta-opening-role-variants-index.json"
LABELS = LAB / "runs/rts-vox-meta-role-labels-v1/nodes/node_0" / LABEL_OUTPUT
ASSETS = {**router.ASSETS, "scorer": Path(__file__).resolve(), "router_reader": router.ASSETS["scorer"],
          "fixed_budget_labels": router.LABELS, "role_worker": WORKER}
MODES = ("fixed-320", "fixed-160-400", "flank", *FACTORS, "geometry", "learned", "oracle")
MARGIN = 0.025


def match_key(row):
    return row["seed"], row["roster"], *row["key"]


def source_groups():
    train, held, _, terminal = router.archive()
    budget = json.loads(router.LABELS.read_bytes())
    assert budget["assets"] == {k: transfer.digest(p) for k, p in router.ASSETS.items()}
    controls = {match_key(row): row for job in budget["jobs"] for row in job["rows"]}
    assert len(controls) == 480
    result = []
    for groups in (train, held):
        half = baseline.balanced_sample(groups)
        for group in half:
            for row in group:
                row["control"] = controls[match_key(row)]
        result.extend(half)
    assert sum(map(len, result)) == 120
    return result, terminal


def lineup(row, geometry):
    state = row["original"]
    # Alternate the offered direction across entire generations before looking at outcomes.
    direction_indices = (0, 1) if row["seed"] % 2 else (1, 0)
    for side in direction_indices:
        parent = direction.LOADED[side]
        pair = tuple(state["pairs"][state["fixed"][side]])
        if parent in pair and geometry[parent][0]:
            anchor, = set(pair) - {parent}
            result = {"flank": parent}
            for i, factor in enumerate(FACTORS):
                variant = STOCK_ACTIONS + 2 * i + side
                if geometry[variant][0]:
                    result[factor] = variant
            return anchor, result, side
    return None, {}, None


def own_orders(raw):
    moves, attacks = json.loads(raw["opening_orders"])
    own = {unit[0] for unit in json.loads(raw["actor_frames"])[0][0]}
    return ({actor: (x, z) for actor, x, z in moves if actor in own},
            {actor: target for actor, target in attacks if actor in own})


def verify_variant(factor, parent_raw, variant_raw):
    moves, attacks = own_orders(parent_raw)
    changed_moves, changed_attacks = own_orders(variant_raw)
    assert len(moves) == len(changed_moves) == 1
    [(actor, point)], [(other, destination)] = list(moves.items()), list(changed_moves.items())
    if factor == "mover":
        assert actor != other and point == destination
    elif factor == "waypoint":
        assert actor == other and point != destination and attacks == changed_attacks
    else:
        assert factor == "target" and moves == changed_moves and attacks.keys() <= changed_attacks.keys()
        assert sum(attacks.get(a) != target for a, target in changed_attacks.items()) == 1


def collect(rows, controls, terminal):
    seed, mixed, roster = (rows[0][key] for key in ("seed", "mixed", "roster"))
    assets, counts = [], Counter()

    def execute(name, flags, opponent="v18"):
        measured, info = sparse.execute(seed, mixed, controls, name, ("--meta-combined-orders", *FLAGS, *flags),
                                        opponent, worker=WORKER, action_count=COUNT)
        assets.append(info)
        return measured

    def replay(name, requests, flags, opponent="v18"):
        if not requests:
            return {}
        plan = sparse.plan(Path(f"role-{seed}-{roster}-{name}.tsv"), requests)
        assets.append(dict(table=plan.name, sha256=transfer.digest(plan)))
        measured = execute(name, ("--meta-action-table", "--meta-order-plan-partial",
                                  f"--meta-order-plan={plan}", *flags), opponent)
        assert measured.keys() == {(*key, a) for key, actions in requests.items() for a in actions}
        return measured

    described = execute("features", ("--meta-order-features", "--meta-order-context"))
    preview_requests = {}
    for row in rows:
        key, original = row["key"], row["original"]
        geometry = {a: json.loads(described[*key, a]["candidate_features"]) for a in range(COUNT)}
        assert json.loads(described[*key, ROOT]["features"]) == original["context"]
        assert all(geometry[a] == original["geometry"][str(a)] for a in range(STOCK_ACTIONS))
        anchor, options, side = lineup(row, geometry)
        roles = {a: json.loads(described[*key, a]["role_features"]) for a in options.values()}
        row.update(anchor=anchor, options=options, offered=side, geometry=geometry, roles=roles)
        if options:
            assert options["flank"] in row["traces"] and anchor in row["traces"]
            counts[f"direction/{side}"] += 1
            counts.update(options.keys())
        if len(options) > 1:
            preview_requests[key] = set(options.values())
    ticks = ",".join(map(str, sparse.CHECKPOINTS))
    preview = replay("role-preview", preview_requests, ("--meta-order-preview", f"--meta-order-checkpoints={ticks}",
                                                       "--meta-order-actor-trace"))
    counts["preview_rows"] = len(preview)
    for row in rows:
        key, options = row["key"], row["options"]
        for kind, a in options.items():
            if key not in preview_requests:
                continue
            raw = preview[*key, a]
            assert json.loads(raw["features"]) == row["original"]["context"]
            trace = json.loads(raw["phase_trace"])
            if kind == "flank":
                assert trace == row["traces"][a]
            else:
                verify_variant(kind, preview[*key, options["flank"]], raw)
                row["traces"][a] = trace
        root = row["traces"][ROOT]
        decisions = {kind: horizon.choose(root, sorted((row["anchor"], a)), row["traces"], baseline.LATE)
                     for kind, a in options.items()}
        row["decisions"] = decisions

    for opponent in OPPONENTS:
        requests = {}
        index = f"sparse-opening-{seed}-{roster}-decision-bottlenecks-{opponent}.tsv"
        found = terminal.get(index, {})
        for row in rows:
            key, known = row["key"], row["known"][opponent]
            other = key[0], "Allied" if key[1] == "Enemy" else "Enemy"
            actions = {a for a, _ in row["decisions"].values()}
            if opponent == "v18":
                actions.update(row["options"].values())
            for a in sorted(actions):
                if a in known:
                    counts[f"{opponent}/prior"] += 1
                elif (record := found.get((*key, a))) is not None:
                    assert json.loads(record["features"]) == row["original"]["context"]
                    known[a] = int(record["win"])
                    counts[f"{opponent}/prior"] += 1
                elif opponent == "v18" and (exact := horizon.extension.resolved(row["traces"][a][baseline.LATE])) is not None:
                    known[a] = exact
                    counts[f"{opponent}/resolved"] += 1
                elif opponent == OPPONENTS[-1] and row["opponent_contexts"][other][10] < paired.fresh.PRESSURE_DISTANCE:
                    known[a] = row["known"]["salvo"][a]
                    counts[f"{opponent}/same-policy"] += 1
                else:
                    requests.setdefault(key, []).append(a)
                    counts[f"{opponent}/simulated"] += 1
        table = replay(f"role-{opponent}", requests, (), opponent)
        for row in rows:
            for a in requests.get(row["key"], ()):
                raw = table[*row["key"], a]
                assert json.loads(raw["features"]) == row["original"]["context"]
                row["known"][opponent][a] = int(raw["win"])

    values = []
    for row in rows:
        control = row["control"]
        outcomes = {kind: [row["known"][opp][a] for opp in OPPONENTS] for kind, (a, _) in row["decisions"].items()}
        outcomes.update({"fixed-320": control["outcomes"]["full"], "fixed-160-400": control["outcomes"]["main"]})
        work = {kind: n for kind, (_, n) in row["decisions"].items()}
        work.update({"fixed-320": control["forecast_ticks"]["full"], "fixed-160-400": control["forecast_ticks"]["main"]})
        assert all(0 <= n <= 960 for n in work.values())
        values.append(dict(key=row["key"], seed=seed, roster=roster, family=row["family"], deployment=row["deployment"],
                           anchor=row["anchor"], options=row["options"], geometry=row["geometry"], roles=row["roles"],
                           context=row["original"]["context"], offered=row["offered"],
                           decisions=row["decisions"], outcomes=outcomes, forecast_ticks=work,
                           raw_v18={kind: row["known"]["v18"][a] for kind, a in row["options"].items()}))
    cpu = sum(info.get("cpu_seconds", 0) for info in assets)
    print(json.dumps(dict(seed=seed, roster=roster, starts=len(rows), coverage=counts, cpu_seconds=cpu)), flush=True)
    return dict(rows=values, tables=assets, counts=dict(counts), cpu_seconds=cpu)


def inputs(row):
    if "flank" not in row["options"]:
        return {}
    scale = horizon.pairwise.CANDIDATE_SCALES
    descriptors = {int(a): np.clip(np.asarray(g) / scale, 0, 1) for a, g in row["geometry"].items()}
    context = np.asarray(row["context"])[[8, 9, 10, 18, 19, 20, 21]] / 127
    role_scale = np.asarray([600, 4, 2400, 1, 1, 4, 400, 4, 9600, 4])
    for a, feature in row["roles"].items():
        descriptors[int(a)] = np.concatenate((descriptors[int(a)], np.clip(np.asarray(feature) / role_scale, 0, 1)))
    flank = descriptors[row["options"]["flank"]]
    return {factor: np.concatenate(([1], np.eye(len(FACTORS))[i], context, flank, descriptors[row["options"][factor]] - flank))
            for i, factor in enumerate(FACTORS) if factor in row["options"]}


def train(rows):
    owners, x, target, mass = map(np.asarray, zip(*[(i, x, (np.mean(row["outcomes"][kind]) - np.mean(row["outcomes"]["flank"])) / 2,
                                                   1 / len(row["features"]))
                                                  for i, row in enumerate(rows) for kind, x in row["features"].items()],
                                                strict=True))
    folds = ["full", *direction.TRAIN]
    selected = np.asarray([[f != r["seed"] for r in rows] for f in folds])[:, owners] * mass
    penalty = np.eye(x.shape[1]) * 6
    penalty[0, 0] = 4
    solver = absolute.actor.fit.model.forecast.shortlist
    weights, timing = solver.fit([(x, selected, target, penalty)], True)
    return dict(zip(folds, weights[0], strict=True)), dict(timing, examples=len(target))


def pick(row, weights):
    options, outcomes = row["options"], row["outcomes"]
    default = "flank" if options else "fixed-320"
    direct = [factor if factor in options else default for factor in FACTORS]
    heuristic, learned = default, default
    if options:
        def rank(kind):
            _, moves, distance, exposed, shot, attacks, _, concentration = row["geometry"][str(options[kind])]
            return (-shot, exposed, distance, -attacks, -concentration, kind != "flank", kind)

        heuristic = min(options, key=rank)
        scores = {kind: float(x @ np.asarray(weights) / absolute.VALUE_SCALE) for kind, x in row["features"].items()}
        top = min(scores, key=lambda a: (-scores[a], a), default=default)
        if scores.get(top, 0) >= MARGIN:
            learned = top
    best = max((default, *options), key=lambda a: (sum(outcomes[a]), a == default, -row["forecast_ticks"][a]))
    return ("fixed-320", "fixed-160-400", default, *direct, heuristic, learned, best)


def report(rows, chooser):
    cases, totals, proposals, chosen = [], Counter(), Counter(), Counter()
    raw_effects = {factor: Counter() for factor in FACTORS}
    for row in rows:
        selected = pick(row, chooser(row))
        for mode, option in zip(MODES, selected, strict=True):
            totals[mode] += row["forecast_ticks"][option]
            proposals[f"{mode}/{option}"] += 1
            if option in FACTORS and row["decisions"][option][0] == row["options"][option]:
                chosen[f"{mode}/{option}"] += 1
        for i, opp in enumerate(OPPONENTS):
            cases.append(dict(seed=row["seed"], family=row["family"], roster=row["roster"], opponent=opp,
                              deployment=row["deployment"], states=[dict(outcomes=[row["outcomes"][a][i] for a in selected])]))
        for factor, counts in raw_effects.items():
            if factor not in row["raw_v18"]:
                continue
            gain = row["raw_v18"][factor] - row["raw_v18"]["flank"]
            counts[("improved" if gain > 0 else "regressed" if gain < 0 else "tied")] += 1
            counts["point_delta_twice"] += gain
    groups = {field: {key: absolute.points(group, MODES) for key, group in absolute.audit.grouped(cases, (field,)).items()}
              for field in ("family", "opponent", "deployment", "roster")}
    comparisons = {key: {control: absolute.audit.paired(group, "learned", control, MODES)
                         for control in ("fixed-320", "fixed-160-400", "flank", "geometry")}
                   for key, group in [("pooled", cases), *absolute.audit.grouped(cases, ("family",)).items()]}
    return dict(groups=groups, comparison=comparisons, forecast_ticks=dict(totals), nominated=dict(proposals),
                executed_variants=dict(chosen), raw_v18=raw_effects, points=absolute.points(cases, MODES))


def main():
    phase = sys.argv[2]
    assert phase in ("label", "fit")
    assets = ASSETS if phase == "label" else {**ASSETS, "role_labels": LABELS}
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in assets.items()}:
        raise ValueError("Frozen opening role inputs differ from the request")
    if phase == "label":
        groups, terminal = source_groups()
        controls = paired.create_controls(COUNT)
        with ThreadPoolExecutor(max_workers=3) as pool:
            jobs = list(pool.map(lambda group: collect(group, controls, terminal), groups))
        counts = Counter()
        for job in jobs:
            counts.update(job["counts"])
        cpu = sum(job["cpu_seconds"] for job in jobs)
        assert sum(len(job["rows"]) for job in jobs) == 120
        Path(LABEL_OUTPUT).write_text(json.dumps(dict(assets=frozen, jobs=jobs, coverage=dict(counts), cpu_seconds=cpu),
                                               indent=2) + "\n", encoding="utf-8")
        print(json.dumps(dict(objective=sum(counts[k] for k in FACTORS), coverage=counts, cpu_seconds=cpu)), flush=True)
        return
    data = json.loads(LABELS.read_bytes())
    assert data["assets"] == {k: v for k, v in frozen.items() if k != "role_labels"}
    for job in data["jobs"]:
        for table in job["tables"]:
            assert transfer.digest(LABELS.parent / table["table"]) == table["sha256"]
    samples = [row for job in data["jobs"] for row in job["rows"]]
    train_rows = [r for r in samples if r["seed"] in direction.TRAIN]
    held = [r for r in samples if r["seed"] in direction.HOLDOUT]
    assert len(train_rows) == len(held) == 60
    for row in samples:
        row["features"] = inputs(row)
    weights, timing = train(train_rows)
    training = report(train_rows, lambda row: weights[row["seed"]])
    test = report(held, lambda _: weights["full"])
    output = dict(assets=frozen, training=training, transfer=test, coverage=data["coverage"],
                  timing=timing, weights=weights["full"])
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=test["comparison"]["pooled"]["fixed-160-400"]["delta_points"],
                          matches=test["comparison"]["pooled"], points=test["points"], timing=timing)), flush=True)


if __name__ == "__main__":
    main()
