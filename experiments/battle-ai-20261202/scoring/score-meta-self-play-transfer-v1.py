"""Verify an archived self-play policy against Rules and the v18 game default."""

import csv
import hashlib
import json
import os
import re
import subprocess
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
contact = import_module("score-adaptive-contact-v1")
audit = import_module("score-contact-forecast-transfer-summary-v1")
EXPERIMENT = Path(__file__).resolve().parents[1]
POLICY = EXPERIMENT / "evidence/self-play/meta-policy.tsv"
BASELINE = EXPERIMENT / "evidence/self-play/meta-self-play-archive-recovery-summary.json"
WORKER = contact.LAB / "scoring/train_battle_contact_no_adaptive_snapshot_v1.exe"
STOCK = contact.MODEL
PACKS = tuple(EXPERIMENT / "meta-packs" / f"{name}.ron" for name in ("targets", "movement", "standoff")) + (STOCK,)
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "policy": POLICY, "archive": BASELINE,
          "runner": Path(contact.__file__).resolve(), "audit": Path(audit.__file__).resolve(),
          **{p.stem: p for p in PACKS}}
OUTPUT = "meta-self-play-transfer-index.json"
SEEDS = (20264701, 20264702, 20264703)
FAMILIES = ("ridge", "shield", "crossing", "spider", "open")
ARMS = {
    "rules-rules": ("rules", "rules", ()),
    "v18-rules": ("v18", "rules", ()),
    "selfplay-rules": ("selfplay", "rules", ()),
    "v18-v18": ("v18", "v18", ()),
    "selfplay-v18": ("selfplay", "v18", ()),
    "committed-v18": ("selfplay", "v18", ("--meta-opening-only",)),
}
MODES = (*ARMS, "rules-v18")
ARENA = re.compile(r"(generated|approach)_([a-z]+)_(\d+)_00")
SIDES = ("Allied", "Enemy")
INPUTS = 14
WIDTH = INPUTS + 1
FIXED_V18 = 4
BLOCKED = -1_000_000


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def create_policies():
    frozen = list(map(int, POLICY.read_text(encoding="ascii").strip().split(",")))
    assert len(frozen) == FIXED_V18 * WIDTH
    for start in range(0, len(frozen), WIDTH):
        assert sum(abs(w) for w in frozen[start:start + WIDTH]) < -BLOCKED
    tail = [0] * INPUTS + [BLOCKED]
    rules = [0] * (len(PACKS) + 1) * WIDTH
    stock = [*rules[:-1], -BLOCKED]
    paths = {}
    for name, weights in (("rules", rules), ("v18", stock), ("selfplay", frozen + tail)):
        path = Path(f"meta-transfer-policy-{name}.tsv")
        path.write_text(",".join(map(str, weights)), encoding="ascii")
        paths[name] = path
    return paths


def read_matches(path, seed):
    results = {}
    with path.open(newline="", encoding="utf-8") as file:
        rows = list(csv.DictReader(file))
    for row in rows:
        found = ARENA.fullmatch(row["arena"])
        assert found and found[2] in FAMILIES and int(found[3]) == seed and row["split"] == "TRAIN"
        assert row["side"] in SIDES and int(row["win"]) in (-1, 0, 1)
        key = row["arena"], row["side"]
        assert key not in results
        results[key] = int(row["win"])
    assert len(results) == 20
    return results


def read_trajectories(path, matches, policy, once):
    states = {}
    allowed = {"rules": {0}, "v18": {FIXED_V18}, "selfplay": set(range(FIXED_V18))}[policy]
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["arena"], row["side"]
            state = json.loads(row["features"])
            tick, action = int(row["tick"]), int(row["action"])
            assert len(state) == INPUTS and all(type(v) is int and 0 <= v <= 127 for v in state)
            assert int(row["reward"]) == matches[key]
            assert action in allowed
            samples = states.setdefault(key, [])
            assert not samples or tick > samples[-1][0]
            samples.append((tick, action))
    assert states.keys() == matches.keys()
    if once:
        assert all(len(s) == 1 for s in states.values())
    return {key: dict(decisions=len(trace), initial=trace[0][1],
                      switches=sum(a[1] != b[1] for a, b in zip(trace, trace[1:])),
                      counts=dict(Counter(a for _, a in trace))) for key, trace in states.items()}


