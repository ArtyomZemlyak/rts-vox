#!/usr/bin/env python3
"""Learn an opening route or a recovery action for native walking courses."""

import argparse
import csv
from dataclasses import dataclass
import datetime
import hashlib
import importlib.util
import itertools
import json
import math
import os
from pathlib import Path
import platform
import random

import ml_lab_events as lab
from rl_worker import SimulatorWorker
from walking_courses import START_CHECK, orientations, seeded_course_plan, start_route_plan, training_cases, verification_cases
from walking_paired_recovery import PairedRecovery, ROLLOUT_TICKS
from walking_start_route import DEBRIS_KIND, KIND as START_ROUTE_KIND, METHODS as START_ROUTE_METHODS, StartRoute


class Worker(SimulatorWorker):
    def __init__(self, path, threads):
        super().__init__([path, "--serve-rl", "--threads", str(threads)], "Walking worker")


@dataclass(frozen=True)
class VerificationBroadcast:
    path: Path
    pair: int
    controller: str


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
            live_step=None, decisions=None, *, mirrored=False, course_seed=None, telemetry_step=None,
            keep_recording=True, prepared_leg_loss=False, verification_broadcast=None):
    surface, walker, leg, offset = case
    suffix = " no-debris" if prepared_leg_loss and leg != "-" else ""
    if mirrored:
        suffix += " mirror"
    reset = "RESET" if course_seed is None else f"RESET_VARIANT {course_seed}"
    recording = path is not None or verification_broadcast is not None
    reply = worker.call(f"{reset} {surface} {walker} {leg} {offset} {int(recording)}{suffix}")
    if course_seed is not None and reply.get("course_seed") != course_seed:
        raise RuntimeError("Воркер не подтвердил номер варианта карты")
    physical_case = case
    if mirrored:
        physical_leg = reply["lost_leg"]
        if (leg == "-") != (physical_leg is None):
            raise RuntimeError("Воркер изменил число повреждённых ног на зеркальной трассе")
        physical_case = (surface, walker, "-" if physical_leg is None else physical_leg, -offset)
    heartbeat.touch()
    starting = isinstance(learner, StartRoute)
    if starting:
        learner.begin(worker, physical_case, training, prepared_leg_loss=prepared_leg_loss)
    elif isinstance(learner, PairedRecovery):
        learner.begin(worker, physical_case, training, mirrored=mirrored, course_seed=course_seed)
    opening = learner.opening if starting else 0
    total, overrides = 0.0, int(opening != 0)
    live = None
    telemetry = None
    next_report = lab.WALKING_TRIAL_TICKS
    if live_step is not None:
        caption = opening_label(label(physical_case, mirrored=mirrored, course_seed=course_seed,
                                      prepared_leg_loss=prepared_leg_loss), opening)
        if verification_broadcast is None:
            live_path = path.with_suffix(".live.rtsr")
            stage, step = "rl_walk", live_step
        else:
            live_path = verification_broadcast.path.with_suffix(".live.rtsr")
            stage, step = "rl_verify", verification_broadcast.pair
            caption = f"{verification_broadcast.controller} · {caption}"
        live = dict(ordinal=live_step, stage=stage, step=step, label=caption,
                    tape=live_path.relative_to(lab.run_directory()).as_posix())
        initial = worker.call(f"SNAPSHOT {live_path}")
        lab.emit("live_attempt", **live, **initial, **lab.walking_update(reply), reward=0.0,
                 walking_decisions=decisions)
    elif telemetry_step is not None:
        telemetry = label(physical_case, mirrored=mirrored, course_seed=course_seed,
                          prepared_leg_loss=prepared_leg_loss)
        lab.walking_trial(telemetry_step, telemetry, reply, total)
    while not (reply["terminated"] or reply["truncated"]):
        if decisions is not None and learner is not None:
            learner.last_reason = None
        action = learner.select(reply, epsilon) if learner else 0
        if decisions is not None and (not starting or reply["ticks"] == 0):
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
        elif telemetry is not None and reply["ticks"] >= next_report:
            lab.walking_trial(telemetry_step, telemetry, reply, total)
            next_report = reply["ticks"] + lab.WALKING_TRIAL_TICKS
    if path is not None and keep_recording:
        worker.call(f"SAVE {path}")
    if live is not None:
        lab.emit("live_attempt", **live, tick=reply["tick"], commands=reply["commands"],
                 end_hash=reply["end_hash"], **lab.walking_update(reply), reward=round(total, 6),
                 walking_decisions=decisions)
    result = {"reward": round(total, 6), "arrived": reply["arrived"], "opening": opening,
              "ticks": reply["ticks"], "overrides": overrides, "goal": reply.get("goal")}
    if mirrored:
        result["physical_case"] = physical_case
    if course_seed is not None:
        result["course_seed"] = course_seed
    return result


