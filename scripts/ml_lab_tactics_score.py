#!/usr/bin/env python3
"""LoopLab host-side score for a JSON mid-battle policy."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import sys

# The host launches with -I. Import siblings from the fixed scorer snapshot.
sys.path.insert(0, str(Path(__file__).resolve().parent))

from battle_tactics_policy import DEPLOYMENTS, PortablePolicy, arena_cases, portable_settings, verification_seed
from rl_worker import SimulatorWorker


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def open_worker(worker, packs, interval):
    return SimulatorWorker([worker, "--serve-battle-tactics", str(interval), "--roster-observations", *packs],
                           "Fixed tactical policy evaluator", env={**os.environ, "RTS_ML_THREADS": "1"})


def match(simulator, case, scale, policy, side):
    request = "RESET " + " ".join(map(str, case))
    if case[1] != "tanks10":
        request += " mixed"
    initial = simulator.call(request)
    observation = initial["observations"]
    command = "START"
    while True:
        action = 0 if policy is None else policy.actions(
            [[value / scale for value in observation[side]]]
        )[0]
        choices = [0, 0]
        choices[side] = action
        simulator.call(f"{command} {choices[0]} {choices[1]}")
        result = simulator.call(f"ADVANCE {initial['horizon']}")
        if result["done"]:
            sign = 1 if side == 0 else -1
            return dict(arena=initial["arena"], points=(sign * result["win"] + 1) / 2,
                        outcome=sign * result["win"], score=sign * result["score"], end_hash=result["end_hash"])
        if not result.get("ready"):
            raise RuntimeError("The fixed battle worker stopped outside a decision boundary")
        command = "DECIDE"
        if policy is not None:
            observation = simulator.call("OBSERVE")["observations"]


def score_group(worker, packs, interval, scale, policy, cases):
    rows = []
    with open_worker(worker, packs, interval) as simulator:
        for case in cases:
            control = match(simulator, case, scale, None, 0)
            for side, name in enumerate(("Allied", "Enemy")):
                # Rules versus rules is the same fight viewed from opposite sides.
                baseline = control if side == 0 else dict(
                    control, points=1 - control["points"], outcome=-control["outcome"], score=-control["score"]
                )
                candidate = match(simulator, case, scale, policy, side)
                if candidate["arena"] != baseline["arena"]:
                    raise RuntimeError("The policy and rules used different arenas")
                rows.append(dict(case=case, side=name, candidate=candidate, rules=baseline))
            print(f"Scored {control['arena']} on both sides", file=sys.stderr, flush=True)
    return rows


def score(config, subject):
    worker = Path(config["worker"])
    packs = [Path(path) for path in config["packs"]]
    worker_hash = digest(worker)
    pack_hashes = [digest(pack) for pack in packs]
    if worker_hash != config["worker_sha256"] or pack_hashes != config["packs_sha256"]:
        raise ValueError("Fixed scoring inputs changed")
    interval = config["decision_ticks"]
    with open_worker(worker, packs, interval) as simulator:
        protocol = simulator.call("HELLO")
    settings = portable_settings(protocol, worker_hash, pack_hashes, interval)
    policy = PortablePolicy(subject, settings)
    layouts_per_seed = len(protocol["families"]) * len(DEPLOYMENTS)
    seed_count = (config["training_fights"] + layouts_per_seed - 1) // layouts_per_seed
    if (policy.train_seed, policy.train_seed_count) != (config["training_seed"], seed_count):
        raise ValueError("Portable policy training split does not match the fixed task")
    seed = verification_seed(config["training_seed"], seed_count, config["verify_seed"],
                             config["cases"], layouts_per_seed)
    cases = list(arena_cases(protocol["families"], seed, 0, config["cases"]))
    workers = min(config["workers"], len(cases))
    if not 1 <= workers <= 4:
        raise ValueError("The fixed scorer requires 1 to 4 workers")
    groups = [cases[index::workers] for index in range(workers)]
    with ThreadPoolExecutor(max_workers=workers) as executor:
        results = list(executor.map(
            lambda group: score_group(worker, packs, interval, settings["layout"]["scale"], policy, group),
            groups,
        ))
    by_case = {(tuple(row["case"]), row["side"]): row for group in results for row in group}
    pairs = [by_case[(case, side)] for case in cases for side in ("Allied", "Enemy")]
    candidate = sum(row["candidate"]["points"] for row in pairs) / len(pairs)
    rules = sum(row["rules"]["points"] for row in pairs) / len(pairs)
    return dict(metric=candidate - rules, candidate_match_points=candidate, rules_match_points=rules,
                paired_fights=len(pairs), policy_sha256=digest(subject), pairs=pairs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("subject", type=Path)
    args = parser.parse_args()
    if args.subject.suffix.lower() != ".json":
        parser.error("The fixed scorer accepts only the portable JSON policy")
    config = json.loads(args.config.read_text(encoding="utf-8"))
    print(json.dumps(score(config, args.subject), allow_nan=False), flush=True)


if __name__ == "__main__":
    main()
