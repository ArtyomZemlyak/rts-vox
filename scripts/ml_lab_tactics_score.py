#!/usr/bin/env python3
"""LoopLab host-side score for a JSON mid-battle policy."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import sys
from tempfile import TemporaryDirectory

# The host launches with -I. Import siblings from the fixed scorer snapshot.
sys.path.insert(0, str(Path(__file__).resolve().parent))

from battle_tactics_policy import (
    DEPLOYMENTS, PortablePolicy, arena_cases, arena_title, portable_settings, verification_seed,
)
from ml_lab_host_score import publish_replay_artifacts
from rl_worker import SimulatorWorker


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def open_worker(worker, packs, interval):
    return SimulatorWorker([worker, "--serve-battle-tactics", str(interval), "--roster-observations", *packs],
                           "Fixed tactical policy evaluator", env={**os.environ, "RTS_ML_THREADS": "1"})


def match(simulator, case, scale, policy, side, tape=None):
    request = "RESET " + " ".join(map(str, case))
    if case[1] != "tanks10":
        request += " mixed"
    initial = simulator.call(request)
    observation = initial["observations"]
    command = "START"
    chosen = Counter()
    while True:
        action = 0 if policy is None else policy.actions(
            [[value / scale for value in observation[side]]]
        )[0]
        choices = [0, 0]
        choices[side] = action
        chosen[action] += 1
        suffix = f" {tape}" if tape is not None and command == "START" else ""
        simulator.call(f"{command} {choices[0]} {choices[1]}{suffix}")
        result = simulator.call(f"ADVANCE {initial['horizon']}")
        if result["done"]:
            if tape is not None:
                with tape.open("rb") as stream:
                    header = struct.unpack("<8sIIIQ", stream.read(28))
                if header != (b"RTSLAB01", 2, initial["tick"], result["tick"], result["end_hash"]):
                    raise ValueError("The native tape does not match the scored fight")
            sign = 1 if side == 0 else -1
            return dict(arena=initial["arena"], points=(sign * result["win"] + 1) / 2,
                        outcome=sign * result["win"], score=sign * result["score"], end_hash=result["end_hash"],
                        initial_units=initial["units"], chosen_tactics=dict(chosen))
        if not result.get("ready"):
            raise RuntimeError("The fixed battle worker stopped outside a decision boundary")
        command = "DECIDE"
        if policy is not None:
            observation = simulator.call("OBSERVE")["observations"]


def score_group(worker, packs, interval, scale, policy, cases, recordings):
    rows = []
    with open_worker(worker, packs, interval) as simulator:
        for case in cases:
            tapes = recordings.get(case)
            control = match(simulator, case, scale, None, 0, tapes[0][1] if tapes else None)
            if tapes:
                shutil.copyfile(tapes[0][1], tapes[1][1])
            for side, name in enumerate(("Allied", "Enemy")):
                # Rules versus rules is the same fight viewed from opposite sides.
                baseline = control if side == 0 else dict(
                    control, points=1 - control["points"], outcome=-control["outcome"], score=-control["score"]
                )
                candidate = match(simulator, case, scale, policy, side, tapes[side][0] if tapes else None)
                if candidate["arena"] != baseline["arena"]:
                    raise RuntimeError("The policy and rules used different arenas")
                rows.append(dict(case=case, side=name, candidate=candidate, rules=baseline))
            print(f"Scored {control['arena']} on both sides", file=sys.stderr, flush=True)
    return rows


def score(config, subject, workspace):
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
    if config.get("publish_replays"):
        with TemporaryDirectory(prefix="rts-tactics-", dir=workspace) as directory:
            staging = Path(directory).resolve()
            return score_cases(worker, packs, interval, settings, policy, cases, groups,
                               digest(subject), workspace=workspace, staging=staging,
                               titles=config["tactic_titles"])
    return score_cases(worker, packs, interval, settings, policy, cases, groups, digest(subject))


def score_cases(worker, packs, interval, settings, policy, cases, groups, policy_hash, *,
                workspace=None, staging=None, titles=()):
    recordings = {}
    if staging is not None:
        selected = [cases[0]]
        other = next((case for case in cases if case[1] != cases[0][1] and case[2] == "approach"), None)
        if other is None and len(cases) > 1:
            other = cases[1]
        if other is not None:
            selected.append(other)
        for index, case in enumerate(selected):
            recordings[case] = [
                (staging / f"{index}-{side}-candidate.rtsr", staging / f"{index}-{side}-rules.rtsr")
                for side in (0, 1)
            ]
    with ThreadPoolExecutor(max_workers=len(groups)) as executor:
        results = list(executor.map(
            lambda group: score_group(worker, packs, interval, settings["layout"]["scale"], policy, group, recordings),
            groups,
        ))
    by_case = {(tuple(row["case"]), row["side"]): row for group in results for row in group}
    pairs = [by_case[(case, side)] for case in cases for side in ("Allied", "Enemy")]
    candidate = sum(row["candidate"]["points"] for row in pairs) / len(pairs)
    rules = sum(row["rules"]["points"] for row in pairs) / len(pairs)
    chosen = Counter()
    families = {}
    for row in pairs:
        chosen.update(row["candidate"]["chosen_tactics"])
        families.setdefault(row["case"][1], []).append(row["candidate"]["points"] - row["rules"]["points"])
    result = dict(metric=candidate - rules, candidate_match_points=candidate, rules_match_points=rules,
                  paired_fights=len(pairs), policy_sha256=policy_hash,
                  candidate_decisions=sum(chosen.values()), candidate_rules_decisions=chosen[0],
                  candidate_tactic_counts=dict(sorted(chosen.items())),
                  family_point_deltas={family: sum(values) / len(values) for family, values in families.items()})
    if not recordings:
        return dict(**result, pairs=pairs)

    entries = []
    for case, tapes in recordings.items():
        for side, side_tapes in zip(("Allied", "Enemy"), tapes, strict=True):
            pair = by_case[(case, side)]
            arena = pair["candidate"]["arena"]
            side_label = "Синие" if side == "Allied" else "Красные"
            title = arena_title(case[1], case[2], pair["candidate"]["initial_units"], mixed=True)
            for role, name, tape in zip(("candidate", "rules"), ("Модель", "Обычные правила"), side_tapes, strict=True):
                stats = pair[role]
                entries.append((tape, {
                    "label": f"{title} · {side_label} · {name}",
                    "scope": {"arena": arena, "side": side, "seed": case[0], "deployment": case[2],
                              "opponent": "Rules", "comparison": {"role": role, "title": title, "tactics": titles},
                              "terminal_state_hash": f"{stats['end_hash']:016x}"},
                    "metrics": {"score": stats["score"], "win": stats["outcome"]},
                }))
    publication = publish_replay_artifacts(workspace, staging, entries, {
        "worker_sha256": settings["worker_sha256"], "model_sha256": policy_hash,
        "packs_sha256": settings["packs_sha256"], "pairs": pairs,
    })
    if publication is None:
        raise ValueError("The scored replay pairs could not be published")
    result["artifact_manifest_id"], result["artifact_manifest_sha256"] = publication
    result["artifact_manifest"] = "looplab-artifacts.json"
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("subject", type=Path)
    args = parser.parse_args()
    if args.subject.suffix.lower() != ".json":
        parser.error("The fixed scorer accepts only the portable JSON policy")
    config = json.loads(args.config.read_text(encoding="utf-8"))
    print(json.dumps(score(config, args.subject, Path.cwd().resolve()), allow_nan=False), flush=True)


if __name__ == "__main__":
    main()
