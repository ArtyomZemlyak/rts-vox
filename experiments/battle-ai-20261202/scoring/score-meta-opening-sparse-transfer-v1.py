"""Verify frozen RTS opening pairs against a new response using sparse native replays."""

import csv
import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean
from time import perf_counter

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
pair = import_module("score-meta-opening-pair-transfer-v1")
coverage, fresh, absolute, corpus, transfer = pair.coverage, pair.fresh, pair.absolute, pair.corpus, pair.transfer
WORKER = fresh.LAB / "scoring/train_battle_meta_sparse_opening_v1.exe"
ASSETS = {**pair.ASSETS, "scorer": Path(__file__).resolve(), "worker": WORKER,
          "pair_reader": Path(pair.__file__).resolve(), "stock": transfer.STOCK}
OUTPUT = "meta-opening-sparse-transfer-index.json"
SEEDS = (20264751, 20264752, 20264753, 20264754, 20264755, 20264756)
OPPONENTS = ("v18", "salvo")
MODES = ("v18", "fixed-320", "joint-320")
SALVO = corpus.ACTIONS.index("joint-salvo-live")
CHECKPOINTS = fresh.horizon.HORIZONS


def create_controls():
    paths = corpus.policies()
    stride = corpus.INPUTS + 1
    coefficients = [0] * (len(corpus.ACTIONS) * stride)
    coefficients[(SALVO + 1) * stride - 1] = 10000
    paths["salvo"] = Path("meta-opening-fixed-salvo.tsv")
    paths["salvo"].write_text(",".join(map(str, coefficients)), encoding="ascii")
    return paths


def load_rows(path):
    with path.open(newline="", encoding="utf-8") as file:
        rows = list(csv.DictReader(file, delimiter="\t"))
    indexed = {(r["arena"], r["side"], int(r["action"])): r for r in rows}
    assert len(indexed) == len(rows) and all(int(r["tick"]) == 0 for r in rows)
    return indexed


def plan(path, actions):
    with path.open("w", newline="", encoding="ascii") as file:
        writer = csv.writer(file, delimiter="\t", lineterminator="\n")
        writer.writerow(("arena", "side", "action"))
        for key in sorted(actions):
            writer.writerows((*key, a) for a in sorted(set(actions[key])))
    return path


