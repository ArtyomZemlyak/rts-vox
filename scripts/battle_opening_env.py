"""PettingZoo interface for simultaneous opening tactics in native RTS Vox skirmishes."""

import datetime
import hashlib
import json
import operator
import os
from pathlib import Path
import platform
import secrets

from gymnasium import spaces
from gymnasium.error import ClosedEnvironmentError, ResetNeeded
from gymnasium.utils import seeding
import numpy as np
import pettingzoo
from pettingzoo import ParallelEnv

import ml_lab_events as lab
from rl_worker import SimulatorWorker
from train_battle_meta_rl import sha256, tactic_titles


SIDES = ("blue", "red")
STAGE = "rl_battle"


class BattleOpeningEnv(ParallelEnv):
    """Choose one tactic per side from the same observation of an arena."""

    metadata = {"name": "rtsvox_battle_opening_v0", "render_modes": [], "is_parallelizable": True}
    render_mode = None

    def __init__(self, worker, packs, *, cases=None, threads=1, run_dir=None, record_every=6):
        self.threads = operator.index(threads)
        if not 1 <= self.threads <= 6:
            raise ValueError("Worker threads must be between 1 and 6")
        self.record_every = operator.index(record_every)
        if self.record_every < 1:
            raise ValueError("record_every must be positive")
        self._worker_path = Path(worker).resolve(strict=True)
        paths = tuple(Path(pack).resolve(strict=True) for pack in packs)
        if not paths:
            raise ValueError("Provide at least one tactic pack")
        self.run_dir = None if run_dir is None else Path(run_dir).resolve()
        if self.run_dir is not None and any(char in str(self.run_dir) for char in "\r\n"):
            raise ValueError("Invalid run directory")

        pack_metadata = [{"path": str(path), "sha256": sha256(path)} for path in paths]
        self.tactic_names = tuple(tactic_titles(pack_metadata))
        if self.run_dir is not None:
            self.run_dir.mkdir(parents=True, exist_ok=False)
            (self.run_dir / "battle-attempts").mkdir()
            snapshots = self.run_dir / "packs"
            snapshots.mkdir()
            staged_packs = []
            for index, (path, metadata) in enumerate(zip(paths, pack_metadata, strict=True), 1):
                snapshot = snapshots / f"{index:02}.ron"
                contents = path.read_bytes()
                if hashlib.sha256(contents).hexdigest() != metadata["sha256"]:
                    raise RuntimeError(f"Tactic pack changed before it could be saved: {path}")
                snapshot.write_bytes(contents)
                metadata["snapshot"] = snapshot.relative_to(self.run_dir).as_posix()
                staged_packs.append(snapshot)
            paths = tuple(staged_packs)
        self._pack_metadata = pack_metadata
        self.possible_agents = list(SIDES)
        self.agents = []
        self._rng = None
        self._heartbeat = None
        self._failure = None
        self._number = 0
        self._worker = SimulatorWorker(
            [self._worker_path, "--serve-battle-opening", *paths], "Battle opening worker",
            env={**os.environ, "RTS_ML_THREADS": str(self.threads)},
        )
        try:
            protocol = self._worker.call("HELLO")
            if protocol["version"] != 1 or protocol["actions"] != len(self.tactic_names):
                raise RuntimeError("Unsupported battle opening protocol")
            self.families = tuple(protocol["families"])
            self._cases = None if cases is None else tuple(map(self._case, cases))
            if self._cases == ():
                raise ValueError("Provide at least one arena in cases")
            count = protocol["features"]
            self.observation_spaces = {side: spaces.Box(0, 1, shape=(count,), dtype=np.float32) for side in SIDES}
            self.action_spaces = {side: spaces.Discrete(protocol["actions"]) for side in SIDES}
            self.state_space = spaces.Box(0, 1, shape=(count * len(SIDES),), dtype=np.float32)
        except BaseException:
            self._worker.__exit__(None, None, None)
            raise

    def observation_space(self, agent):
        return self.observation_spaces[agent]

    def action_space(self, agent):
        return self.action_spaces[agent]

    def _case(self, case):
        seed, family, deployment, variant = case
        seed, variant = operator.index(seed), operator.index(variant)
        if not 0 <= seed < 2**64 or not 0 <= variant < 8:
            raise ValueError("Arena needs a uint64 seed and a layout index between 0 and 7")
        if family not in self.families or deployment not in ("close", "approach"):
            raise ValueError("Unknown arena family or deployment")
        return seed, family, deployment, variant

    def reset(self, seed=None, options=None):
        if self._worker is None:
            raise ClosedEnvironmentError("Battle opening worker is closed")
        if self._failure is not None:
            raise RuntimeError("The failed worker session must be closed")
        if seed is not None or self._rng is None:
            self._seed = secrets.randbits(64) if seed is None else seed
            if self.run_dir is not None and self._heartbeat is None and not 0 <= self._seed < 2**64:
                raise ValueError("F9 run seed must be an unsigned 64-bit integer")
            self._rng, _ = seeding.np_random(self._seed)
        requested = (options or {}).get("case")
        if requested is not None:
            self.case = self._case(requested)
        elif self._cases is not None:
            self.case = self._cases[self._rng.integers(len(self._cases))]
        else:
            self.case = (int(self._rng.bit_generator.random_raw()), self._rng.choice(self.families),
                         self._rng.choice(("close", "approach")), int(self._rng.integers(8)))

        self._arena = self._worker.call("RESET " + " ".join(map(str, self.case)))
        self._observations = {side: np.asarray(raw, dtype=np.float32) / np.float32(127)
                              for side, raw in zip(SIDES, self._arena["observations"], strict=True)}
        self.agents = list(SIDES)
        if self.run_dir is not None and self._heartbeat is None:
            self._start_run()
        infos = {side: dict(case=self.case, arena=self._arena["arena"], tick=self._arena["tick"],
                           horizon=self._arena["horizon"], units=self._arena["units"][index])
                 for index, side in enumerate(SIDES)}
        return {side: value.copy() for side, value in self._observations.items()}, infos

    def state(self):
        if self._number == 0 and not self.agents:
            raise ResetNeeded("Reset the opening environment first")
        return np.concatenate([self._observations[side] for side in SIDES])

    def step(self, actions):
        if not self.agents:
            if not actions:
                return {}, {}, {}, {}, {}
            raise ResetNeeded("Reset the opening environment first")
        if actions.keys() != self.action_spaces.keys() or not all(
                self.action_space(side).contains(actions[side]) for side in SIDES):
            raise ValueError("Provide one valid tactic for each side")
        blue, red = (int(actions[side]) for side in SIDES)
        self._number += 1
        record = self.run_dir is not None and (self._number == 1 or self._number % self.record_every == 0)
        tape = self.run_dir / "battle-attempts" / f"attempt-{self._number:08}.rtsr" if record else None
        label = f"Синие: {self.tactic_names[blue]} · Красные: {self.tactic_names[red]}"
        try:
            result = self._fight(blue, red, tape, label)
        except BaseException as error:
            self._failure = (("cancelled", "Внешний тренер остановлен") if isinstance(error, KeyboardInterrupt)
                             else ("failed", str(error) or type(error).__name__))
            self.agents = []
            raise

        self.agents = []
        self._observations = {side: np.zeros(self.observation_space(side).shape, dtype=np.float32) for side in SIDES}
        rewards = {side: result["win"] * sign for side, sign in zip(SIDES, (1, -1), strict=True)}
        infos = {side: dict(
            case=self.case, arena=self._arena["arena"], ticks=result["tick"] - self._arena["tick"],
            end_hash=result["end_hash"], outcome=rewards[side], score=result["score"] * sign,
            alive=result["alive"][index], enemy_alive=result["alive"][1-index],
            armed=result["armed"][index], enemy_armed=result["armed"][1-index],
            damage=result["damage"][index], enemy_damage=result["damage"][1-index],
            end="disarmed" if result["disarmed"] else "limit",
        ) for index, (side, sign) in enumerate(zip(SIDES, (1, -1), strict=True))}
        if tape is not None:
            for info in infos.values():
                info["tape"] = str(tape)
        return ({side: value.copy() for side, value in self._observations.items()}, rewards,
                dict.fromkeys(SIDES, True), dict.fromkeys(SIDES, False), infos)

    def _fight(self, blue, red, tape, label):
        ordinal = self._number
        if self.run_dir is not None:
            lab.emit("match_plan", directory=self.run_dir, stage=STAGE, step=ordinal, count=1)
        reply = self._worker.call(f"START {blue} {red}" + (f" {tape}" if tape is not None else ""))
        if tape is not None:
            self._publish_live(reply, tape, label)
        budget = 24 if tape is not None else self._arena["horizon"]
        while True:
            reply = self._worker.call(f"ADVANCE {budget}")
            if tape is not None:
                self._publish_live(reply, tape, label)
            if reply["done"]:
                break
        if self.run_dir is not None:
            lab.emit("match", directory=self.run_dir, stage=STAGE, step=ordinal, id=f"battle-{ordinal:08}",
                     arena=self._arena["arena"], side="Allied", opponent=self.tactic_names[red],
                     outcome=reply["win"], score=reply["score"])
            lab.metrics(STAGE, ordinal, directory=self.run_dir, battle_score=reply["score"],
                        battle_reward=reply["win"], win_rate=(reply["win"] + 1) / 2)
        if tape is not None:
            lab.attempt(tape, label, STAGE, ordinal, "battle-attempt", ordinal=ordinal,
                        directory=self.run_dir, arena=self._arena["arena"],
                        score=reply["score"], outcome=reply["win"])
        return reply

    def _publish_live(self, reply, tape, label):
        live = tape.with_suffix(".live.rtsr").relative_to(self.run_dir).as_posix()
        lab.emit("live_battle", directory=self.run_dir, stage=STAGE, step=self._number, ordinal=self._number,
                 tape=live, label=label, tick=reply["tick"], end_hash=reply.get("end_hash"))

    def _start_run(self):
        manifest = {
            "schema": 1, "trainer": "battle", "profile": "self-play", "seed": int(self._seed),
            "threads": self.threads, "python": platform.python_version(),
            "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "worker_sha256": sha256(self._worker_path), "packages": {"pettingzoo": pettingzoo.__version__},
            "parameters": {"watch_every": self.record_every,
                           "tactics": [{"title": name, **metadata} for name, metadata in
                                       zip(self.tactic_names[1:], self._pack_metadata, strict=True)]},
        }
        path = self.run_dir / "run.json"
        staging = path.with_suffix(".tmp")
        staging.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        staging.replace(path)
        lab.stage(STAGE, "Выбор стартовой тактики внешними агентами", directory=self.run_dir)
        self._heartbeat = lab.WorkerHeartbeat(self.run_dir, self._worker.proc)

    def close(self):
        if self._worker is None:
            return
        try:
            if self._heartbeat is not None:
                self._heartbeat.close()
                status, message = self._failure or ("complete", "Внешний тренер закрыл среду")
                lab.terminal(status, message, directory=self.run_dir)
        finally:
            worker, self._worker = self._worker, None
            self.agents = []
            worker.__exit__(None, None, None)
