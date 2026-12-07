#!/usr/bin/env python3
"""Fit a headless self-play controller over the game's existing tactical policies."""

import argparse
import csv
import hashlib
import json
import math
import os
import platform
import subprocess
import threading
import time
from contextlib import contextmanager
from pathlib import Path

import ml_lab_events as lab
from score_battle_ai_ml import PROCEDURAL_FAMILIES, paired_results, summarize
from train_battle_ai_ml import benchmark_details

INPUTS = 14
QUANTIZATION = 10_000


def save_policy(path, parameters):
    coefficients = parameters.reshape(-1)
    if any(abs(int(value)) > 1_000_000 for value in coefficients):
        raise ValueError("Self-play coefficients exceed the runtime range")
    path.write_text(",".join(str(int(value)) for value in coefficients), encoding="utf-8")


def load_policy(path, actions):
    import numpy as np

    coefficients = [int(value) for value in path.read_text(encoding="utf-8").strip().split(",")]
    if len(coefficients) != actions * (INPUTS + 1):
        raise ValueError(f"{path} does not match the selected tactical packs")
    if any(abs(value) > 1_000_000 for value in coefficients):
        raise ValueError(f"{path} exceeds the runtime coefficient range")
    return np.asarray(coefficients, dtype=np.int32).reshape(actions, INPUTS + 1)


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def tactic_titles(pack_metadata):
    stock = Path(__file__).resolve().parents[1] / "data/battle-ai-ml.ron"
    stock_sha = sha256(stock) if stock.is_file() else None
    titles = ["Штатная модель" if pack["sha256"] == stock_sha else
              "".join(c for c in Path(pack["path"]).stem if c.isprintable())[:40]
              for pack in pack_metadata]
    return ["Обычные правила", *(f"Пакет {index} · {title}" if title and titles.count(title) > 1
            else title or f"Пакет {index}" for index, title in enumerate(titles, 1))]


def read_rollout(match_path, trace_path, actions, expected_matches):
    with match_path.open(encoding="utf-8", newline="") as file:
        rows = list(csv.DictReader(file))
    summary = summarize(rows)
    rewards = {(row["arena"], row["side"]): int(row["win"]) for row in rows}
    if len(rows) != expected_matches or len(rewards) != expected_matches:
        raise ValueError(f"Expected {expected_matches} distinct mirrored matches, received {len(rewards)}")
    trajectories = {}
    with trace_path.open(encoding="utf-8", newline="") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["arena"], row["side"]
            state = json.loads(row["features"])
            action, tick = int(row["action"]), int(row["tick"])
            if len(state) != INPUTS or any(type(value) is not int or not 0 <= value <= 127 for value in state):
                raise ValueError(f"Invalid state feature vector for {key}")
            if not 0 <= action < actions or int(row["reward"]) != rewards[key]:
                raise ValueError(f"Invalid self-play action or reward for {key}")
            trajectory = trajectories.setdefault(key, [])
            if trajectory and tick <= trajectory[-1][0]:
                raise ValueError(f"Non-monotonic decision ticks for {key}")
            trajectory.append((tick, state, action))
    if trajectories.keys() != rewards.keys():
        raise ValueError("Some mirrored matches are missing their decision trajectory")
    return summary, trajectories, rewards


def paired_rewards(path, rewards, match_path=None):
    baseline = {}
    baseline_scores = {}
    with path.open(encoding="utf-8", newline="") as file:
        for row in csv.DictReader(file):
            key = row["arena"], row["side"]
            outcome = int(row["win"])
            if outcome not in {-1, 0, 1} or key in baseline:
                raise ValueError(f"Invalid paired baseline outcome for {key}")
            baseline[key] = outcome
            if match_path is not None:
                score = float(row["score"])
                if not math.isfinite(score):
                    raise ValueError(f"Invalid paired baseline score for {key}")
                baseline_scores[key] = score
    if baseline.keys() != rewards.keys():
        raise ValueError("The self-play and baseline matches differ")
    advantages = {key: (reward - baseline[key]) / 2 for key, reward in rewards.items()}
    if match_path is not None:
        with match_path.open(encoding="utf-8", newline="") as file:
            scores = {(row["arena"], row["side"]): float(row["score"]) for row in csv.DictReader(file)}
        if scores.keys() != rewards.keys():
            raise ValueError("The self-play scores and rewards differ")
        for key in advantages:
            utility = math.tanh((scores[key] - baseline_scores[key]) / 140)
            advantages[key] = 0.75 * advantages[key] + 0.25 * utility
    return advantages


