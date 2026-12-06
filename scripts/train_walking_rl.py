#!/usr/bin/env python3
"""Learn when to interrupt normal game navigation with a short recovery action."""

import argparse
import csv
import datetime
import hashlib
import importlib.util
import itertools
import json
import math
import os
from pathlib import Path
import platform
import queue
import random
import subprocess
import threading

import ml_lab_events as lab
from walking_paired_recovery import PairedRecovery, ROLLOUT_TICKS, training_cases, verification_cases


class Worker:
    def __init__(self, path, threads):
        self.proc = subprocess.Popen(
            [path, "--serve-rl", "--threads", str(threads)],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, encoding="utf-8", bufsize=1,
        )
        self.replies = queue.Queue()
        self.reader = threading.Thread(target=self.read_replies, daemon=True)
        self.reader.start()

    def read_replies(self):
        try:
            for line in self.proc.stdout:
                self.replies.put(line)
        finally:
            self.replies.put(None)

    def call(self, request):
        self.proc.stdin.write(request + "\n")
        self.proc.stdin.flush()
        try:
            reply = self.replies.get(timeout=45)
        except queue.Empty as error:
            raise RuntimeError(f"Walking worker stalled during {request.split()[0]}") from error
        if reply is None:
            raise RuntimeError("Walking worker exited before replying")
        result = json.loads(reply)
        if "error" in result:
            raise RuntimeError(result["error"])
        return result

    def __enter__(self):
        return self

    def __exit__(self, *_):
        try:
            self.proc.stdin.write("QUIT\n")
            self.proc.stdin.flush()
        except OSError:
            pass
        finally:
            self.proc.stdin.close()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
            self.reader.join(timeout=3)
            self.proc.stdout.close()


class Learner:
    def __init__(self, rng, actions, ticks_per_action):
        self.rng = rng
        self.actions = actions
        self.ticks_per_action = ticks_per_action
        self.values = {}
        self.last_reason = None

    @staticmethod
    def key(observation):
        direction, progress, distance, left, ahead, right, previous = observation
        angle = max(-3, min(3, round(direction / 4096)))
        grade = tuple(-1 if height < -3 else 1 if height > 3 else 0 for height in (left, ahead, right))
        return (angle, distance < 48, progress < -0.5, previous != 0, *grade)

    @staticmethod
    def can_recover(reply):
        return reply["ticks"] >= 24 and reply["observation"][1] < 1.0

    def scores(self, reply):
        return self.values.get(self.key(reply["observation"]), [0.03] + [0.0] * (self.actions - 1))

    def select(self, reply, epsilon):
        if not self.can_recover(reply):
            if reply["ticks"] < 24:
                self.last_reason = "starting"
            else:
                self.last_reason = "progress" if reply["observation"][1] >= 1.0 else "route"
            return 0
        if epsilon and self.rng.random() < epsilon:
            self.last_reason = "exploration"
            return self.rng.randrange(self.actions)
        scores = self.scores(reply)
        best = max(range(self.actions), key=scores.__getitem__)
        if scores[best] > scores[0] + 0.01:
            self.last_reason = "learned"
            return best
        self.last_reason = "route"
        return 0

    def update(self, before, action, after):
        if not self.can_recover(before):
            return
        key = self.key(before["observation"])
        scores = self.values.setdefault(key, [0.03] + [0.0] * (self.actions - 1))
        future = 0.0
        if not (after["terminated"] or after["truncated"]):
            next_scores = self.scores(after)
            future = max(next_scores) if self.can_recover(after) else next_scores[0]
        blocks = (after["ticks"] - before["ticks"]) / self.ticks_per_action
        scores[action] += 0.30 * (after["reward"] + 0.97**blocks * future - scores[action])


