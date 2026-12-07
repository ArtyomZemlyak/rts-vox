#!/usr/bin/env python3
"""Score the forecast-budget model on fixed LoopLab arena banks."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace

# The host launches with -I. Import siblings from the fixed scorer snapshot.
sys.path.insert(0, str(Path(__file__).resolve().parent))

from ml_lab_host_score import publish_replay_artifacts, validation_progress
from train_contact_breadth import SCALE, STARTS, TICK_PRICE, WIDTH, collect, sha256, summarize, verify

SUBJECT = "ml-run/forecast-breadth.txt"


def load_weights(subject, workspace):
    expected = workspace / SUBJECT
    if subject.resolve(strict=True) != expected or subject.is_symlink() or not expected.is_file():
        raise ValueError(f"The scorer requires {SUBJECT} from this node")
    with expected.open("rb") as stream:
        payload = stream.read(96)
    if not re.fullmatch(rb"-?[0-9]{1,7}(?:,-?[0-9]{1,7}){6}(?:\r?\n)?", payload):
        raise ValueError("Expected seven integer forecast coefficients")
    weights = tuple(map(int, payload.strip().split(b",")))
    if len(weights) != WIDTH or any(abs(weight) > SCALE for weight in weights):
        raise ValueError("Forecast coefficients exceed the native range")
    return payload, weights


def score_results(rows, families):
    by_family = {}
    for family in families:
        cases = [row for row in rows if row["family"] == family]
        model = summarize(cases, "model")
        reference = summarize(cases, "confidence")
        points = model["point_rate"] - reference["point_rate"]
        ticks = model["ticks"] - reference["ticks"]
        by_family[family] = dict(cases=len(cases), model=model, confidence=reference, point_delta=points,
                                 adjusted_point_delta=points - TICK_PRICE * ticks / len(cases))
    return dict(metric=min(value["adjusted_point_delta"] for value in by_family.values()),
                score_by="worst-family-after-forecast-cost", by_family=by_family)


def publish_validation(workspace, staging, rows, producer):
    model_rows = {(row["model"]["arena"], row["side"]): row for row in rows}
    entries = []
    with (staging / "events.jsonl").open(encoding="utf-8") as journal:
        for line in journal:
            event = json.loads(line)
            if event["type"] != "attempt":
                continue
            row = model_rows[event["arena"], event["side"]]
            replay = staging / event["tape"]
            if sha256(replay) != event["sha256"]:
                raise ValueError("The fixed evaluation replay changed before publication")
            with replay.open("rb") as stream:
                _, _, _, _, terminal = struct.unpack("<8sIIIQ", stream.read(28))
            entries.append((replay, {
                "label": event["label"],
                "scope": dict(arena=event["arena"], side=event["side"], seed=row["seed"],
                              deployment=row["start"], opponent="Rules", split="HOLDOUT_UNSEEN",
                              terminal_state_hash=f"{terminal:016x}"),
                "metrics": dict(score=event["score"], win=event["outcome"]),
            }))
    publication = publish_replay_artifacts(workspace, staging, entries, producer)
    if entries and publication is None:
        raise ValueError("The fixed evaluation replays could not be published")
    return publication


def score(config, subject, workspace):
    payload, weights = load_weights(subject, workspace)
    paths = {name: Path(config[name]) for name in ("worker", "pack", "gain")}
    if any(sha256(path) != config[f"{name}_sha256"] for name, path in paths.items()):
        raise ValueError("Fixed scoring inputs changed")
    seeds, families = config["seeds"], config["families"]
    expected = 2 * len(STARTS) * len(seeds) * len(families)
    settings = SimpleNamespace(worker=paths["worker"], family=families, workers=config["workers"],
                               separate_forecasts=False)
    validation = config["phase"] == "validation"
    if not validation and config["phase"] != "holdout":
        raise ValueError("Unknown evaluation stage")
    # Validation publishes selected replays. Holdout keeps arena IDs out of the node workspace.
    with TemporaryDirectory(prefix="rts-breadth-", dir=workspace if validation else None) as directory:
        staging = Path(directory).resolve()
        (staging / "matches").mkdir()
        frozen = staging / "forecast-breadth.txt"
        frozen.write_bytes(payload)
        if validation:
            (staging / "battle-attempts").mkdir()
        rows = collect(settings, staging, paths["pack"], paths["gain"], frozen, "holdout", seeds,
                       watch=validation, progress=validation_progress(workspace, expected) if validation else None)
        if len(rows) != expected:
            raise ValueError("The fixed evaluation did not finish the full matched arena bank")
        result = score_results(rows, families)
        result.update(matches=expected, model_sha256=hashlib.sha256(payload).hexdigest(),
                      widened=verify(rows, weights))
        if validation:
            publication = publish_validation(workspace, staging, rows, {
                "worker_sha256": config["worker_sha256"], "model_sha256": result["model_sha256"],
                "base_sha256": config["pack_sha256"], "score_summary": result,
            })
            if publication is not None:
                result["artifact_manifest_id"], result["artifact_manifest_sha256"] = publication
                result["artifact_manifest"] = "looplab-artifacts.json"
            return result
    with TemporaryDirectory(prefix="rts-breadth-summary-", dir=workspace) as directory:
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