def fit_values(parameters, trajectories, rewards, discount, regularization):
    import numpy as np

    states, actions, returns, weights = [], [], [], []
    for key, trajectory in trajectories.items():
        for index, (_, state, action) in enumerate(trajectory):
            states.append([*(value / 127 for value in state), 1.0])
            actions.append(action)
            returns.append(rewards[key] * discount ** (len(trajectory) - index - 1))
            weights.append(1.0 / len(trajectory))
    x = np.asarray(states, dtype=np.float64)
    actions = np.asarray(actions)
    y = np.asarray(returns, dtype=np.float64)
    w = np.asarray(weights, dtype=np.float64)
    values = parameters.astype(np.float64) / QUANTIZATION
    regularizer = regularization * np.eye(INPUTS + 1)
    for action, old in enumerate(values):
        selected = actions == action
        if not selected.any():
            continue
        features, target, weight = x[selected], y[selected], w[selected]
        weighted = features * weight[:, None]
        values[action] = np.linalg.solve(
            weighted.T @ features + regularizer,
            weighted.T @ target + regularizer @ old,
        )
    return np.rint(values * QUANTIZATION).astype(np.int32)


@contextmanager
def supervised_worker(command, environment, directory, *, timeout=None, **streams):
    heartbeat = directory / "runner.heartbeat"
    finished = threading.Event()
    cancellation = threading.Event()
    expired = threading.Event()
    deadline = None if timeout is None else time.monotonic() + timeout
    with subprocess.Popen(command, env=environment, **streams) as process:
        def supervise():
            while not finished.is_set():
                if (directory / "stop.request").exists():
                    cancellation.set()
                    process.kill()
                    return
                if deadline is not None and time.monotonic() >= deadline and process.poll() is None:
                    expired.set()
                    process.kill()
                    return
                heartbeat.touch()
                finished.wait(0.5)

        monitor = threading.Thread(target=supervise)
        monitor.start()
        try:
            yield process
        finally:
            finished.set()
            monitor.join()
            if process.poll() is None:
                process.kill()
    if cancellation.is_set():
        raise KeyboardInterrupt
    if expired.is_set():
        raise subprocess.TimeoutExpired(command, timeout)


def opening_choice(fields, titles, control=False):
    arena, side, chosen, reason, opponent = fields
    chosen, opponent = int(chosen), int(opponent)
    if (side not in {"Allied", "Enemy"} or reason not in {"model", "exploration", "control"}
            or not 0 <= chosen < len(titles) or not 0 <= opponent < len(titles)
            or (control and chosen != 0)):
        raise ValueError(f"Invalid starting tactic for {arena}/{side}")
    return (arena, side), {"tactic": titles[chosen], "reason": "control" if control else reason,
                           "opponent": titles[opponent]}


def watch_rollout(command, environment, directory, round_number, titles):
    tape = directory / "battle-attempts" / f"attempt-{round_number:08d}.rtsr"
    side_names = {"Allied": "Синие", "Enemy": "Красные"}
    planned, completed, watched = None, set(), None
    opening = {}
    with supervised_worker([*command, f"--watch-first={tape}"], {**environment, "RTS_ML_BATTLE_PROGRESS": "1"}, directory,
                           stdout=subprocess.PIPE, text=True, encoding="utf-8") as process:
        for line in process.stdout:
            event, *fields = line.rstrip("\n").split("\t")
            if event == "META_PLAN":
                planned = int(fields[0])
                lab.emit("match_plan", stage="rl_battle", step=round_number, count=planned)
            elif event == "META_OPENING":
                key, choice = opening_choice(fields, titles)
                if opening:
                    raise RuntimeError("The watched match reported more than one opening choice")
                opening[key] = choice
            elif event == "META_LIVE":
                arena, side, tick, end_hash, *metrics = fields
                label = f"Самоигра · {side_names[side]}"
                lab.emit("live_battle", stage="rl_battle", step=round_number, ordinal=round_number,
                         tick=int(tick), end_hash=None if end_hash == "-" else int(end_hash),
                         label=label, side=side, opening_choice=opening.get((arena, side)),
                         battle_progress=json.loads(metrics[0]) if metrics else None)
                if end_hash != "-":
                    watched = arena, side
            elif event == "META_MATCH":
                index, arena, side, outcome, score = fields
                if index in completed:
                    raise RuntimeError(f"Duplicate self-play result {index}")
                completed.add(index)
                lab.emit("match", stage="rl_battle", step=round_number, id=f"r{round_number:03}",
                         arena=arena, side=side, opponent="Замороженная модель",
                         outcome=int(outcome), score=float(score))
                if index == "0":
                    if watched != (arena, side) or not tape.is_file():
                        raise RuntimeError("The watched match did not finish its recording")
                    lab.attempt(tape, f"Самоигра · {side_names[side]}", "rl_battle", round_number,
                                "battle-attempt", ordinal=round_number, side=side, arena=arena,
                                score=float(score), outcome=int(outcome), opening_choice=opening.get(watched))
            else:
                print(line.rstrip(), flush=True)
        code = process.wait()
    if code:
        raise subprocess.CalledProcessError(code, command)
    if planned is None or len(completed) != planned or watched is None or (opening and watched not in opening):
        raise RuntimeError("The simulator did not report all self-play results")