def execute(seed, mixed, paths, name, options, opponent="v18", family=None, *,
            worker=WORKER, action_count=len(corpus.ACTIONS)):
    roster = absolute.ROSTERS[mixed]
    table = Path(f"sparse-opening-{seed}-{roster}-{name}.tsv")
    command = [str(worker), "--rollout-meta", str(paths["v18"]), str(paths[opponent]), str(table), "-",
               str(seed), "1", "0", str(transfer.STOCK), "--meta-order-actions",
               f"--meta-order-ticks={corpus.ORDER_TICKS}", *options]
    if mixed:
        command.append("--mixed-armies")
    if family:
        command.append(f"--meta-family={family}")
    wall = perf_counter()
    with subprocess.Popen(command, env={**os.environ, "RTS_ML_THREADS": "2"}, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as child:
        try:
            stdout, stderr = child.communicate(timeout=900)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate()
            raise
        prefix = "META_ORDER_FEATURES" if name == "features" else "META_ACTIONS"
        count = 4 if family else 20
        if child.returncode or stdout.strip() != f"{prefix} {count} {action_count}":
            raise RuntimeError(f"{table.stem}: {child.returncode}: {stdout[-400:]} {stderr[-800:]}")
        cpu = transfer.contact.cpu_time(child)
    rows = load_rows(table)
    for arena, side, action in rows:
        found = transfer.ARENA.fullmatch(arena)
        assert found and int(found[3]) == seed and found[2] in transfer.FAMILIES
        assert side in transfer.SIDES and 0 <= action < action_count
    metadata = dict(table=table.name, sha256=transfer.digest(table), rows=len(rows), cpu_seconds=cpu,
                    wall_seconds=perf_counter() - wall)
    for line in stderr.splitlines():
        if line.startswith("META_CHECKPOINT_WORK "):
            metadata["checkpoint_ticks_reused"] = int(line.split()[1])
    return rows, metadata


def propose(rows, ranks, coefficients):
    keys = sorted({key[:2] for key in rows})
    context = {key: json.loads(rows[(*key, absolute.BASELINE)]["features"]) for key in keys}
    descriptions = {key: json.loads(row["candidate_features"]) for key, row in rows.items()}
    assert len(rows) == len(keys) * len(corpus.ACTIONS)
    assert all(json.loads(row["features"]) == context[key[:2]] for key, row in rows.items())
    available = np.asarray([[descriptions[(*key, a)][0] for a in range(len(corpus.ACTIONS))] for key in keys], dtype=bool)
    states = {key: (context[key], None) for key in keys}
    _, geometry = absolute.design_matrix(states, keys, descriptions, len(corpus.ACTIONS))
    vectors, legal, _ = coverage.pair_design(geometry, states, keys, available,
                                             np.zeros((len(keys), len(OPPONENTS), len(corpus.ACTIONS))))
    learned = vectors @ coefficients
    pairs = {}
    for i, key in enumerate(keys):
        fixed = ranks[context[key][10] >= 64]
        options = np.flatnonzero(legal[i])
        pairs[key] = tuple(coverage.PAIRS[max(options, key=lambda a: (s[a], -a))] for s in (fixed, learned[i]))
    return context, pairs


def select(preview, context, pairs):
    expected = {(*key, a) for key, p in pairs.items() for a in {absolute.BASELINE, *p[0], *p[1]}}
    assert expected == preview.keys()
    traces = {}
    for key, row in preview.items():
        assert json.loads(row["features"]) == context[key[:2]]
        trace = json.loads(row["phase_trace"])
        assert len(trace) == len(CHECKPOINTS)
        assert all(len(entry) == 9 and 0 < entry[0] <= cap for entry, cap in zip(trace, CHECKPOINTS, strict=True))
        traces[key] = trace
    decisions = {}
    for key, (fixed, joint) in pairs.items():
        branches = {a: traces[(*key, a)] for a in {absolute.BASELINE, *fixed, *joint}}
        root = branches[absolute.BASELINE]
        options = [fresh.horizon.choose(root, p, branches, fresh.LATE) for p in (fixed, joint)]
        decisions[key] = dict(actions=[absolute.BASELINE, *(a for a, _ in options)],
                              work=[0, *(n for _, n in options)], candidates=[fixed, joint])
    return decisions


def resolved_outcomes(preview, decisions):
    observed = {}
    for key, decision in decisions.items():
        for action in set(decision["actions"]):
            trace = json.loads(preview[(*key, action)]["phase_trace"])
            outcome = fresh.extension.resolved(trace[fresh.LATE])
            if outcome is not None:
                observed[(*key, action)] = outcome
    return observed


def remaining_actions(decisions, known):
    # The current worker expects at least one requested action for each arena side.
    return {key: tuple(a for a in set(d["actions"]) if (*key, a) not in known) or (absolute.BASELINE,)
            for key, d in decisions.items()}


def run(job, paths, ranks, coefficients, reuse_preview=False):
    seed, mixed = job
    prefix = f"{seed}-{absolute.ROSTERS[mixed]}"
    descriptors, features = execute(seed, mixed, paths, "features", ("--meta-order-features", "--meta-order-context"))
    context, pairs = propose(descriptors, ranks, coefficients)
    preview_plan = plan(Path(f"preview-{prefix}.tsv"),
                        {key: (absolute.BASELINE, *fixed, *joint) for key, (fixed, joint) in pairs.items()})
    checkpoints = ",".join(map(str, CHECKPOINTS))
    preview, observations = execute(seed, mixed, paths, "preview",
                                    ("--meta-action-table", "--meta-order-preview",
                                     f"--meta-order-checkpoints={checkpoints}", f"--meta-order-plan={preview_plan}"))
    decisions = select(preview, context, pairs)
    terminal_plan = plan(Path(f"terminal-{prefix}.tsv"), {key: d["actions"] for key, d in decisions.items()})
    known = resolved_outcomes(preview, decisions)
    tables = {"features": features, "preview": observations}
    cases = {}
    for opponent in OPPONENTS:
        requested = {key: d["actions"] for key, d in decisions.items()}
        schedule = terminal_plan
        if reuse_preview and opponent == "v18":
            requested = remaining_actions(decisions, known)
            schedule = plan(Path(f"terminal-{prefix}-unresolved.tsv"), requested)
            tables["unresolved_plan"] = dict(table=schedule.name, sha256=transfer.digest(schedule))
        terminal, tables[opponent] = execute(seed, mixed, paths, opponent,
                                           ("--meta-action-table", f"--meta-order-plan={schedule}"), opponent)
        expect = {(*key, a) for key, actions in requested.items() for a in actions}
        assert terminal.keys() == expect
        for (arena, side), d in decisions.items():
            outcomes = {}
            for action in set(d["actions"]):
                key = arena, side, action
                if key in terminal:
                    row = terminal[key]
                    assert json.loads(row["features"]) == context[arena, side]
                    outcomes[action] = int(row["win"])
                    if opponent == "v18" and key in known:
                        assert outcomes[action] == known[key]
                else:
                    assert reuse_preview and opponent == "v18"
                    outcomes[action] = known[key]
            deployment, family, _ = transfer.ARENA.fullmatch(arena).groups()
            key = arena, opponent
            case = cases.setdefault(key, dict(
                seed=SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(family),
                generation_seed=seed, mixed=mixed, arena=arena, roster=absolute.ROSTERS[mixed],
                deployment="approach" if deployment == "approach" else "close", family=family,
                opponent=opponent, states=[]))
            y = [outcomes[a] for a in d["actions"]]
            assert all(value in (-1, 0, 1) for value in y)
            case["states"].append(dict(side=side, **d, outcomes=y))
    tables["preview_plan"] = dict(table=preview_plan.name, sha256=transfer.digest(preview_plan))
    tables["terminal_plan"] = dict(table=terminal_plan.name, sha256=transfer.digest(terminal_plan))
    print(json.dumps(dict(seed=seed, mixed=mixed, preview_rows=len(preview),
                          terminal_rows={name: tables[name]["rows"] for name in OPPONENTS},
                          cpu_seconds=sum(t.get("cpu_seconds", 0) for t in tables.values()))), flush=True)
    return dict(seed=seed, mixed=mixed, tables=tables, cases=list(cases.values()))


def summarize(jobs):
    cases = [case for result in jobs for case in result["cases"]]
    comparisons = {}
    work = dict.fromkeys(MODES, 0)
    for opponent in OPPONENTS:
        group = [c for c in cases if c["opponent"] == opponent]
        rows = [s for c in group for s in c["states"]]
        assert len(rows) == len(jobs) * 20
        if opponent == "v18":
            assert sum(s["outcomes"][0] for s in rows) == 0
            work = {mode: sum(s["work"][i] for s in rows) for i, mode in enumerate(MODES)}
        for a, b in ((2, 1), (2, 0), (1, 0)):
            comparisons[f"{opponent}/{MODES[a]}/{MODES[b]}"] = dict(
                **absolute.audit.paired(group, MODES[a], MODES[b], MODES),
                improved_games=sum(s["outcomes"][a] > s["outcomes"][b] for s in rows),
                regressed_games=sum(s["outcomes"][a] < s["outcomes"][b] for s in rows))
    absolute.audit.adjust_holm(comparisons)
    groups = {name: {key: absolute.points(rows, MODES) for key, rows in absolute.audit.grouped(cases, fields).items()}
              for name, fields in (("opponent", ("opponent",)), ("family", ("opponent", "family")),
                                   ("deployment", ("opponent", "deployment")), ("roster", ("opponent", "roster")))}
    return dict(groups=groups, comparisons=comparisons, work=work)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen sparse opening transfer inputs differ from the request")
    ranks, coefficients = pair.frozen_controls()
    assert set(SEEDS).isdisjoint((*corpus.SEEDS, *fresh.SEEDS))
    paths = create_controls()
    options = sys.argv[2:]
    assert options in ([], ["--reuse-preview-wdl"]), options
    reuse = bool(options)
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = list(pool.map(lambda job: run(job, paths, ranks, coefficients, reuse),
                             [(seed, mixed) for seed in SEEDS for mixed in (False, True)]))
    report = summarize(jobs)
    result = dict(assets=frozen, seeds=SEEDS, modes=MODES, opponents=OPPONENTS, jobs=jobs, report=report)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    points = report["groups"]["opponent"]
    print(json.dumps({"objective": mean(p["joint-320"] - p["fixed-320"] for p in points.values()), **report}),
          flush=True)


if __name__ == "__main__":
    main()
