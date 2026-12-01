"""Version 1 training events. Direct trainers emit only when a run directory is set."""

import math
import json
import os
import time
from pathlib import Path


def run_directory():
    value = os.environ.get("RTS_ML_RUN")
    return Path(value) if value else None


def emit(event_type, **fields):
    directory = run_directory()
    if directory is None:
        return
    data = {"type": event_type, "time": round(time.time(), 3), **fields}
    with (directory / "events.jsonl").open("a", encoding="utf-8", newline="\n") as stream:
        stream.write(json.dumps(data, ensure_ascii=False, allow_nan=False, separators=(",", ":")) + "\n")


def terminal(status, message):
    """Call after the trainer exits so an interrupted write cannot swallow its status."""
    directory = run_directory()
    if directory is None:
        return
    with (directory / "events.jsonl").open("ab+") as stream:
        if stream.tell():
            stream.seek(-1, os.SEEK_END)
            if stream.read(1) != b"\n":
                stream.write(b"\n")
    emit("status", status=status, message=message)


def stage(id, label, total=0):
    emit("stage", stage=id, label=label, total=total)


def metrics(stage, step, **values):
    if run_directory() is not None:
        emit("metric", stage=stage, step=step,
             values={name: float(value) for name, value in values.items() if math.isfinite(value)})


def begin_generation(stage, generation, count, objective="fitness"):
    emit("generation", stage=stage, step=generation, count=count, objective=objective)


def population(stage, generation, scores, **extra):
    if run_directory() is None or len(scores) == 0:
        return
    scores = [float(score) for score in scores]
    ranked = sorted(range(len(scores)), key=lambda i: scores[i], reverse=True)
    metrics(stage, generation, population_best=max(scores), population_mean=sum(scores) / len(scores),
            population_min=min(scores))
    for rank, i in enumerate(ranked, 1):
        emit("candidate", stage=stage, step=generation, id=f"g{generation:04d}-{i + 1:04d}",
             rank=rank, score=scores[i], values={k: float(v[i]) for k, v in extra.items()})


def artifact(path, label, stage="", step=0, kind="report"):
    directory = run_directory()
    path = Path(path)
    if directory is not None and path.is_file():
        rel = path.resolve().relative_to(directory.resolve())
        emit("artifact", path=rel.as_posix(), label=label, stage=stage, step=step, kind=kind)
