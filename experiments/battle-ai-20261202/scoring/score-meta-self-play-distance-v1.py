"""Verify a distance-gated, one-decision self-play controller on fresh maps."""

import csv
import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-meta-self-play-transfer-v1")
contact, audit = transfer.contact, transfer.audit
ASSETS = {"scorer": Path(__file__).resolve(), **{
    "transfer_reader" if name == "scorer" else name: path for name, path in transfer.ASSETS.items()
}}
OUTPUT = "meta-self-play-distance-index.json"
SEEDS = (20264721, 20264722, 20264723)
MODES = ("v18", "distance-targets", "distance-selfplay")
DISTANCE = 10
TIE_SCALE = 127
GATE = -1_000_000
TARGETS = 1


def create_policies():
    frozen = list(map(int, transfer.POLICY.read_text(encoding="ascii").strip().split(",")))
    assert len(frozen) == transfer.FIXED_V18 * transfer.WIDTH
    gate = [0] * transfer.WIDTH
    gate[DISTANCE], gate[-1] = GATE, -GATE // 2
    fixed = [[0] * transfer.INPUTS + [transfer.BLOCKED] for _ in range(transfer.FIXED_V18)]
    fixed[TARGETS][-1] = 0
    stock = [0] * ((transfer.FIXED_V18 + 1) * transfer.WIDTH)
    stock[-1] = -GATE
    candidates = (stock, [w for row in fixed for w in row] + gate, frozen + gate)
    paths = {}
    for mode, weights in zip(MODES, candidates, strict=True):
        path = Path(f"meta-distance-policy-{mode}.tsv")
        path.write_text(",".join(map(str, weights)), encoding="ascii")
        paths[mode] = path
    return paths


def initial_samples(path, matches, policy):
    values = list(map(int, policy.read_text(encoding="ascii").split(",")))
    weights = [values[i:i + transfer.WIDTH] for i in range(0, len(values), transfer.WIDTH)]
    states = {}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["arena"], row["side"]
            state = json.loads(row["features"])
            assert key not in states and int(row["tick"]) == 0 and int(row["reward"]) == matches[key]
            assert len(state) == transfer.INPUTS and all(type(v) is int and 0 <= v <= 127 for v in state)
            scores = [TIE_SCALE * w[-1] + sum(a * b for a, b in zip(w[:-1], state, strict=True)) for w in weights]
            action = int(row["action"])
            assert action == max(range(len(scores)), key=scores.__getitem__)
            states[key] = dict(distance=state[DISTANCE], action=action, features=state)
    assert states.keys() == matches.keys()
    return states