def load_learner(args, protocol, rng):
    saved = json.loads(args.policy.read_text(encoding="utf-8")) if args.policy is not None else None
    if saved is not None and saved["version"] != protocol["version"]:
        raise ValueError("The policy and worker use different action sets")
    numpy_available = importlib.util.find_spec("numpy") is not None
    saved_kind = saved.get("kind") if saved is not None else None
    if args.method in START_ROUTE_METHODS or saved_kind in START_ROUTE_METHODS:
        method = args.method if args.method in START_ROUTE_METHODS else saved_kind
        if not numpy_available or not (protocol.get("start_route_pair") and protocol.get("missing_leg_without_debris")):
            raise RuntimeError("Выбор начального маршрута требует NumPy и train_walking_ml с COMPARE_START_ROUTES")
        if method == DEBRIS_KIND and not protocol.get("debris_routes"):
            raise RuntimeError("Выбор отхода от обломков требует train_walking_ml с COMPARE_DEBRIS_ROUTES")
        return StartRoute(saved, method)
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
    parser.add_argument("--method", choices=("auto", "table", "paired", *START_ROUTE_METHODS), default="table")
    parser.add_argument("--mirror-courses", action="store_true", help="Pair original and reflected courses during training and evaluation")
    parser.add_argument("--seeded-courses", action=argparse.BooleanOptionalAction, default=None,
                        help="Learn and evaluate on disjoint terrain variants, each mirrored")
    parser.add_argument("--prepared-leg-loss", action="store_true",
                        help="Start damaged walkers without the missing leg or its debris")
    parser.add_argument("--managed", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--looplab-fit", action="store_true", help="Publish a seeded training run for this LoopLab node attempt")
    args = parser.parse_args()
    if args.episodes < 1 or not 1 <= args.threads <= 6 or not 0 <= args.seed < 2**64:
        parser.error("episodes must be positive, threads 1–6, seed must be an unsigned 64-bit integer")
    saved_policy_kind = None
    if args.policy is not None and args.policy.is_file():
        try:
            saved_policy_kind = json.loads(args.policy.read_text(encoding="utf-8")).get("kind")
        except Exception:
            saved_policy_kind = None
    effective_method = args.method if args.method in START_ROUTE_METHODS else saved_policy_kind
    if args.seeded_courses is False and effective_method in START_ROUTE_METHODS:
        parser.error(f"{effective_method} requires --seeded-courses")

    run = args.run_dir.resolve()
    looplab = None
    if args.looplab_fit:
        from ml_lab_looplab import fit_metadata, prepare_fit_directory

        workspace = Path.cwd().resolve()
        looplab = fit_metadata(workspace)
        if (run != workspace / "ml-run" or "attempt" not in looplab or not args.seeded_courses
                or args.method not in ("paired", *START_ROUTE_METHODS) or args.managed or args.policy is not None):
            parser.error("--looplab-fit requires an active node attempt, seeded paired training and --run-dir ml-run")
        prepare_fit_directory(run, looplab)
    if args.managed:
        if lab.run_directory() != run or not (run / "run.json").is_file() or args.policy is not None:
            parser.error("The managed walking run must be initialized by the laboratory")
    else:
        run.mkdir(parents=True)
    if looplab is not None:
        (run / "looplab.json").write_text(json.dumps(looplab, indent=2) + "\n", encoding="utf-8")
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
            if args.prepared_leg_loss:
                if not protocol.get("missing_leg_without_debris"):
                    raise RuntimeError("Воркер не поддерживает старт без ноги и её обломков")
                manifest["parameters"]["prepared_leg_loss"] = True
            verification_live = bool(protocol.get("live_commands"))
            live_commands = verification_live and args.policy is None
            broadcasts = lab.LiveReplayBuffer(run / "walking-live") if verification_live else None
            if args.managed and not live_commands:
                raise RuntimeError("Воркер не поддерживает эфир обучения. Обновите train_walking_ml.")
            learner = load_learner(args, protocol, rng)
            paired = isinstance(learner, PairedRecovery)
            starting = isinstance(learner, StartRoute)
            debris = starting and learner.kind == DEBRIS_KIND
            args.seeded_courses = starting if args.seeded_courses is None else bool(args.seeded_courses)
            if starting and not args.seeded_courses:
                raise ValueError(f"{args.method} требует --seeded-courses")
            can_mirror = (paired or starting) and protocol.get("reflected_courses") and protocol.get("resolved_lost_leg")
            mirror_requested = args.seeded_courses or args.mirror_courses or (paired and learner.mirrored_courses)
            if mirror_requested and not can_mirror:
                raise RuntimeError("Зеркальные трассы требуют парного тренера и воркера с отражением повреждений")
            mirrored = bool(mirror_requested or (args.managed and can_mirror))
            if mirrored and args.policy is None and args.episodes % 2:
                raise ValueError("Для обучения на парах нужно чётное число попыток")
            manifest["parameters"]["rl_live_commands"] = live_commands
            manifest["parameters"]["learning_method"] = START_ROUTE_KIND if starting else "paired" if paired else "table"
            if debris:
                manifest["parameters"]["starting_route_policy"] = learner.kind
            if mirrored:
                manifest["parameters"]["mirrored_courses"] = True
                if paired and args.policy is None:
                    learner.mirrored_courses = True
            if paired and args.policy is None:
                manifest["parameters"].update(lookahead_ticks=ROLLOUT_TICKS, curriculum="paired")
            if paired or starting:
                heldout = verification_cases(args.episodes)
            heldout = list(orientations(heldout, mirrored))
            seeded_fit = None
            if args.seeded_courses:
                seeded_surfaces = protocol.get("seeded_surfaces")
                if not seeded_surfaces:
                    raise RuntimeError("Воркер не поддерживает варианты геометрии трасс")
                episodes = args.episodes if args.policy is None else 0
                if starting:
                    seeded_fit, heldout = start_route_plan(args.seed, episodes, seeded_surfaces, debris=debris)
                else:
                    seeded_fit, heldout = seeded_course_plan(args.seed, episodes, seeded_surfaces)
                manifest["parameters"].update(curriculum="seeded", seeded_courses=True)
                plan = run / "courses.json"
                plan.write_text(json.dumps({"train": seeded_fit, "holdout": heldout}, indent=2) + "\n",
                                encoding="utf-8")
                lab.artifact(plan, "Варианты карт для обучения и проверки", "prepare")
            manifest_staging = manifest_path.with_suffix(".tmp")
            manifest_staging.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
            lab.replace_with_retry(manifest_staging, manifest_path)
            if args.managed:
                # F9 reads the launch manifest while the worker starts. Publish detected capabilities separately.
                learning = run / "learning.json"
                staging = learning.with_suffix(".tmp")
                staging.write_text(json.dumps(manifest["parameters"], indent=2, ensure_ascii=False) + "\n",
                                   encoding="utf-8")
                lab.replace_with_retry(staging, learning)
                lab.artifact(learning, "Способ обучения", "prepare")
            policy = run / "policy.json"
            if args.policy is None:
                order = None
                if seeded_fit is not None:
                    order = iter(seeded_fit)
                elif paired or starting:
                    count = args.episodes // 2 if mirrored else args.episodes
                    order = orientations(training_cases(args.seed, count), mirrored)
                elif args.curriculum == "varied":
                    order = orientations(varied_cases(args.seed, args.episodes), False)
                if mirrored and seeded_fit is None:
                    order = list(order)
                    plan = run / "courses.json"
                    plan.write_text(json.dumps({"train": order, "holdout": heldout}, indent=2) + "\n", encoding="utf-8")
                    lab.artifact(plan, "Исходные и зеркальные трассы", "prepare")
                    order = iter(order)
                train(worker, learner, fit, attempts, heartbeat, args.episodes, live_commands, order,
                      mirrored, seeded_courses=args.seeded_courses, prepared_leg_loss=args.prepared_leg_loss,
                      live_replays=broadcasts)
            if paired or starting:
                model = learner.policy(protocol["version"])
                if args.policy is None:
                    labels = run / "recovery-labels.json"
                    labels.write_text(json.dumps(learner.samples, indent=2) + "\n", encoding="utf-8")
                    lab.artifact(labels, "Сравнение стартовых маршрутов" if starting else "Результаты пробных шагов",
                                 "rl_walk", args.episodes)
            else:
                model = dict(version=protocol["version"],
                             table=[{"state": key, "values": values} for key, values in learner.values.items()])
            policy.write_text(json.dumps(model, indent=2) + "\n", encoding="utf-8")
            policy_title = "Модель выбора маршрута" if starting else "Модель восстановления" if paired else "Таблица действий"
            lab.artifact(policy, policy_title,
                         "rl_walk", 0 if args.policy else args.episodes, "checkpoint")
            verification_title = ("Проверка модели и правил на новых вариантах карт" if args.seeded_courses else
                                  "Проверка модели и правил на исходных и зеркальных трассах"
                                  if mirrored else "Те же маршруты для модели и обычных правил")
            lab.stage("rl_verify", verification_title, len(heldout),
                      preview="live" if verification_live else "course_checks", continuous_live=verification_live)
            ordinal = args.episodes if args.policy is None else 0
            for index, (case, reflected, *variant) in enumerate(heldout):
                course_seed = variant[0] if variant else None
                prepared = args.prepared_leg_loss or (len(variant) > 1 and variant[1])
                title = "Модель выбора маршрута" if starting else "Модель с подкреплением"
                keep_replay = not starting or index % (2 * len(START_CHECK)) < 2
                for role, policy_runner, title in (("rules", None, "Обычные правила"),
                                                    ("candidate", learner, title)):
                    ordinal += 1
                    record = checks / f"{index}-{role}.rtsr" if keep_replay else None
                    stream = broadcasts.allocate(ordinal) if broadcasts is not None else None
                    verification = VerificationBroadcast(stream, index + 1, title) if stream is not None else None
                    decisions = [] if record is not None or verification is not None else None
                    result = episode(worker, case, heartbeat, record, policy_runner, decisions=decisions,
                                     mirrored=reflected, course_seed=course_seed,
                                     prepared_leg_loss=prepared, live_step=ordinal if verification else None,
                                     verification_broadcast=verification)
                    totals[role].append({"case": case, "prepared_leg_loss": prepared, **result})
                    caption = opening_label(label(result.get("physical_case", case), mirrored=reflected,
                                                  course_seed=course_seed, prepared_leg_loss=prepared), result["opening"])
                    if record is not None:
                        lab.attempt(record, f"{title} · {caption}", "rl_verify", 0, "walking-check",
                                    candidate=role, course=index, split="HOLDOUT", score=result["reward"],
                                    outcome=int(result["arrived"]), walking_decisions=decisions,
                                    walking_goal=result["goal"])
                lab.metrics("rl_verify", index + 1,
                            finish_rate=100 * sum(row["arrived"] for row in totals["candidate"]) / (index + 1),
                            baseline_finish_rate=100 * sum(row["arrived"] for row in totals["rules"]) / (index + 1))
            for step, role in enumerate(("rules", "candidate")):
                lab.emit("course_progress", step=step, is_final=step == 1,
                         weights="rules" if step == 0 else "sha256:" + hashlib.sha256(policy.read_bytes()).hexdigest(),
                         courses=[dict(id=index, label=label(row.get("physical_case", row["case"]), compact=True,
                                                            mirrored="physical_case" in row,
                                                            course_seed=row.get("course_seed")), holdout=True, score=row["reward"])
                                  for index, row in enumerate(totals[role])])
            report = run / "evaluation.csv"
            with report.open("w", encoding="utf-8", newline="") as stream:
                writer = csv.writer(stream)
                columns = ("policy", "surface", "walker", "lost_leg", "offset", "arrived", "ticks", "reward", "overrides")
                if mirrored:
                    columns += ("orientation", "physical_lost_leg", "physical_offset")
                if args.seeded_courses:
                    columns += ("course_seed",)
                if starting:
                    columns += ("prepared_leg_loss",)
                if debris:
                    columns += ("opening",)
                writer.writerow(columns)
                for role, results in totals.items():
                    for row in results:
                        fields = [role, *row["case"], row["arrived"], row["ticks"], row["reward"], row["overrides"]]
                        if mirrored:
                            physical = row.get("physical_case", row["case"])
                            fields.extend(("reflected" if "physical_case" in row else "original", *physical[2:]))
                        if args.seeded_courses:
                            fields.append(row["course_seed"])
                        if starting:
                            fields.append(row["prepared_leg_loss"])
                        if debris:
                            fields.append(("route", "wide", "back-short")[row["opening"]])
                        writer.writerow(fields)
            lab.artifact(report, "Парная проверка на новых трассах", "rl_verify")
            if broadcasts is not None:
                broadcasts.close()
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


def label(case, compact=False, *, mirrored=False, course_seed=None, prepared_leg_loss=False):
    surface, walker, leg, offset = case
    terrain = {"stairs": "Лестница", "canyon": "Овраг", "side-slope": "Косогор",
               "boulders": "Валуны", "forest-hills": "Лесные холмы",
               "split-stair": "Разломанные уступы", "craters": "Воронки", "water": "Брод",
               "rubble": "Завалы", "forest": "Лес", "hills": "Террасы", "sand": "Дюны"}
    unit = {"strider": "Страйдер", "spider": "Паук"}
    surface_title = terrain.get(surface, surface)
    walker_title = unit.get(walker, walker)
    suffix = " · зеркало" if mirrored else ""
    if course_seed is not None:
        suffix += f" · карта {course_seed % 10000:04d}"
    if compact:
        return f"{surface_title} · {walker_title} · {offset:+}{suffix}"
    condition = "без повреждений" if leg == "-" else f"потеря ноги {leg + 1}"
    if prepared_leg_loss and leg != "-":
        condition = f"без ноги {leg + 1}, без обломков"
    return f"{surface_title} · {walker_title} · {condition} · цель {offset:+}{suffix}"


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


def opening_label(caption, opening):
    if opening == 2:
        return f"{caption} · короткий отход"
    if opening == 1:
        return f"{caption} · широкий обход"
    return caption


def train(worker, learner, fit, attempts, heartbeat, count, live_commands, case_order=None, mirror_curriculum=False,
          *, seeded_courses=False, prepared_leg_loss=False, live_replays=None):
    paired = isinstance(learner, PairedRecovery)
    starting = isinstance(learner, StartRoute)
    description = ("Сравнение вариантов шага на сложных трассах" if paired else
                   "Целые и повреждённые шагоходы на разных трассах" if case_order is not None else "Обучение с подкреплением")
    if starting:
        description = ("Выбор стартового маршрута · обход обломков" if learner.kind == DEBRIS_KIND else
                       "Выбор между штатным маршрутом и широким обходом")
    elif seeded_courses:
        description = "Обучение на разных вариантах карт"
    elif mirror_curriculum:
        description = "Обучение на исходных и зеркальных трассах"
    lab.stage("rl_walk", description, count, preview="live" if live_commands else "recordings",
              continuous_live=live_commands)
    if live_replays is None and live_commands:
        live_replays = lab.LiveReplayBuffer(attempts.parent / "walking-live")
    wins = 0
    for index in range(1, count + 1):
        course_seed = None
        prepared = prepared_leg_loss
        if case_order is None:
            if (index - 1) % len(fit) == 0:
                learner.rng.shuffle(fit)
            case = fit[(index - 1) % len(fit)]
            reflected = False
        else:
            case, reflected, *variant = next(case_order)
            if variant:
                course_seed = variant[0]
            if len(variant) > 1:
                prepared |= variant[1]
        record = attempts / f"attempt-{index:08}.rtsr" if index == 1 or index % 6 == 0 or (mirror_curriculum and index == 2) else None
        epsilon = 0.7 - 0.6 * (index - 1) / max(count - 1, 1)
        tape = record
        if tape is None and live_replays is not None:
            tape = live_replays.allocate(index)
        live_step = index if tape is not None and live_commands else None
        decisions = [] if tape is not None else None
        result = episode(worker, case, heartbeat, tape, learner, epsilon, training=True,
                         live_step=live_step, decisions=decisions, mirrored=reflected, course_seed=course_seed,
                         telemetry_step=index, keep_recording=record is not None,
                         prepared_leg_loss=prepared)
        wins += result["arrived"]
        metrics = dict(reward=result["reward"], finish_rate=100 * wins / index)
        if paired or starting:
            metrics["recovery_branches"] = learner.comparisons if starting else len(learner.samples) * learner.actions
        lab.metrics("rl_walk", index, **metrics)
        if record is not None:
            outcome = "Финиш" if result["arrived"] else "Без финиша"
            caption = opening_label(label(result.get("physical_case", case), mirrored=reflected,
                                          course_seed=course_seed, prepared_leg_loss=prepared), result["opening"])
            lab.attempt(record, f"{caption} · {outcome}", "rl_walk", index, "walking-attempt",
                        ordinal=index, score=result["reward"], outcome=int(result["arrived"]),
                        walking_decisions=decisions, walking_goal=result["goal"])


if __name__ == "__main__":
    main()