def run(job, policies):
    seed, mixed, name = job
    candidate, opponent, flags = ARMS[name]
    tag = f"meta-transfer-{seed}-{'mixed' if mixed else 'standard'}-{name}"
    report, trace = Path(f"{tag}.csv"), Path(f"{tag}.tsv")
    command = [str(WORKER), "--rollout-meta", str(policies[candidate]), str(policies[opponent]), str(trace),
               str(report), str(seed), "1", "0", *map(str, PACKS), *flags]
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
            raise RuntimeError(f"{tag}: {child.returncode}: {stdout[-400:]} {stderr[-800:]}")
        elapsed = contact.cpu_time(child)
    matches = read_matches(report, seed)
    trajectories = read_trajectories(trace, matches, candidate, bool(flags))
    print(f"Completed {tag} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(seed=seed, mixed=mixed, arm=name, matches=matches, trajectories=trajectories, cpu_seconds=elapsed,
                tables={p.name: digest(p) for p in (report, trace)})


def combine(results):
    batches = {}
    for result in results:
        key = result["seed"], result["mixed"]
        batches.setdefault(key, {})[result["arm"]] = result
    cases = []
    for (seed, mixed), arms in batches.items():
        assert arms.keys() == ARMS.keys()
        expected = arms["rules-rules"]["matches"]
        assert all(record["matches"].keys() == expected.keys() for record in arms.values())
        for arena in sorted({a for a, _ in expected}):
            fields = ARENA.fullmatch(arena)
            family = fields[2]
            # Keep the two distances and both compositions in a single paired map group.
            cluster = SEEDS.index(seed) * len(FAMILIES) + FAMILIES.index(family)
            deployment = "approach" if fields[1] == "approach" else "close"
            states = []
            for side, opposite in zip(SIDES, reversed(SIDES), strict=True):
                key = arena, side
                assert all(arms[m]["matches"][key] == -arms[m]["matches"][arena, opposite]
                           for m in ("rules-rules", "v18-v18"))
                outcomes = [arms[mode]["matches"][key] for mode in ARMS]
                outcomes.append(-arms["v18-rules"]["matches"][arena, opposite])
                states.append(dict(side=side, outcomes=outcomes,
                                   usage={name: arms[name]["trajectories"][key] for name in ARMS if "selfplay" in name
                                          or name == "committed-v18"}))
            cases.append(dict(seed=cluster, generation_seed=seed, mixed=mixed, family=family,
                              deployment=deployment, arena=arena, states=states))
    return cases


def point_summary(cases):
    states = [s for c in cases for s in c["states"]]
    return {mode: mean((s["outcomes"][i] + 1) / 2 for s in states) for i, mode in enumerate(MODES)}


def summarize(cases):
    comparisons = {}
    for scope in ("all", "approach", "close"):
        subset = cases if scope == "all" else [c for c in cases if c["deployment"] == scope]
        for arm, base in (("selfplay-rules", "rules-rules"), ("selfplay-rules", "v18-rules"),
                          ("selfplay-v18", "rules-v18"), ("selfplay-v18", "v18-v18"),
                          ("committed-v18", "selfplay-v18")):
            stats = audit.paired(subset, arm, base, MODES)
            a, b = MODES.index(arm), MODES.index(base)
            states = [s for c in subset for s in c["states"]]
            comparisons[f"{scope}/{arm}/{base}"] = dict(**stats,
                improved_games=sum(s["outcomes"][a] > s["outcomes"][b] for s in states),
                regressed_games=sum(s["outcomes"][a] < s["outcomes"][b] for s in states))
    audit.adjust_holm(comparisons)
    groups = {name: {part: point_summary(rows) for part, rows in audit.grouped(cases, fields).items()}
              for name, fields in (("deployment", ("deployment",)), ("family_deployment", ("family", "deployment")))}
    groups["composition"] = {name: point_summary([c for c in cases if c["mixed"] == mixed])
                             for name, mixed in (("standard", False), ("mixed", True))}
    return dict(games_per_arm=2 * len(cases), points=point_summary(cases), groups=groups, comparisons=comparisons)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen self-play transfer inputs differ from the request")
    assert frozen["policy"] == json.loads(BASELINE.read_bytes())["candidate_policy_sha256"]
    policies = create_policies()
    work = [(seed, mixed, name) for seed in SEEDS for mixed in (False, True) for name in ARMS]
    with ThreadPoolExecutor(max_workers=3) as pool:
        evaluated = list(pool.map(lambda job: run(job, policies), work))
    cases = combine(evaluated)
    summary = summarize(cases)
    evidence = [{k: v for k, v in run.items() if k not in ("matches", "trajectories")} for run in evaluated]
    result = dict(assets=frozen, modes=MODES, seeds=SEEDS, jobs=evidence, summary=summary, cases=cases,
                  policy_files={p.name: digest(p) for p in policies.values()},
                  cpu_seconds=sum(r["cpu_seconds"] for r in evidence))
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["points"]["selfplay-v18"], "points": summary["points"],
                      "games_per_arm": summary["games_per_arm"], "cpu_seconds": result["cpu_seconds"]}), flush=True)


if __name__ == "__main__":
    main()
