"""Optional Gymnasium interface for the native RTS Vox walking worker."""

import datetime
import hashlib
import json
import operator
import platform
import re
import secrets
from pathlib import Path

import gymnasium as gym
import numpy as np

import ml_lab_events as lab
from train_walking_rl import Worker, label
from walking_paired_recovery import training_cases


ENV_ID = "RTSVox/Walking-v0"
STAGE = "rl_walk"


def course_tokens(case):
    surface, walker, leg, offset = case
    for token in (surface, walker):
        if not isinstance(token, str) or not re.fullmatch(r"[a-zA-Z0-9_-]+", token):
            raise ValueError("Surface and walker must be native course tokens")
    return surface, walker, "-" if leg == "-" else operator.index(leg), operator.index(offset)


class WalkingEnv(gym.Env):
    """Control one walker in a native course and optionally publish its attempts to F9."""

    def __init__(self, worker, *, cases=None, threads=1, run_dir=None, record_every=6):
        super().__init__()
        self.cases = tuple(map(course_tokens, training_cases(0, 36) if cases is None else cases))
        if not self.cases:
            raise ValueError("At least one walking course is required")
        self.threads = operator.index(threads)
        if not 1 <= self.threads <= 6:
            raise ValueError("Worker threads must be between 1 and 6")
        self.record_every = operator.index(record_every)
        if self.record_every < 1:
            raise ValueError("record_every must be positive")
        self.run_dir = None if run_dir is None else Path(run_dir).resolve()
        if self.run_dir is not None and any(char in str(self.run_dir) for char in "\r\n"):
            raise ValueError("Invalid run directory")

        self._number = self._completed = self._finishes = 0
        self._reward = 0.0
        self._active = False
        self._record = None
        self._case = None
        self._next_report = 0
        self._heartbeat = None
        self._worker_path = Path(worker).resolve(strict=True)
        self._worker = Worker(self._worker_path, self.threads)
        try:
            protocol = self._worker.call("HELLO")
            if protocol["version"] != 3:
                raise RuntimeError("WalkingEnv requires walking worker protocol 3")
            self.action_names = tuple(protocol["action_names"])
            self.action_space = gym.spaces.Discrete(len(self.action_names))
            self.observation_space = gym.spaces.Box(-1, 1, shape=(8,), dtype=np.float32)
            if self.run_dir is not None:
                if not (protocol.get("live_commands") and protocol.get("truncate")):
                    raise RuntimeError("F9 requires a walking worker with live commands and TRUNCATE")
                self.run_dir.mkdir(parents=True, exist_ok=False)
                (self.run_dir / "attempts").mkdir()
        except BaseException:
            self._worker.__exit__(None, None, None)
            raise

    def reset(self, *, seed=None, options=None):
        if self._worker is None:
            raise gym.error.ClosedEnvironmentError("Walking worker is closed")
        first_recorded_reset = self.run_dir is not None and self._number == 0
        if first_recorded_reset:
            seed = secrets.randbits(64) if seed is None else seed
            if not 0 <= seed < 2**64:
                raise ValueError("F9 run seed must be an unsigned 64-bit integer")
        super().reset(seed=seed)
        requested = (options or {}).get("case")
        case = (self.cases[int(self.np_random.integers(len(self.cases)))] if requested is None
                else course_tokens(requested))
        self._interrupt()
        ordinal = self._number + 1
        record = self.run_dir is not None and (ordinal == 1 or ordinal % self.record_every == 0)
        fields = " ".join(map(str, case))
        reply = self._worker.call(f"RESET {fields} {int(record)}")
        if first_recorded_reset:
            self._start_run(seed)
        self._number = ordinal
        self._active = True
        self._case = case
        self._reward = 0.0
        self._next_report = 0
        if record:
            path = self.run_dir / "attempts" / f"attempt-{ordinal:08}.rtsr"
            live_path = path.with_suffix(".live.rtsr")
            initial = self._worker.call(f"SNAPSHOT {live_path}")
            self._record = path
            self._publish_live({**reply, **initial})
        else:
            self._publish_trial(reply)
        return self._observation(reply), self._info(reply)

    def step(self, action):
        if not self._active:
            raise gym.error.ResetNeeded("Reset before stepping the walking worker")
        if not self.action_space.contains(action):
            raise ValueError(f"Unknown walking action {action!r}")
        action = int(action)
        reply = self._worker.call(f"STEP {action}")
        self._reward += reply["reward"]
        info = self._info(reply)
        info["action_name"] = self.action_names[action]
        self._active = not (reply["terminated"] or reply["truncated"])
        if self._active:
            if self._record is None:
                self._publish_trial(reply)
            else:
                self._publish_live(reply)
        else:
            tape = self._archive(reply)
            if tape is not None:
                info["tape"] = str(tape)
            if self.run_dir is not None:
                self._completed += 1
                self._finishes += reply["arrived"]
                lab.metrics(STAGE, self._number, directory=self.run_dir, reward=self._reward,
                            finish_rate=100 * self._finishes / self._completed)
        return self._observation(reply), reply["reward"], reply["terminated"], reply["truncated"], info

    def _observation(self, reply):
        heading, progress, distance, left, ahead, right, previous = reply["observation"]
        return np.asarray(
            (heading / 32768, np.tanh(progress / 32), distance / (distance + 512),
             np.tanh(left / 32), np.tanh(ahead / 32), np.tanh(right / 32),
             previous / max(1, self.action_space.n - 1),
             reply["ticks"] / (reply["ticks"] + 720)), dtype=np.float32,
        )

    def _info(self, reply):
        return dict(case=self._case, ticks=reply["ticks"], arrived=reply["arrived"],
                    raw_observation=tuple(reply["observation"]))

    def _start_run(self, seed):
        with self._worker_path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        manifest = {
            "schema": 1, "trainer": "walking", "profile": "quick", "seed": int(seed),
            "threads": self.threads, "python": platform.python_version(),
            "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "worker_sha256": digest, "packages": {"gymnasium": gym.__version__},
            "parameters": {"watch_every": self.record_every, "engine_courses": True, "rl_live_commands": True},
        }
        path = self.run_dir / "run.json"
        staging = path.with_suffix(".tmp")
        staging.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        staging.replace(path)
        lab.stage(STAGE, "Обучение внешним агентом", directory=self.run_dir, preview="live")
        self._heartbeat = lab.WorkerHeartbeat(self.run_dir, self._worker.proc)

    def _publish_live(self, reply):
        if self._record is None:
            return
        live = self._record.with_suffix(".live.rtsr")
        end = {"end_hash": reply["end_hash"]} if "end_hash" in reply else {}
        lab.emit("live_attempt", directory=self.run_dir, ordinal=self._number, stage=STAGE,
                 step=self._number, label=label(self._case), tape=live.relative_to(self.run_dir).as_posix(),
                 tick=reply["tick"], commands=reply["commands"], reward=round(self._reward, 6),
                 **lab.walking_update(reply), **end)

    def _publish_trial(self, reply):
        if self.run_dir is not None and reply["ticks"] >= self._next_report:
            lab.walking_trial(self._number, label(self._case), reply, self._reward, directory=self.run_dir)
            self._next_report = reply["ticks"] + lab.WALKING_TRIAL_TICKS

    def _archive(self, reply, *, interrupted=False):
        path = self._record
        if path is None:
            return None
        self._worker.call(f"SAVE {path}")
        self._publish_live(reply)
        outcome = None if interrupted else int(reply["arrived"])
        summary = "Прервано" if interrupted else "Финиш" if outcome else "Без финиша"
        lab.attempt(path, f"{label(self._case)} · {summary}", STAGE, self._number, "walking-attempt",
                    directory=self.run_dir, ordinal=self._number, score=self._reward, outcome=outcome,
                    walking_goal=reply.get("goal"))
        self._record = None
        return path

    def _interrupt(self):
        if self._active and self._record is not None:
            self._archive(self._worker.call("TRUNCATE"), interrupted=True)
        self._active = False

    def close(self):
        if self._worker is None:
            return
        try:
            self._interrupt()
        except Exception as error:
            if self.run_dir is not None and self._number:
                lab.terminal("failed", str(error), directory=self.run_dir)
            raise
        else:
            if self.run_dir is not None and self._number:
                lab.terminal("complete", "Внешний тренер закрыл среду", directory=self.run_dir)
        finally:
            if self._heartbeat is not None:
                self._heartbeat.close()
                self._heartbeat = None
            worker, self._worker = self._worker, None
            self._active = False
            worker.__exit__(None, None, None)


gym.register(id=ENV_ID, entry_point=WalkingEnv)