def episode(worker, case, heartbeat, path=None, learner=None, epsilon=0.0, training=False,
            live_step=None, decisions=None):
    surface, walker, leg, offset = case
    reply = worker.call(f"RESET {surface} {walker} {leg} {offset} {int(path is not None)}")
    if isinstance(learner, PairedRecovery):
        learner.begin(worker, case, training)
    total, overrides = 0.0, 0
    heartbeat.touch()
    live = None
    if live_step is not None:
        live_path = path.with_suffix(".live.rtsr")
        live = dict(ordinal=live_step, stage="rl_walk", step=live_step, label=label(case),
                    tape=live_path.relative_to(lab.run_directory()).as_posix())
        initial = worker.call(f"SNAPSHOT {live_path}")
        lab.emit("live_attempt", **live, **initial, **lab.walking_update(reply), reward=0.0,
                 walking_decisions=decisions)
    while not (reply["terminated"] or reply["truncated"]):
        if decisions is not None and learner is not None:
            learner.last_reason = None
        action = learner.select(reply, epsilon) if learner else 0
        if decisions is not None:
            reason = learner.last_reason if learner else "rules"
            decisions.append((reply["ticks"], reason or "unknown"))
        previous = reply
        reply = worker.call(f"STEP {action}")
        if training:
            learner.update(previous, action, reply)
        total += reply["reward"]
        overrides += int(action != 0)
        if live is not None and "end_hash" not in reply:
            lab.emit("live_attempt", **live, tick=reply["tick"], commands=reply["commands"],
                     **lab.walking_update(reply), reward=round(total, 6), walking_decisions=decisions)
    if path is not None:
        worker.call(f"SAVE {path}")
    if live is not None:
        lab.emit("live_attempt", **live, tick=reply["tick"], commands=reply["commands"],
                 end_hash=reply["end_hash"], **lab.walking_update(reply), reward=round(total, 6),
                 walking_decisions=decisions)
    return {"reward": round(total, 6), "arrived": reply["arrived"],
            "ticks": reply["ticks"], "overrides": overrides, "goal": reply.get("goal")}


