#!/usr/bin/env python3
"""Score an RL walking policy on fixed native terrain variants."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import math
from pathlib import Path
import random
import struct
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parent))

from ml_lab_host_score import digest, publish_replay_artifacts, validation_progress
from train_walking_rl import Worker, episode, label, opening_label
from walking_courses import START_CHECK, start_check_recipes
from walking_paired_recovery import FEATURES, PairedRecovery
from walking_start_route import DEBRIS_KIND, METHODS as START_ROUTE_METHODS, StartRoute, valid_policy

SUBJECT = "ml-run/policy.json"
SURFACES = ("forest", "hills", "forest-hills", "stairs", "boulders", "canyon", "split-stair", "side-slope")
RECIPES = (("spider", 3, 74), ("strider", 3, 96), ("spider", 1, -104), ("spider", 7, 112))
ACTIONS = 8
POLICY_BYTES = 16_384


def trials(seed, pairs, method="paired"):
    recipes = START_CHECK if method in START_ROUTE_METHODS else RECIPES
    if (method not in ("paired", *START_ROUTE_METHODS) or type(seed) is not int or type(pairs) is not int
            or not 1 <= pairs <= len(recipes) or not 0 <= seed <= 2**64 - len(SURFACES) * pairs):
        raise ValueError("Invalid walking evaluation seed or pair count")
    if method in START_ROUTE_METHODS:
        cases = [((surface, "spider", leg, offset), prepared)
                 for surface in SURFACES for leg, offset, prepared in
                 start_check_recipes(surface, method == DEBRIS_KIND)[:pairs]]
        return [(case, reflected, seed + index, prepared)
                for index, (case, prepared) in enumerate(cases) for reflected in (False, True)]
    cases = [(surface, *recipe) for surface in SURFACES for recipe in RECIPES[:pairs]]
    return [(case, reflected, seed + index)
            for index, case in enumerate(cases) for reflected in (False, True)]


def load_policy(workspace, subject, method="paired"):
    expected = workspace / SUBJECT
    if subject.resolve(strict=True) != expected or subject.is_symlink() or not expected.is_file():
        raise ValueError(f"The scorer requires {SUBJECT} from this node")
    with expected.open("rb") as stream:
        data = stream.read(POLICY_BYTES + 1)
    if len(data) > POLICY_BYTES:
        raise ValueError("Walking policy exceeds the scorer limit")
    policy = json.loads(data)
    expected_kind = method if method in START_ROUTE_METHODS else "paired-recovery"
    if not isinstance(policy, dict) or policy.get("version") != 3 or policy.get("kind") != expected_kind:
        raise ValueError(f"Expected the version 3 {expected_kind} walking policy")
    weights = policy.get("weights")
    if method in START_ROUTE_METHODS:
        if not valid_policy(policy, method):
            raise ValueError("Invalid starting-route policy coefficients")
        return data, policy
    if (not isinstance(weights, list) or len(weights) != FEATURES
            or any(not isinstance(row, list) or len(row) != ACTIONS for row in weights)
            or any(type(value) not in (int, float) or not math.isfinite(value) or abs(value) > 1e6
                   for row in weights for value in row)):
        raise ValueError("Invalid walking policy coefficients")
    return data, policy


def summarize(results):
    by_family = {}
    for family in SURFACES:
        cases = [row for row in results if row["family"] == family]
        total = len(cases)
        if not total:
            raise ValueError("Walking evaluation is missing a terrain family")
        model = sum(row["candidate"] for row in cases)
        rules = sum(row["rules"] for row in cases)
        by_family[family] = dict(cases=total, model=model, rules=rules,
                                 gains=sum(row["candidate"] and not row["rules"] for row in cases),
                                 regressions=sum(row["rules"] and not row["candidate"] for row in cases))
    overall = sum(value["model"] - value["rules"] for value in by_family.values()) / len(results)
    worst = min((value["model"] - value["rules"]) / value["cases"] for value in by_family.values())
    # A one-finish change in the worst family always outweighs the global tie-break.
    tie_break = overall / (4 * max(value["cases"] for value in by_family.values()))
    return dict(metric=worst + tie_break, score_by="worst-terrain-finish-delta",
                cases=len(results), worst_terrain_delta=worst, overall_delta=overall, by_family=by_family)


def evaluate(native, policy, selected, staging, update):
    starting = policy["kind"] in START_ROUTE_METHODS
    debris = policy["kind"] == DEBRIS_KIND
    candidates = (StartRoute(policy, policy["kind"]) if starting else
                  PairedRecovery(random.Random(0), ACTIONS, policy))
    without_retreat = StartRoute(dict(policy, back_short_sides=[]), DEBRIS_KIND) if debris else None
    candidate_title = "Модель выбора маршрута" if starting else "Модель с подкреплением"
    results, entries = [], []
    for index, (case, reflected, seed, *variant, record) in selected:
        prepared = variant[0] if variant else False
        outcomes = dict(family=case[0])
        retreated = False
        for role, player, name in (("rules", None, "Обычные правила"),
                                   ("candidate", candidates, candidate_title)):
            tape = staging / f"{index}-{role}.rtsr" if record else None
            decisions = [] if record else None
            outcome = episode(native, case, staging / "heartbeat", tape, player,
                              decisions=decisions, mirrored=reflected, course_seed=seed, prepared_leg_loss=prepared)
            outcomes[role] = outcome["arrived"]
            retreated |= outcome["opening"] == 2
            if record:
                caption = opening_label(label(outcome.get("physical_case", case), mirrored=reflected, course_seed=seed,
                                              prepared_leg_loss=prepared), outcome["opening"])
                with tape.open("rb") as stream:
                    stream.seek(16)
                    end, terminal = struct.unpack("<IQ", stream.read(12))
                entries.append((tape, {
                    "label": f"{name} · {caption}",
                    "scope": dict(seed=seed, terrain=case[0], reflected=reflected, split="VALIDATION",
                                  terminal_state_hash=f"{terminal:016x}",
                                  walking=dict(course=index, role=role, title=caption,
                                               goal=outcome["goal"], decisions=decisions)),
                    "metrics": dict(score=outcome["reward"], finished=outcome["arrived"], terminal_tick=end),
                }))
        if without_retreat is not None:
            outcomes["short_retreat"] = retreated
            outcomes["without_short_retreat"] = (
                episode(native, case, staging / "heartbeat", None, without_retreat,
                        mirrored=reflected, course_seed=seed, prepared_leg_loss=prepared)["arrived"]
                if retreated else outcomes["candidate"]
            )
        results.append(outcomes)
        if update is not None:
            update(1)
    return results, entries


def score(config, subject, workspace):
    method = config.get("method", "paired")
    payload, policy = load_policy(workspace, subject, method)
    worker = Path(config["worker"]).resolve(strict=True)
    if digest(worker) != config["worker_sha256"]:
        raise ValueError("The fixed walking worker changed")
    phase = config["phase"]
    workers = config["workers"]
    if phase not in ("validation", "holdout") or type(workers) is not int or not 1 <= workers <= 4:
        raise ValueError("Invalid walking scorer configuration")
    validation = phase == "validation"
    plan = trials(config["seed"], config["pairs"], method)
    selected = [(index, (*row, validation and index % (2 * config["pairs"]) == 0))
                for index, row in enumerate(plan)]
    update = validation_progress(workspace, len(plan)) if validation else None

    with TemporaryDirectory(prefix="rts-walking-", dir=workspace if validation else None) as directory:
        staging = Path(directory).resolve()

        def batch(index):
            scratch = staging / str(index)
            scratch.mkdir()
            with Worker(worker, 1) as native:
                protocol = native.call("HELLO")
                if (protocol.get("version") != 3 or protocol.get("actions") != ACTIONS
                        or set(protocol.get("seeded_surfaces", [])) != set(SURFACES)
                        or method in START_ROUTE_METHODS
                        and not (protocol.get("start_route_pair") and protocol.get("missing_leg_without_debris"))
                        or method == DEBRIS_KIND and not protocol.get("debris_routes")):
                    raise ValueError("The fixed walking worker does not support the benchmark")
                return evaluate(native, policy, selected[index::workers], scratch, update)

        with ThreadPoolExecutor(max_workers=workers) as pool:
            batches = list(pool.map(batch, range(workers)))
        results = [row for batch, _ in batches for row in batch]
        entries = [replay for _, replays in batches for replay in replays]
        if len(results) != len(plan):
            raise ValueError("The scorer did not complete the entire paired walking check")
        result = summarize(results)
        if method == DEBRIS_KIND:
            boulders = [row for row in results if row["family"] == "boulders"]
            result["short_retreat"] = dict(
                boulder_cases=len(boulders), selected=sum(row["short_retreat"] for row in boulders),
                without_retreat=sum(row["without_short_retreat"] for row in boulders),
                gains=sum(row["candidate"] and not row["without_short_retreat"] for row in boulders),
                regressions=sum(row["without_short_retreat"] and not row["candidate"] for row in boulders),
            )
        result["model_sha256"] = hashlib.sha256(payload).hexdigest()
        if validation:
            publication = publish_replay_artifacts(workspace, staging, entries, {
                "worker_sha256": config["worker_sha256"], "model_sha256": result["model_sha256"],
                "score_summary": result,
            })
            if publication is None:
                raise ValueError("The validation replays could not be published")
            result["artifact_manifest_id"], result["artifact_manifest_sha256"] = publication
            result["artifact_manifest"] = "looplab-artifacts.json"
            return result
    with TemporaryDirectory(prefix="rts-walking-summary-", dir=workspace) as directory:
        pending = Path(directory) / "summary.json"
        pending.write_text(json.dumps(result, allow_nan=False, indent=2) + "\n", encoding="utf-8")
        pending.replace(workspace / "looplab-holdout-summary.json")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("subject", type=Path)
    args = parser.parse_args()
    result = score(json.loads(args.config.read_bytes()), args.subject, Path.cwd().resolve())
    print(json.dumps(result, allow_nan=False), flush=True)


if __name__ == "__main__":
    main()