def run(job, paths):
    seed, mixed, mode = job
    stem = f"meta-distance-{seed}-{'mixed' if mixed else 'standard'}-{mode}"
    report, trace = Path(f"{stem}.csv"), Path(f"{stem}.tsv")
    command = [str(transfer.WORKER), "--rollout-meta", str(paths[mode]), str(paths["v18"]), str(trace),
               str(report), str(seed), "1", "0", *map(str, transfer.PACKS), "--meta-opening-only"]
    if mixed:
        command.append("--mixed-armies")
    with subprocess.Popen(command, env={**os.environ, "RTS_ML_THREADS": "2"}, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as child:
        try:
            stdout, stderr = child.communicate(timeout=900)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate()
            raise
        if child.returncode or stdout.strip() != "Completed 20 mirrored matches":
            raise RuntimeError(f"{stem}: {child.returncode}: {stdout[-400:]} {stderr[-800:]}")
        elapsed = contact.cpu_time(child)
    matches = transfer.read_matches(report, seed)
    samples = initial_samples(trace, matches, paths[mode])
    print(f"Completed {stem} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(seed=seed, mixed=mixed, mode=mode, matches=matches, samples=samples, cpu_seconds=elapsed,
                tables={p.name: transfer.digest(p) for p in (report, trace)})


def combine(results):
    batches = {}
    for row in results:
        batches.setdefault((row["seed"], row["mixed"]), {})[row["mode"]] = row
    cases = []
    for (seed, mixed), arms in batches.items():
        assert set(arms) == set(MODES)
        expected = arms["v18"]["matches"]
        assert all(r["matches"].keys() == expected.keys() for r in arms.values())
        for arena in sorted({a for a, _ in expected}):
            fields = transfer.ARENA.fullmatch(arena)
            family = fields[2]
            cluster = SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(family)
            deployment = "approach" if fields[1] == "approach" else "close"
            states = []
            for side, opposite in zip(transfer.SIDES, reversed(transfer.SIDES), strict=True):
                key = arena, side
                assert expected[key] == -expected[arena, opposite]
                initial = [arms[mode]["samples"][key] for mode in MODES]
                assert all(row["features"] == initial[0]["features"] for row in initial)
                decisions = [row["action"] for row in initial]
                outcomes = [arms[mode]["matches"][key] for mode in MODES]
                for i, decision in enumerate(decisions):
                    if decision == transfer.FIXED_V18:
                        assert outcomes[i] == outcomes[0]
                if decisions[1] == decisions[2]:
                    assert outcomes[1] == outcomes[2]
                states.append(dict(side=side, outcomes=outcomes, actions=decisions, distance=initial[0]["distance"]))
            cases.append(dict(seed=cluster, generation_seed=seed, mixed=mixed, arena=arena, family=family,
                              deployment=deployment, states=states))
    return cases


def point_summary(cases):
    states = [s for c in cases for s in c["states"]]
    return {mode: mean((s["outcomes"][i] + 1) / 2 for s in states) for i, mode in enumerate(MODES)}


def summarize(cases):
    comparisons = {}
    for scope in ("all", "approach", "close"):
        subset = cases if scope == "all" else [c for c in cases if c["deployment"] == scope]
        for arm, base in ((MODES[1], MODES[0]), (MODES[2], MODES[0]), (MODES[2], MODES[1])):
            a, b = MODES.index(arm), MODES.index(base)
            states = [s for c in subset for s in c["states"]]
            comparisons[f"{scope}/{arm}/{base}"] = dict(**audit.paired(subset, arm, base, MODES),
                improved_games=sum(s["outcomes"][a] > s["outcomes"][b] for s in states),
                regressed_games=sum(s["outcomes"][a] < s["outcomes"][b] for s in states))
    audit.adjust_holm(comparisons)
    groups = {name: {part: point_summary(rows) for part, rows in audit.grouped(cases, fields).items()}
              for name, fields in (("deployment", ("deployment",)), ("family_deployment", ("family", "deployment")))}
    selections = {}
    for deployment in ("close", "approach"):
        states = [s for c in cases if c["deployment"] == deployment for s in c["states"]]
        selections[deployment] = {m: sum(s["actions"][i] != transfer.FIXED_V18 for s in states)
                                  for i, m in enumerate(MODES)}
    return dict(games_per_arm=2 * len(cases), points=point_summary(cases), groups=groups,
                comparisons=comparisons, selected_non_v18=selections)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen self-play distance inputs differ from the request")
    assert set(SEEDS).isdisjoint(transfer.SEEDS)
    paths = create_policies()
    jobs = [(seed, mixed, mode) for seed in SEEDS for mixed in (False, True) for mode in MODES]
    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(lambda job: run(job, paths), jobs))
    cases = combine(results)
    summary = summarize(cases)
    metadata = [{k: v for k, v in job.items() if k not in ("matches", "samples")} for job in results]
    report = dict(assets=frozen, modes=MODES, seeds=SEEDS, policy_files={p.name: transfer.digest(p) for p in paths.values()},
                  summary=summary, cases=cases, jobs=metadata, cpu_seconds=sum(r["cpu_seconds"] for r in results))
    Path(OUTPUT).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["points"][MODES[2]], "points": summary["points"],
                      "games_per_arm": summary["games_per_arm"], "cpu_seconds": report["cpu_seconds"]}), flush=True)


if __name__ == "__main__":
    main()