def load_learner(args, protocol, rng):
    saved = json.loads(args.policy.read_text(encoding="utf-8")) if args.policy is not None else None
    if saved is not None and saved["version"] != protocol["version"]:
        raise ValueError("The policy and worker use different action sets")
    numpy_available = importlib.util.find_spec("numpy") is not None
    can_learn = protocol.get("lookahead") and numpy_available
    if saved is not None:
        paired = saved.get("kind") == "paired-recovery"
    else:
        paired = args.method == "paired" or (args.method == "auto" and can_learn)
    if paired:
        if not numpy_available or (saved is None and not can_learn):
            raise RuntimeError("Парное обучение требует NumPy и train_walking_ml с LOOKAHEAD")
        return PairedRecovery(rng, protocol["actions"], saved)

    learner = Learner(rng, protocol["actions"], protocol["ticks_per_action"])
    if saved is not None:
        for row in saved["table"]:
            key, values = tuple(row["state"]), row["values"]
            if len(key) != 7 or len(values) != learner.actions or not all(math.isfinite(v) for v in values):
                raise ValueError("Invalid walking policy table")
            learner.values[key] = values
    return learner


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--run-dir", type=Path, required=True)
    parser.add_argument("--episodes", type=int, default=24)
    parser.add_argument("--threads", type=int, default=2)
    parser.add_argument("--seed", type=int, default=20261205)
    parser.add_argument("--policy", type=Path, help="Evaluate a saved walking policy without learning")
    parser.add_argument("--curriculum", choices=("fixed", "varied"), default="fixed")
    parser.add_argument("--method", choices=("auto", "table", "paired"), default="table")
    parser.add_argument("--managed", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.episodes < 1 or not 1 <= args.threads <= 6 or not 0 <= args.seed < 2**64:
        parser.error("episodes must be positive, threads 1–6, seed must be an unsigned 64-bit integer")

    run = args.run_dir.resolve()
    if args.managed:
        if lab.run_directory() != run or not (run / "run.json").is_file() or args.policy is not None:
            parser.error("The managed walking run must be initialized by the laboratory")
    else:
        run.mkdir(parents=True)
    os.environ["RTS_ML_RUN"] = str(run)
    attempts, checks = run / "attempts", run / "course-checks"
    attempts.mkdir()
    checks.mkdir()
    heartbeat = run / "runner.heartbeat"
    manifest = {
        "schema": 1, "trainer": "walking", "profile": "quick", "seed": args.seed, "threads": args.threads,
        "python": platform.python_version(),
        "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "worker_sha256": hashlib.sha256(args.worker.read_bytes()).hexdigest(),
        "parameters": {"watch_every": 6, "engine_courses": True},
    }
    manifest_path = run / "run.json"
    if args.managed:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if args.curriculum == "varied" and args.policy is None:
        manifest["parameters"]["curriculum"] = "varied"
    rng = random.Random(args.seed)
    fit = [(surface, walker, leg, offset)
           for surface in ("stairs", "canyon", "side-slope", "boulders")
           for walker, leg in (("strider", 2), ("spider", 5))
           for offset in (-40, 40)]
    heldout = [(surface, walker, leg, offset)
               for surface in ("forest-hills", "split-stair", "craters", "water")
               for walker, leg in (("strider", 1), ("spider", 3))
               for offset in (-68, 68)]
    totals = {"rules": [], "candidate": []}
    try:
        with Worker(args.worker.resolve(), args.threads) as worker:
            protocol = worker.call("HELLO")
            if protocol["version"] != 3:
                raise RuntimeError("Unsupported walking RL protocol")
            live_commands = bool(protocol.get("live_commands")) and args.policy is None
            if args.managed and not live_commands:
                raise RuntimeError("Воркер не поддерживает эфир обучения. Обновите train_walking_ml.")
            learner = load_learner(args, protocol, rng)
            paired = isinstance(learner, PairedRecovery)
            manifest["parameters"]["rl_live_commands"] = live_commands
            manifest["parameters"]["learning_method"] = "paired" if paired else "table"
            if paired and args.policy is None:
                manifest["parameters"].update(lookahead_ticks=ROLLOUT_TICKS, curriculum="paired")
            if paired:
                heldout = verification_cases(args.episodes)
            if args.managed:
                # F9 reads the launch manifest while the worker starts. Publish detected capabilities separately.
                learning = run / "learning.json"
                staging = learning.with_suffix(".tmp")
                staging.write_text(json.dumps(manifest["parameters"], indent=2) + "\n", encoding="utf-8")
                staging.replace(learning)
                lab.artifact(learning, "Способ обучения", "prepare")
            else:
                manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
            policy = run / "policy.json"
            if args.policy is None:
                order = (training_cases(args.seed, args.episodes) if paired else
                         varied_cases(args.seed, args.episodes) if args.curriculum == "varied" else None)
                train(worker, learner, fit, attempts, heartbeat, args.episodes, live_commands, order)
            if paired:
                model = learner.policy(protocol["version"])
                if args.policy is None:
                    labels = run / "recovery-labels.json"
                    labels.write_text(json.dumps(learner.samples, indent=2) + "\n", encoding="utf-8")
                    lab.artifact(labels, "Результаты пробных шагов", "rl_walk", args.episodes)
            else:
                model = dict(version=protocol["version"],
                             table=[{"state": key, "values": values} for key, values in learner.values.items()])
            policy.write_text(json.dumps(model, indent=2) + "\n", encoding="utf-8")
            lab.artifact(policy, "Модель восстановления" if paired else "Таблица действий",
                         "rl_walk", 0 if args.policy else args.episodes, "checkpoint")
            lab.stage("rl_verify", "Те же маршруты для модели и обычных правил", len(heldout))
            for index, case in enumerate(heldout):
                for role, policy_runner, title in (("rules", None, "Обычные правила"),
                                                    ("candidate", learner, "Модель с подкреплением")):
                    record = checks / f"{index}-{role}.rtsr"
                    decisions = []
                    result = episode(worker, case, heartbeat, record, policy_runner, decisions=decisions)
                    totals[role].append({"case": case, **result})
                    lab.attempt(record, f"{title} · {label(case)}", "rl_verify", 0, "walking-check",
                                candidate=role, course=index, split="HOLDOUT", score=result["reward"],
                                outcome=int(result["arrived"]), walking_decisions=decisions,
                                walking_goal=result["goal"])
                lab.metrics("rl_verify", index + 1,
                            finish_rate=100 * sum(row["arrived"] for row in totals["candidate"]) / (index + 1),
                            baseline_finish_rate=100 * sum(row["arrived"] for row in totals["rules"]) / (index + 1))
            for step, role in enumerate(("rules", "candidate")):
                lab.emit("course_progress", step=step, is_final=step == 1,
                         weights="rules" if step == 0 else "sha256:" + hashlib.sha256(policy.read_bytes()).hexdigest(),
                         courses=[dict(id=index, label=label(row["case"], compact=True), holdout=True, score=row["reward"])
                                  for index, row in enumerate(totals[role])])
            report = run / "evaluation.csv"
            with report.open("w", encoding="utf-8", newline="") as stream:
                writer = csv.writer(stream)
                writer.writerow(("policy", "surface", "walker", "lost_leg", "offset", "arrived", "ticks", "reward", "overrides"))
                for role, results in totals.items():
                    for row in results:
                        writer.writerow([role, *row["case"], row["arrived"], row["ticks"], row["reward"], row["overrides"]])
            lab.artifact(report, "Парная проверка на новых трассах", "rl_verify")
        for role, results in totals.items():
            print(f"{role}: {sum(row['arrived'] for row in results)}/{len(results)} finished, "
                  f"{sum(row['ticks'] for row in results)} ticks, "
                  f"{sum(row['overrides'] for row in results)} recovery actions", flush=True)
    except KeyboardInterrupt:
        if not args.managed:
            lab.terminal("stopped", "Прогон остановлен")
        raise
    except Exception as error:
        if not args.managed:
            if not manifest_path.exists():
                manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
            lab.terminal("failed", str(error))
        raise
    if not args.managed:
        lab.terminal("complete", "Проверка закончена")


def label(case, compact=False):
    surface, walker, leg, offset = case
    terrain = {"stairs": "Лестница", "canyon": "Овраг", "side-slope": "Косогор",
               "boulders": "Валуны", "forest-hills": "Лесные холмы",
               "split-stair": "Разломанные уступы", "craters": "Воронки", "water": "Брод",
               "rubble": "Завалы", "forest": "Лес", "hills": "Террасы", "sand": "Дюны"}
    unit = {"strider": "Страйдер", "spider": "Паук"}
    surface_title = terrain.get(surface, surface)
    walker_title = unit.get(walker, walker)
    if compact:
        return f"{surface_title} · {walker_title} · {offset:+}"
    condition = "без повреждений" if leg == "-" else f"потеря ноги {leg + 1}"
    return f"{surface_title} · {walker_title} · {condition} · цель {offset:+}"


def varied_cases(seed, count):
    rng = random.Random(seed)
    all_surfaces = ("stairs", "canyon", "side-slope", "boulders")
    first_end, second_end = (count + 3) // 4, (7 * count + 11) // 12
    stages = (
        (first_end, ("stairs", "boulders"),
         (("strider", "-"), ("strider", 1), ("spider", "-"), ("spider", 3)), (-40, 40)),
        (second_end - first_end, all_surfaces,
         (("strider", "-"), ("strider", 1), ("spider", "-"), ("spider", 3), ("spider", 5)), (-52, 52)),
        (count - second_end, all_surfaces,
         (("strider", 1), ("strider", 2), ("spider", 3), ("spider", 5), ("spider", 6)), (-68, 68)),
    )
    for attempts, surfaces, units, offsets in stages:
        cases = list(itertools.product(surfaces, units, offsets))
        for index in range(attempts):
            if index % len(cases) == 0:
                rng.shuffle(cases)
            surface, (walker, leg), offset = cases[index % len(cases)]
            yield surface, walker, leg, offset


def train(worker, learner, fit, attempts, heartbeat, count, live_commands, case_order=None):
    paired = isinstance(learner, PairedRecovery)
    description = ("Сравнение вариантов шага на сложных трассах" if paired else
                   "Целые и повреждённые шагоходы на разных трассах" if case_order is not None else "Обучение с подкреплением")
    lab.stage("rl_walk", description, count)
    wins = 0
    for index in range(1, count + 1):
        if case_order is None:
            if (index - 1) % len(fit) == 0:
                learner.rng.shuffle(fit)
            case = fit[(index - 1) % len(fit)]
        else:
            case = next(case_order)
        record = attempts / f"attempt-{index:08}.rtsr" if index == 1 or index % 6 == 0 else None
        epsilon = 0.7 - 0.6 * (index - 1) / max(count - 1, 1)
        live_step = index if record is not None and live_commands else None
        decisions = [] if record is not None else None
        result = episode(worker, case, heartbeat, record, learner, epsilon, training=True,
                         live_step=live_step, decisions=decisions)
        wins += result["arrived"]
        metrics = dict(reward=result["reward"], finish_rate=100 * wins / index)
        if paired:
            metrics["recovery_branches"] = len(learner.samples) * learner.actions
        lab.metrics("rl_walk", index, **metrics)
        if record is not None:
            outcome = "Финиш" if result["arrived"] else "Без финиша"
            lab.attempt(record, f"{label(case)} · {outcome}", "rl_walk", index, "walking-attempt",
                        ordinal=index, score=result["reward"], outcome=int(result["arrived"]),
                        walking_decisions=decisions, walking_goal=result["goal"])


if __name__ == "__main__":
    main()
