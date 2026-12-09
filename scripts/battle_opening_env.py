"""PettingZoo environments for simultaneous tactics in native RTS Vox skirmishes."""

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
from battle_tactics_policy import arena_title
from rl_worker import SimulatorWorker
from train_battle_meta_rl import sha256, tactic_titles


SIDES = ("blue", "red")
TRIAL_REPORT_TICKS = 80
STAGE = "rl_battle"
VERIFY_STAGE = "seeded_verify"
PROBE_STAGE = "battle_probes"


class BattleOpeningEnv(ParallelEnv):
    """Choose one tactic per side from the same observation of an arena."""

    metadata = {"name": "rtsvox_battle_opening_v0", "render_modes": [], "is_parallelizable": True}
    render_mode = None
    decision_ticks = None
    observation_format = "summary"
    mixed_armies = False

    def __init__(self, worker, packs, *, cases=None, threads=1, run_dir=None, record_every=6,
                 announce_stage=True, continuous_live=False, managed=False):
        self.threads = operator.index(threads)
        if not 1 <= self.threads <= 6:
            raise ValueError("Worker threads must be between 1 and 6")
        self.record_every = operator.index(record_every)
        self.announce_stage = announce_stage
        self.continuous_live = continuous_live
        self._managed = bool(managed)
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
            self.run_dir.mkdir(parents=True, exist_ok=self._managed)
            (self.run_dir / "battle-attempts").mkdir(exist_ok=self._managed)
            snapshots = self.run_dir / "packs"
            snapshots.mkdir(exist_ok=self._managed)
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
        self._training_attempts = 0
        self._warmup_probe = None
        self._verification = None
        self._verification_broadcasts = 0
        self._episode = None
        self._live_replays = (lab.LiveReplayBuffer(self.run_dir / "battle-live")
                              if self.run_dir is not None and self.continuous_live else None)
        self._trial_next_report = None
        mode = (["--serve-battle-opening"] if self.decision_ticks is None
                else ["--serve-battle-tactics", str(self.decision_ticks)])
        if self.observation_format == "roster":
            mode.append("--roster-observations")
        self._worker = SimulatorWorker(
            [self._worker_path, *mode, *paths], "Battle worker",
            env={**os.environ, "RTS_ML_THREADS": str(self.threads)},
        )
        try:
            protocol = self._worker.call("HELLO")
            self._live_stats = protocol.get("live_stats") is True
            version = 1 if self.decision_ticks is None else (3 if self.observation_format == "roster" else 2)
            if protocol["version"] != version or protocol["actions"] != len(self.tactic_names):
                raise RuntimeError("Unsupported battle protocol")
            self.families = tuple(protocol["families"])
            self._cases = None if cases is None else tuple(map(self._case, cases))
            if self._cases == ():
                raise ValueError("Provide at least one arena in cases")
            count = protocol["features"]
            self.observation_layout = protocol.get("layout") if version == 3 else None
            self._observation_scale = np.float32(127)
            if self.observation_layout is not None:
                layout = self.observation_layout
                expected = len(layout["global_fields"]) + 2 * layout["team_slots"] * len(layout["unit_fields"])
                if count != expected or layout["scale"] <= 0 or layout["team_slots"] <= 0:
                    raise RuntimeError("Invalid roster observation layout")
                self._observation_scale = np.float32(layout["scale"])
            elif version == 3:
                raise RuntimeError("The worker did not report the roster observation layout")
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
        options = options or {}
        requested = options.get("case")
        side = options.get("candidate_side")
        if side is not None and side not in SIDES:
            raise ValueError("candidate_side must be blue or red")
        round_number = options.get("round")
        if round_number is not None:
            round_number = operator.index(round_number)
            if not 1 <= round_number <= np.iinfo(np.uint32).max:
                raise ValueError("The training round must be a positive uint32")
        verification = options.get("verification")
        if verification is not None:
            pair, role = verification
            pair = operator.index(pair)
            if not (self.continuous_live and self.run_dir is not None and self.decision_ticks is not None
                    and round_number is None and side in SIDES and 1 <= pair <= np.iinfo(np.uint32).max
                    and role in ("rules", "candidate")):
                raise ValueError("A live verification needs a paired role and side in an observable tactics run")
            verification = pair, role
        probe = options.get("warmup_probe")
        if probe is not None and probe is not False:
            probe = operator.index(probe)
            if not (self.continuous_live and self.run_dir is not None and self.decision_ticks is not None
                    and round_number is None and verification is None and side == "blue"
                    and 0 <= probe < len(self.tactic_names)):
                raise ValueError("A live warm-up probe needs an observable tactics run and a valid blue tactic")
        if requested is not None:
            self.case = self._case(requested)
        elif self._cases is not None:
            self.case = self._cases[self._rng.integers(len(self._cases))]
        else:
            self.case = (int(self._rng.bit_generator.random_raw()), self._rng.choice(self.families),
                         self._rng.choice(("close", "approach")), int(self._rng.integers(8)))

        self._abort_episode()
        self._candidate_side = side
        self._round = round_number
        self._opponent = options.get("opponent")
        self._verification = verification
        self._warmup_probe = probe
        self._tactical_decisions = []
        request = "RESET " + " ".join(map(str, self.case))
        if self.mixed_armies and self.case[1] != "tanks10":
            request += " mixed"
        self._arena = self._worker.call(request)
        self._decision_tick = self._arena["tick"]
        self.agents = list(SIDES)
        if self.run_dir is not None and self._heartbeat is None:
            self._start_run()
        return self._observe(self._arena)

    def _observe(self, observation):
        self._observations = {side: np.asarray(raw, dtype=np.float32) / self._observation_scale
                              for side, raw in zip(SIDES, observation["observations"], strict=True)}
        infos = {side: dict(case=self.case, arena=observation["arena"], tick=observation["tick"],
                           horizon=observation["horizon"], units=observation["units"][index])
                 for index, side in enumerate(SIDES)}
        return {side: value.copy() for side, value in self._observations.items()}, infos

    def state(self):
        if self._number == 0 and not self.agents:
            raise ResetNeeded("Reset the opening environment first")
        return np.concatenate([self._observations[side] for side in SIDES])

    def step(self, actions, *, sampled_probability_bps=None):
        if not self.agents:
            if not actions:
                return {}, {}, {}, {}, {}
            raise ResetNeeded("Reset the opening environment first")
        if actions.keys() != self.action_spaces.keys() or not all(
                self.action_space(side).contains(actions[side]) for side in SIDES):
            raise ValueError("Provide one valid tactic for each side")
        blue, red = (int(actions[side]) for side in SIDES)
        try:
            if self._episode is None:
                self._begin_episode(blue, red)
            else:
                self._worker.call(f"DECIDE {blue} {red}")
            tape, label, archive = self._episode
            model_check = self._verification is not None and self._verification[1] == "candidate"
            if tape is not None and self._candidate_side is not None and (sampled_probability_bps is not None or model_check):
                self._tactical_decisions.append((self._decision_tick, int(actions[self._candidate_side]),
                                                 sampled_probability_bps))
            result = self._advance(tape, label)
            if not result["done"]:
                self._decision_tick = result["tick"]
                observations, infos = self._observe(self._worker.call("OBSERVE"))
                return (observations, dict.fromkeys(SIDES, 0), dict.fromkeys(SIDES, False),
                        dict.fromkeys(SIDES, False), infos)
            self._report_result(result, tape if archive else None, label,
                                blue if self._candidate_side == "red" else red)
            self._episode = None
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
        if tape is not None and archive:
            for info in infos.values():
                info["tape"] = str(tape)
        return ({side: value.copy() for side, value in self._observations.items()}, rewards,
                dict.fromkeys(SIDES, True), dict.fromkeys(SIDES, False), infos)

    def _begin_episode(self, blue, red):
        if self._warmup_probe is False:
            self._worker.call(f"START {blue} {red}")
            self._episode = None, "", False
            return
        self._number += 1
        if self._warmup_probe is not None:
            archive = True
        elif self._verification is None:
            self._training_attempts += 1
            archive = self._training_attempts == 1 or self._training_attempts % self.record_every == 0
        else:
            _, role = self._verification
            if role == "rules":
                self._verification_broadcasts += 1
            count = self._verification_broadcasts
            archive = count == 1 or count % self.record_every == 0
        archive = self.run_dir is not None and archive
        tape = None
        if archive:
            tape = self.run_dir / "battle-attempts" / f"attempt-{self._number:08}.rtsr"
        elif self._live_replays is not None:
            tape = self._live_replays.allocate(self._number)
        if self.decision_ticks is None:
            label = f"Синие: {self.tactic_names[blue]} · Красные: {self.tactic_names[red]}"
        else:
            _, family, deployment, _ = self.case
            label = arena_title(family, deployment, self._arena["units"], self.mixed_armies)
        if self._warmup_probe is not None:
            role = "Правила" if self._warmup_probe == 0 else f"Пробуем «{self.tactic_names[self._warmup_probe]}»"
            label = f"{role} за синих · {label}"
        elif self._verification is not None:
            title = "Обычные правила" if role == "rules" else "Обученная модель"
            side = "синих" if self._candidate_side == "blue" else "красных"
            label = f"{title} за {side} · {label}"
        elif self._candidate_side is not None:
            label += " · Модель за синих" if self._candidate_side == "blue" else " · Модель за красных"
        if self.run_dir is not None and self._round is None and self._verification is None and self._warmup_probe is None:
            lab.emit("match_plan", directory=self.run_dir, stage=STAGE, step=self._training_attempts, count=1)
        reply = self._worker.call(f"START {blue} {red}" + (f" {tape}" if tape is not None else ""))
        self._episode = tape, label, archive
        self._trial_next_report = None
        if tape is not None:
            self._publish_live(reply, tape, label)
        elif self.run_dir is not None and self._live_stats and self._verification is None and self._warmup_probe is None:
            self._inspect_trial(label)

    def _advance(self, tape, label):
        budget = 24 if tape is not None else (
            TRIAL_REPORT_TICKS if self._trial_next_report is not None else self._arena["horizon"]
        )
        while True:
            reply = self._worker.call(f"ADVANCE {budget}")
            if tape is not None:
                self._publish_live(reply, tape, label)
            elif self._trial_next_report is not None:
                if reply["done"]:
                    self._publish_trial(reply["tick"], label, finished=True)
                    self._trial_next_report = None
                elif reply["tick"] >= self._trial_next_report:
                    self._inspect_trial(label)
            if reply["done"] or reply.get("ready"):
                return reply

    def _report_result(self, reply, tape, label, opposing_tactic):
        ordinal = self._number
        step = self._round or self._training_attempts
        side = "Enemy" if self._candidate_side == "red" else "Allied"
        sign = -1 if side == "Enemy" else 1
        score, outcome = sign * reply["score"], sign * reply["win"]
        if self._warmup_probe is not None:
            if tape is not None:
                role = "rules" if self._warmup_probe == 0 else "probe"
                lab.attempt(tape, label, PROBE_STAGE, 1, "battle-attempt", ordinal=ordinal,
                            directory=self.run_dir, arena=self._arena["arena"], score=score,
                            outcome=outcome, side=side, candidate=role, tactic_probe_tick=0)
            return
        if self._verification is not None:
            _, role = self._verification
            if tape is not None:
                lab.attempt(tape, label, VERIFY_STAGE, 0, "battle-attempt", ordinal=ordinal,
                            directory=self.run_dir, arena=self._arena["arena"], score=score,
                            outcome=outcome, side=side, candidate=role, split="HOLDOUT_UNSEEN",
                            tactical_decisions=self._tactical_decisions)
            return
        if self.run_dir is not None:
            opponent = self._opponent or (
                self.tactic_names[opposing_tactic] if self.decision_ticks is None else "Внешний агент"
            )
            lab.emit("match", directory=self.run_dir, stage=STAGE, step=step, id=f"battle-{ordinal:08}",
                     arena=self._arena["arena"], side=side, opponent=opponent, outcome=outcome, score=score)
            if self._round is None:
                lab.metrics(STAGE, step, directory=self.run_dir, battle_score=score,
                            battle_reward=outcome, win_rate=(outcome + 1) / 2)
        if tape is not None:
            lab.attempt(tape, label, STAGE, step, "battle-attempt", ordinal=ordinal,
                        directory=self.run_dir, arena=self._arena["arena"],
                        score=score, outcome=outcome, side=side if self._candidate_side else None,
                        tactical_decisions=self._tactical_decisions)

    def _abort_episode(self):
        if self._episode is not None:
            tape, label, _ = self._episode
            if self.decision_ticks is not None:
                reply = self._worker.call("ABORT")
                if tape is not None:
                    self._publish_live(reply, tape, label)
                elif self._trial_next_report is not None:
                    self._publish_trial(reply["tick"], label, finished=True)
                    self._trial_next_report = None
            else:
                self._trial_next_report = None
            self._episode = None

    def _inspect_trial(self, label):
        state = self._worker.call("STATS")
        self._publish_trial(state["tick"], label, progress=state["battle_progress"])
        self._trial_next_report = state["tick"] + TRIAL_REPORT_TICKS

    def _publish_trial(self, tick, label, *, progress=None, finished=False):
        lab.emit("battle_trial", directory=self.run_dir, ordinal=self._number, step=self._round or self._training_attempts,
                 label=label, tick=tick, battle_progress=progress, finished=finished, opponent=self._opponent)

    def _publish_live(self, reply, tape, label):
        live = tape.with_suffix(".live.rtsr").relative_to(self.run_dir).as_posix()
        tactics = {} if self.decision_ticks is None else {"tactic_switches": reply.get("switches", [])}
        if self._tactical_decisions:
            tactics["tactical_decisions"] = self._tactical_decisions
        progress = reply.get("battle_progress")
        if reply.get("done"):
            progress = {name: reply[name] for name in ("alive", "armed", "damage")}
        side = {"blue": "Allied", "red": "Enemy"}.get(self._candidate_side)
        stage, step = STAGE, self._round or self._training_attempts
        if self._warmup_probe is not None:
            stage, step = PROBE_STAGE, 1
            tactics["candidate"] = "rules" if self._warmup_probe == 0 else "probe"
        elif self._verification is not None:
            stage, step = VERIFY_STAGE, self._verification[0]
            tactics["candidate"] = self._verification[1]
        lab.emit("live_battle", directory=self.run_dir, stage=stage, step=step, ordinal=self._number,
                 tape=live, label=label, tick=reply["tick"], end_hash=reply.get("end_hash"),
                 battle_progress=progress, side=side, opponent=self._opponent, **tactics)

    def _start_run(self):
        path = self.run_dir / "run.json"
        existing = json.loads(path.read_text(encoding="utf-8")) if self._managed and path.is_file() else {}
        existing_parameters = dict(existing.get("parameters", {}))
        existing_packages = dict(existing.get("packages", {}))
        existing_packages["pettingzoo"] = pettingzoo.__version__
        existing_parameters.update(
            watch_every=self.record_every, continuous_live=self.continuous_live,
            tactics=[{"title": name, **metadata} for name, metadata in
                     zip(self.tactic_names[1:], self._pack_metadata, strict=True)],
        )
        manifest = {
            **existing,
            "schema": 1, "trainer": "battle", "profile": "self-play", "seed": int(self._seed),
            "threads": existing.get("threads", self.threads), "python": platform.python_version(),
            "started_at": existing.get("started_at") or datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "worker_sha256": sha256(self._worker_path), "packages": existing_packages,
            "parameters": existing_parameters,
        }
        if self.decision_ticks is not None:
            manifest["parameters"].update(decision_ticks=self.decision_ticks,
                                          observation=self.observation_format, mixed_armies=self.mixed_armies)
            if self.observation_layout is not None:
                manifest["parameters"]["observation_layout"] = self.observation_layout
        staging = path.with_suffix(".tmp")
        staging.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        lab.replace_with_retry(staging, path)
        label = ("Выбор стартовой тактики внешними агентами" if self.decision_ticks is None
                 else "Внешние агенты выбирают тактику по ходу каждого боя")
        if self.announce_stage:
            lab.stage(STAGE, label, directory=self.run_dir, preview="live")
        self._heartbeat = lab.WorkerHeartbeat(self.run_dir, self._worker.proc)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self, *, status=None, message=None):
        if self._worker is None:
            return
        try:
            if self._heartbeat is not None:
                self._heartbeat.close()
                status, message = self._failure or (status or "complete", message or "Внешний тренер закрыл среду")
                if self._failure is None:
                    try:
                        self._abort_episode()
                    except (OSError, RuntimeError) as error:
                        status, message = "failed", str(error)
                if not self._managed:
                    lab.terminal(status, message, directory=self.run_dir)
            if self._live_replays is not None:
                self._live_replays.close()
        finally:
            worker, self._worker = self._worker, None
            self.agents = []
            worker.__exit__(None, None, None)


class BattleTacticsEnv(BattleOpeningEnv):
    """Choose one tactic per side at each decision window of a live skirmish."""

    metadata = {**BattleOpeningEnv.metadata, "name": "rtsvox_battle_tactics_v0"}

    def __init__(self, worker, packs, *, decision_ticks=80, observation="summary", mixed_armies=False, **kwargs):
        self.decision_ticks = operator.index(decision_ticks)
        if not 1 <= self.decision_ticks <= np.iinfo(np.uint32).max:
            raise ValueError("Decision interval must be a positive uint32")
        if observation not in ("summary", "roster"):
            raise ValueError("Observation format must be summary or roster")
        if not isinstance(mixed_armies, bool):
            raise TypeError("mixed_armies must be a boolean")
        self.observation_format = observation
        self.mixed_armies = mixed_armies
        if observation == "roster":
            self.metadata = {**self.metadata, "name": "rtsvox_battle_tactics_roster_v0"}
        super().__init__(worker, packs, **kwargs)
