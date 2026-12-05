#!/usr/bin/env python3
"""Learn when to interrupt normal game navigation with a short recovery action."""

import argparse
import csv
import datetime
import hashlib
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
            return 0
        if epsilon and self.rng.random() < epsilon:
            return self.rng.randrange(self.actions)
        scores = self.scores(reply)
        best = max(range(self.actions), key=scores.__getitem__)
        return best if scores[best] > scores[0] + 0.01 else 0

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


def episode(worker, case, heartbeat, path=None, learner=None, epsilon=0.0, training=False, live_step=None):
    surface, walker, leg, offset = case
    reply = worker.call(f"RESET {surface} {walker} {leg} {offset} {int(path is not None)}")
    total, overrides = 0.0, 0
    heartbeat.touch()
    live = None
    if live_step is not None:
        live_path = path.with_suffix(".live.rtsr")
        live = dict(ordinal=live_step, stage="rl_walk", step=live_step, label=label(case),
                    tape=live_path.relative_to(lab.run_directory()).as_posix())
        initial = worker.call(f"SNAPSHOT {live_path}")
        lab.emit("live_attempt", **live, **initial, reward=0.0)
    while not (reply["terminated"] or reply["truncated"]):
        action = learner.select(reply, epsilon) if learner else 0
        previous = reply
        reply = worker.call(f"STEP {action}")
        if training:
            learner.update(previous, action, reply)
        total += reply["reward"]
        overrides += int(action != 0)
        if live is not None and "end_hash" not in reply:
            lab.emit("live_attempt", **live, tick=reply["tick"], commands=reply["commands"],
                     reward=round(total, 6))
    if path is not None:
        worker.call(f"SAVE {path}")
    if live is not None:
        lab.emit("live_attempt", **live, tick=reply["tick"], commands=reply["commands"],
                 end_hash=reply["end_hash"], reward=round(total, 6))
    return {"reward": round(total, 6), "arrived": reply["arrived"],
            "ticks": reply["ticks"], "overrides": overrides}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--run-dir", type=Path, required=True)
    parser.add_argument("--episodes", type=int, default=24)
    parser.add_argument("--threads", type=int, default=2)
    parser.add_argument("--seed", type=int, default=20261205)
    parser.add_argument("--policy", type=Path, help="Evaluate a saved table without learning")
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
            manifest["parameters"]["rl_live_commands"] = live_commands
            if not args.managed:
                manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
            learner = Learner(rng, protocol["actions"], protocol["ticks_per_action"])
            policy = run / "policy.json"
            if args.policy is not None:
                saved = json.loads(args.policy.read_text(encoding="utf-8"))
                if saved["version"] != protocol["version"]:
                    raise ValueError("The policy and worker use different action sets")
                for row in saved["table"]:
                    key, values = tuple(row["state"]), row["values"]
                    if len(key) != 7 or len(values) != learner.actions or not all(math.isfinite(v) for v in values):
                        raise ValueError("Invalid walking policy table")
                    learner.values[key] = values
            else:
                train(worker, learner, fit, attempts, heartbeat, args.episodes, live_commands)
            table = dict(version=protocol["version"],
                         table=[{"state": key, "values": values} for key, values in learner.values.items()])
            policy.write_text(json.dumps(table, indent=2) + "\n", encoding="utf-8")
            lab.artifact(policy, "Таблица действий", "rl_walk", 0 if args.policy else args.episodes, "checkpoint")
            lab.stage("rl_verify", "Те же маршруты для модели и обычных правил", len(heldout))
            for index, case in enumerate(heldout):
                for role, policy_runner, title in (("rules", None, "Обычные правила"),
                                                    ("candidate", learner, "Модель с подкреплением")):
                    record = checks / f"{index}-{role}.rtsr"
                    result = episode(worker, case, heartbeat, record, policy_runner)
                    totals[role].append({"case": case, **result})
                    lab.attempt(record, f"{title} · {label(case)}", "rl_verify", 0, "walking-check",
                                candidate=role, course=index, split="HOLDOUT", score=result["reward"],
                                outcome=int(result["arrived"]))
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
               "split-stair": "Разломанные уступы", "craters": "Воронки", "water": "Брод"}
    unit = {"strider": "Страйдер", "spider": "Паук"}
    if compact:
        return f"{terrain[surface]} · {unit[walker]} · {offset:+}"
    return f"{terrain[surface]} · {unit[walker]} · потеря ноги {leg + 1} · цель {offset:+}"


def train(worker, learner, fit, attempts, heartbeat, count, live_commands):
    lab.stage("rl_walk", "Обучение с подкреплением", count)
    wins = 0
    for index in range(1, count + 1):
        if (index - 1) % len(fit) == 0:
            learner.rng.shuffle(fit)
        case = fit[(index - 1) % len(fit)]
        record = attempts / f"attempt-{index:08}.rtsr" if index == 1 or index % 6 == 0 else None
        epsilon = 0.7 - 0.6 * (index - 1) / max(count - 1, 1)
        live_step = index if record is not None and live_commands else None
        result = episode(worker, case, heartbeat, record, learner, epsilon, training=True, live_step=live_step)
        wins += result["arrived"]
        lab.metrics("rl_walk", index, reward=result["reward"], finish_rate=100 * wins / index)
        if record is not None:
            outcome = "Финиш" if result["arrived"] else "Без финиша"
            lab.attempt(record, f"{label(case)} · {outcome}", "rl_walk", index, "walking-attempt",
                        ordinal=index, score=result["reward"], outcome=int(result["arrived"]))


if __name__ == "__main__":
    main()