def arena_options(args):
    options = []
    if args.mixed_armies:
        options.append("--mixed-armies")
    if args.tanks10:
        options.append("--meta-family=tanks10")
    if args.opening_only:
        options.append("--meta-opening-only")
    return options


def verify_opening(args):
    stage = "seeded_verify"
    split = "HOLDOUT_UNSEEN"
    root = args.watch_dir / "opening-checks"
    root.mkdir()
    rules = root / "rules.tsv"
    rules.write_text(",".join(["0"] * ((len(args.packs) + 1) * (INPUTS + 1))), encoding="utf-8")
    families = ("tanks10",) if args.tanks10 else PROCEDURAL_FAMILIES
    pair_count = len(args.verify_seed) * len(families) * args.variants * 4
    lab.stage(stage, "Обученная модель и обычные правила на новых аренах", len(args.verify_seed) * 2,
              preview="arena_checks")
    lab.begin_generation(stage, 0, pair_count, "score")
    lab.emit("match_plan", stage=stage, step=0, count=pair_count * 2)
    environment = {**os.environ, "RTS_ML_THREADS": str(args.threads)}
    step = 0
    for seed in args.verify_seed:
        expected = {("HOLDOUT", f"{prefix}_{family}_{seed}_{variant:02}")
                    for prefix in ("generated", "approach") for family in families
                    for variant in range(args.variants)}
        for role, policy, label in (("rules", rules, "Обычные правила"),
                                    ("candidate", args.out, "Обученная модель")):
            directory = root / str(seed) / role
            directory.mkdir(parents=True)
            report = directory / "matches.csv"
            command = [str(args.rust_bin), "--rollout-meta", str(policy), "rules", "-", str(report),
                       str(seed), str(args.variants), "0", *(str(pack) for pack in args.packs),
                       *arena_options(args), f"--record-all={directory}"]
            openings = {}
            with supervised_worker(command, environment, args.watch_dir, stdout=subprocess.PIPE,
                                   text=True, encoding="utf-8") as process:
                for line in process.stdout:
                    event, *fields = line.rstrip("\n").split("\t")
                    if event != "META_OPENING":
                        print(line.rstrip(), flush=True)
                        continue
                    key, choice = opening_choice(fields, args.tactic_titles, control=role == "rules")
                    if key in openings:
                        raise RuntimeError(f"Duplicate starting tactic for {key}")
                    openings[key] = choice
                code = process.wait()
            if code:
                raise subprocess.CalledProcessError(code, command)
            with report.open(encoding="utf-8", newline="") as stream:
                rows = list(csv.DictReader(stream))
            if paired_results(rows).keys() != expected:
                raise ValueError(f"Unexpected held-out arenas for {seed}/{role}")
            if openings and openings.keys() != {(row["arena"], row["side"]) for row in rows}:
                raise ValueError(f"Incomplete starting tactics for {seed}/{role}")
            tapes = {directory / f"{row['arena']}-{row['side']}.rtsr" for row in rows}
            if set(directory.glob("*.rtsr")) != tapes or not all(tape.stat().st_size for tape in tapes):
                raise RuntimeError(f"Incomplete held-out recordings for {seed}/{role}")
            for row in rows:
                arena, side = row["arena"], row["side"]
                outcome, score = int(row["win"]), float(row["score"])
                lab.emit("match", stage=stage, step=0, id=role, opponent="Rules",
                         arena=arena, side=side, outcome=outcome, score=score,
                         split=split, details=benchmark_details(row))
                lab.attempt(directory / f"{arena}-{side}.rtsr", f"{label} · {side} · {arena}",
                            stage, 0, "battle-attempt", candidate=role, score=score, outcome=outcome,
                            side=side, arena=arena, split=split, opening_choice=openings.get((arena, side)))
            step += 1
            lab.metrics(stage, step)
            lab.artifact(report, f"{label} · {seed}", stage, step)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rust-bin", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--seed", type=int, required=True)
    parser.add_argument("--iterations", type=int, default=3)
    parser.add_argument("--variants", type=int, choices=range(1, 9), default=2)
    parser.add_argument("--exploration", type=int, choices=range(1, 1001), default=250)
    parser.add_argument("--discount", type=float, default=0.98)
    parser.add_argument("--regularization", type=float, default=0.3)
    parser.add_argument("--threads", type=int, choices=range(1, 5), default=4)
    rosters = parser.add_mutually_exclusive_group()
    rosters.add_argument("--mixed-armies", action="store_true")
    rosters.add_argument("--tanks10", action="store_true")
    parser.add_argument("--opening-only", action="store_true", help="Choose the tactical policy once at battle start")
    parser.add_argument("--watch-dir", type=Path, help="Publish an F9 run with one live battle per round")
    parser.add_argument("--managed", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--verify-seed", type=int, action="append", default=[],
                        help="Add a separate, fully recorded arena seed to the F9 comparison")
    parser.add_argument("--initial-policy", type=Path)
    parser.add_argument("--paired-reward", action="store_true")
    parser.add_argument("--dense-reward", action="store_true")
    parser.add_argument("packs", type=Path, nargs="+")
    args = parser.parse_args()
    if (
        args.iterations < 1
        or not 0 <= args.seed <= 2**64 - args.iterations
        or not 0 < args.discount <= 1
        or not 0 < args.regularization < float("inf")
    ):
        parser.error("Choose positive finite training parameters and valid arena seeds")
    if args.dense_reward and not args.paired_reward:
        parser.error("--dense-reward requires --paired-reward")
    if args.watch_dir and not args.opening_only:
        parser.error("--watch-dir requires --opening-only to make an exact deterministic recording")
    if args.verify_seed and not args.watch_dir:
        parser.error("--verify-seed requires --watch-dir")
    if args.managed and (not args.watch_dir or lab.run_directory() != args.watch_dir.resolve()):
        parser.error("Managed runs require the watch directory prepared by ml-lab.py")
    if len(set(args.verify_seed)) != len(args.verify_seed) or any(
        not 0 <= seed < 2**64 or args.seed <= seed < args.seed + args.iterations for seed in args.verify_seed
    ):
        parser.error("Choose distinct verification seeds outside the training rounds")

    if args.watch_dir:
        args.watch_dir = args.watch_dir.resolve()
        if not args.out.resolve().is_relative_to(args.watch_dir):
            parser.error("--out must be inside --watch-dir")
        if not args.managed:
            args.watch_dir.mkdir(parents=True, exist_ok=False)
            os.environ["RTS_ML_RUN"] = str(args.watch_dir)
        (args.watch_dir / "battle-attempts").mkdir()
        pack_metadata = [{"path": str(pack.resolve()), "sha256": sha256(pack)} for pack in args.packs]
        args.tactic_titles = tactic_titles(pack_metadata)
        if args.verify_seed and not args.managed:
            pack_dir = args.watch_dir / "packs"
            pack_dir.mkdir()
            for index, (pack, metadata) in enumerate(zip(args.packs, pack_metadata), 1):
                snapshot = pack_dir / f"{index}.ron"
                snapshot.write_bytes(pack.read_bytes())
                if sha256(snapshot) != metadata["sha256"]:
                    raise RuntimeError(f"Tactical pack changed before it could be saved: {pack}")
                metadata["snapshot"] = snapshot.relative_to(args.watch_dir).as_posix()
                args.packs[index - 1] = snapshot
        if not args.managed:
            staging = args.watch_dir / "run.json.partial"
            staging.write_text(json.dumps({
                "schema": 1, "trainer": "battle", "profile": "self-play", "threads": args.threads,
                "started_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                "python": platform.python_version(), "worker_sha256": sha256(args.rust_bin),
                "seed": args.seed, "parameters": {"watch_every": 1, "iterations": args.iterations,
                    "tanks10": args.tanks10, "mixed_armies": args.mixed_armies, "variants": args.variants,
                    "exploration": args.exploration, "paired_reward": args.paired_reward,
                    "dense_reward": args.dense_reward, "regularization": args.regularization,
                    "packs": pack_metadata, "verify_seeds": args.verify_seed,
                    "initial_policy_sha256": sha256(args.initial_policy) if args.initial_policy else None},
            }) + "\n", encoding="utf-8")
            staging.replace(args.watch_dir / "run.json")
        (args.watch_dir / "runner.heartbeat").touch()
        lab.stage("rl_battle", "Самоигра с подкреплением", args.iterations, preview="live")
    try:
        train(args)
        if args.verify_seed:
            verify_opening(args)
    except KeyboardInterrupt:
        if args.watch_dir and not args.managed:
            lab.terminal("cancelled", "Остановлено пользователем")
        raise SystemExit(130) from None
    except Exception:
        if args.watch_dir and not args.managed:
            lab.terminal("failed", "Ошибка симуляции или обучения")
        raise
    else:
        if args.watch_dir:
            lab.artifact(args.out, "Тактика на старте боя", "rl_battle", args.iterations, "model")
            if not args.managed:
                lab.terminal("complete", "Самоигра завершена")


