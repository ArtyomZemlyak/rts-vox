"""Version 1 training events. Direct trainers emit only when a run directory is set."""

import hashlib
import math
import json
import os
import threading
import time
from pathlib import Path


WALKING_TRIAL_TICKS = 96


class LiveReplayBuffer:
    def __init__(self, directory):
        self.directory = directory
        self.paths = []

    def allocate(self, ordinal):
        # Keep the previous broadcast available while the viewer loads the next.
        retained = self.paths[-1:]
        for path in self.paths[:-1]:
            try:
                path.unlink(missing_ok=True)
                path.with_suffix(".live.rtsr").unlink(missing_ok=True)
            except PermissionError:
                retained.insert(0, path)
        self.paths = retained
        if len(self.paths) >= 3:
            return None
        self.directory.mkdir(exist_ok=True)
        path = self.directory / f"attempt-{ordinal:08}.rtsr"
        self.paths.append(path)
        return path

    def close(self):
        # Retain the final published broadcast so F9 viewers opening the last
        # live event after trainer exit still find its completed `.rtsr` tape.
        retained = []
        for path in self.paths[:-1]:
            try:
                path.unlink(missing_ok=True)
                path.with_suffix(".live.rtsr").unlink(missing_ok=True)
            except PermissionError:
                retained.append(path)
        for path in self.paths[-1:]:
            if path.exists():
                try:
                    path.with_suffix(".live.rtsr").unlink(missing_ok=True)
                except PermissionError:
                    pass
            retained.append(path)
        self.paths = retained


def replace_with_retry(source, target, *, retries=6, delay=0.04):
    source, target = Path(source), Path(target)
    for attempt_index in range(retries + 1):
        try:
            source.replace(target)
            return
        except PermissionError:
            if attempt_index >= retries:
                raise
            time.sleep(delay)


class WorkerHeartbeat:
    def __init__(self, directory, process):
        self.path = directory / "runner.heartbeat"
        self.path.touch()
        self.process = process
        self.stop = threading.Event()
        self.monitor = threading.Thread(target=self.keep_alive, name="ml-heartbeat", daemon=True)
        self.monitor.start()

    def keep_alive(self):
        while not self.stop.wait(3) and self.process.poll() is None:
            try:
                self.path.touch()
            except OSError:
                return

    def close(self):
        self.stop.set()
        self.monitor.join()


def run_directory():
    value = os.environ.get("RTS_ML_RUN")
    return Path(value) if value else None


def emit(event_type, *, directory=None, **fields):
    directory = run_directory() if directory is None else directory
    if directory is None:
        return
    append(directory, ({"type": event_type, "time": round(time.time(), 3), **fields},))


def append(directory, events):
    with (directory / "events.jsonl").open("a", encoding="utf-8", newline="\n") as stream:
        stream.write("".join(json.dumps(event, ensure_ascii=False, allow_nan=False,
                                       separators=(",", ":")) + "\n" for event in events))


def terminal(status, message, *, directory=None):
    """Call after the trainer exits so an interrupted write cannot swallow its status."""
    directory = run_directory() if directory is None else directory
    if directory is None:
        return
    with (directory / "events.jsonl").open("ab+") as stream:
        if stream.tell():
            stream.seek(-1, os.SEEK_END)
            if stream.read(1) != b"\n":
                stream.write(b"\n")
    emit("status", directory=directory, status=status, message=message)


def stage(id, label, total=0, *, directory=None, preview=None, continuous_live=False):
    options = {} if preview is None else {"preview": preview}
    if continuous_live:
        options["continuous_live"] = True
    emit("stage", directory=directory, stage=id, label=label, total=total, **options)


def metrics(stage, step, *, directory=None, **values):
    if directory is not None or run_directory() is not None:
        emit("metric", directory=directory, stage=stage, step=step,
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


def weights_id(weights):
    return "sha256:" + hashlib.sha256(weights.encode("ascii")).hexdigest()


def walking_update(reply):
    return {
        "walking_goal": reply.get("goal"),
        "walking_progress": {"elapsed": reply["ticks"], "remaining": reply["observation"][2]},
    }


def walking_trial(ordinal, label, reply, reward, *, directory=None):
    emit("walking_trial", directory=directory, ordinal=ordinal, label=label,
         **walking_update(reply), reward=round(reward, 6))


def course_progress(step, genome, courses, *, is_final=False):
    if courses and run_directory() is not None:
        emit("course_progress", step=step, is_final=is_final,
             weights=weights_id(" ".join(str(value) for value in genome)), courses=courses)


def attempt(path, label, stage, generation, kind, *, ordinal=None, candidate=None,
            score=None, outcome=None, leader=False, weights=None, split=None, course=None, side=None,
            variant=None, arena=None, walking_decisions=None, walking_goal=None, opening_choice=None,
            tactic_probe_tick=None, tactical_decisions=None, directory=None):
    directory = run_directory() if directory is None else directory
    if directory is None:
        return
    try:
        tape = Path(path).resolve().relative_to(directory.resolve()).as_posix()
        with Path(path).open("rb") as stream:
            checksum = hashlib.file_digest(stream, "sha256").hexdigest()
    except (OSError, ValueError):
        # A retained replay can be pruned while the native worker is still evaluating.
        return
    if weights is not None:
        weights = weights_id(weights)
    time_now = round(time.time(), 3)
    metadata = {} if walking_decisions is None else {"walking_decisions": walking_decisions}
    if walking_goal is not None:
        metadata["walking_goal"] = walking_goal
    if opening_choice is not None:
        metadata["opening_choice"] = opening_choice
    if tactic_probe_tick is not None:
        metadata["tactic_probe_tick"] = tactic_probe_tick
    if tactical_decisions:
        metadata["tactical_decisions"] = tactical_decisions
    append(directory, (
        dict(type="attempt", time=time_now, tape=tape, label=label, stage=stage, generation=generation,
             kind=kind, ordinal=ordinal, candidate=candidate, score=score, outcome=outcome,
             leader=leader, sha256=checksum, weights=weights, split=split, course=course, side=side,
             variant=variant, arena=arena, **metadata),
        dict(type="artifact", time=time_now, path=tape, label=label, stage=stage, step=generation, kind=kind),
    ))