def train(args):
    os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")
    import numpy as np

    output = args.out.resolve()
    work = output.parent / (output.stem + "-rollouts")
    work.mkdir(parents=True, exist_ok=True)
    packs = [str(pack.resolve(strict=True)) for pack in args.packs]
    actions = len(packs) + 1
    if args.initial_policy:
        parameters = load_policy(args.initial_policy, actions)
    else:
        parameters = np.zeros((actions, INPUTS + 1), dtype=np.int32)
    worker = str(args.rust_bin.resolve(strict=True))
    for index in range(args.iterations):
        current = work / f"policy-{index:03d}.tsv"
        trace = work / f"trajectories-{index:03d}.tsv"
        report = work / f"matches-{index:03d}.csv"
        baseline = work / f"baseline-{index:03d}.csv"
        options = arena_options(args)
        if args.paired_reward:
            options.append(f"--baseline-out={baseline}")
        save_policy(current, parameters)
        # Freeze the opponent for the round, then let both sides use the updated policy next round.
        command = [worker, "--rollout-meta", str(current), str(current), str(trace), str(report),
                   str(args.seed + index), str(args.variants), str(args.exploration), *packs, *options]
        environment = {**os.environ, "RTS_ML_THREADS": str(args.threads)}
        if args.watch_dir:
            watch_rollout(command, environment, args.watch_dir, index + 1, args.tactic_titles)
        else:
            subprocess.run(command, env=environment, check=True)
        matches_per_variant = 4 if args.tanks10 else 20
        summary, trajectories, rewards = read_rollout(report, trace, actions, matches_per_variant * args.variants)
        if args.paired_reward:
            rewards = paired_rewards(baseline, rewards, report if args.dense_reward else None)
        updated = fit_values(parameters, trajectories, rewards, args.discount, args.regularization)
        action_counts = [
            sum(action == index for steps in trajectories.values() for _, _, action in steps)
            for index in range(actions)
        ]
        changed = int(np.count_nonzero(updated != parameters))
        parameters = updated
        if args.watch_dir:
            lab.metrics("rl_battle", index + 1, battle_score=summary["mean_utility"],
                        battle_reward=sum(rewards.values()) / len(rewards),
                        win_rate=summary["mean_match_points"])
        print(json.dumps({
            "iteration": index + 1,
            "seed": args.seed + index,
            "action_counts": action_counts,
            "changed_weights": changed,
            "wins": summary["wins"],
            "draws": summary["draws"],
            "losses": summary["losses"],
        }), flush=True)
    save_policy(output, parameters)


if __name__ == "__main__":
    main()
