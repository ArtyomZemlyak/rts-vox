#!/usr/bin/env python3
"""Stream a learned-order arena check to the F9 training viewer."""

import argparse
import csv
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
import struct
import subprocess

from battle_tactics_policy import ARENA_TITLES
import ml_lab_events as lab
from train_battle_meta_rl import supervised_worker


ROOT = Path(__file__).resolve().parents[1]
STAGE = "seeded_verify"
SIDES = {"Allied": "Синие", "Enemy": "Красные"}
CHOICES = ("Смена цели", "Смена маршрута", "Смена цели и маршрута", "Без смены приказа")
DEPLOYMENTS = {"close": "Ближний бой", "approach": "Сближение"}
TAPE_HEADER = struct.Struct("<8sIIIQ")


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check_tape(path, tick, terminal_hash):
    with path.open("rb") as stream:
        magic, version, start, end, recorded_hash = TAPE_HEADER.unpack(stream.read(TAPE_HEADER.size))
    if (magic, version, end, recorded_hash) != (b"RTSLAB01", 1, tick, terminal_hash) or start > end:
        raise RuntimeError("The live frontier does not match the sealed replay")
    return start


def stream_contact(command, directory, tape, side, label, ordinal, log_path, *,
                   extend=False, require_control=False, timeout=None):
    live = tape.with_suffix(".live.rtsr")
    control = tape.with_suffix(".control.rtsr")
    horizon = None
    last = None
    sealed = None
    with log_path.open("w", encoding="utf-8") as log:
        with supervised_worker(command, {**os.environ, "RTS_ML_THREADS": "1"}, directory, cwd=ROOT, timeout=timeout,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8") as process:
            for line in process.stdout:
                log.write(line)
                fields = line.rstrip("\n").split("\t")
                if fields[0] == "CONTACT_HORIZON":
                    if not extend or horizon is not None or last is not None or fields[1:] not in (["160"], ["240"]):
                        raise RuntimeError("Unexpected adaptive forecast length")
                    horizon = int(fields[1])
                    label = f"{label} · Прогноз {horizon} тиков"
                    continue
                if fields[0] != "CONTACT_LIVE":
                    continue
                _, source_side, frontier, terminal, key, progress = fields
                frontier = int(frontier)
                terminal = None if terminal == "-" else int(terminal)
                action = json.loads(key)
                if (source_side != side or len(action) != 3 or action[0] not in range(len(CHOICES))
                        or sealed or not live.is_file() or extend and horizon is None
                        or last and (frontier < last[0] or action != last[1])):
                    raise RuntimeError("Unexpected learned forecast broadcast")
                choice = dict(tactic=CHOICES[action[0]], reason="model", opponent="Обычные правила")
                last = frontier, action, choice
                if terminal is not None:
                    check_tape(tape, frontier, terminal)
                    if require_control and not control.is_file() and action[0] == 3:
                        raise RuntimeError("The unchanged comparison tape was not saved")
                    sealed = last
                lab.emit("live_battle", directory=directory, stage=STAGE, step=0, ordinal=ordinal,
                         tape=live.relative_to(directory).as_posix(), label=label, side=side,
                         tick=frontier, end_hash=terminal, opening_choice=choice, battle_progress=json.loads(progress))
            code = process.wait()
        if code:
            raise RuntimeError(f"Battle worker failed; see {log_path.name}")
    if last is not None and sealed is None:
        raise RuntimeError("The live battle ended without a sealed recording")
    return sealed, horizon


def run_arena(args, directory, arena, ordinal, pack, weights, shortlist=None, breadth=None):
    seed, family, deployment = arena
    prefix = "generated" if deployment == "close" else "approach"
    name = f"{prefix}_{family}_{seed}_00"
    tape = directory / "battle-attempts" / f"attempt-{ordinal:08}.rtsr"
    control = tape.with_suffix(".control.rtsr")
    table = directory / f"matches-{ordinal:08}.tsv"
    label = f"{ARENA_TITLES[family]} · {DEPLOYMENTS[deployment]} · {SIDES[args.side]}"
    limit = 2 if breadth is None else 4
    command = [args.worker, "--probe-adaptive-contact", pack, table, str(seed), "1", deployment,
               "--family", family, "--mixed-armies", "--after-first-shot", "--expanded-menu",
               f"--forecast-ticks={args.forecast_ticks}", f"--forecast-limit={limit}", f"--forecast-learned-gain={weights}",
               f"--forecast-watch={tape}", f"--forecast-watch-side={args.side}", "--forecast-stats"]
    if args.extend_forecast:
        command.append("--forecast-ambiguous-extension=240")
    if shortlist is not None:
        command.append(f"--weights={shortlist}")
    if breadth is not None:
        command.append(breadth)
    sealed, horizon = stream_contact(command, directory, tape, args.side, label, ordinal,
                                     directory / f"worker-{ordinal:08}.log", extend=args.extend_forecast,
                                     require_control=True)
    with table.open(encoding="utf-8", newline="") as stream:
        rows = list(csv.DictReader(stream, delimiter="\t"))
    if (len(rows) != 2 or {row["side"] for row in rows} != SIDES.keys()
            or {row["arena"] for row in rows} != {name}):
        raise RuntimeError(f"Expected two matched sides for {name}")
    results = []
    for row in rows:
        result = dict(arena=name, side=row["side"], outcome=int(row["win"]), score=float(row["score"]),
                      baseline_win=int(row["control_win"]), baseline_score=float(row["control_score"]))
        if (result["outcome"] not in (-1, 0, 1) or result["baseline_win"] not in (-1, 0, 1)
                or not math.isfinite(result["score"]) or not math.isfinite(result["baseline_score"])):
            raise RuntimeError(f"Invalid result for {name}")
        results.append(result)
    if sealed is not None:
        row = next(row for row in rows if row["side"] == args.side)
        if json.loads(row["action"]) != sealed[1] or not control.is_file():
            raise RuntimeError("The watched fight has no matched control")
        if args.extend_forecast and (int(row["forecast_extended"]) > 0) != (horizon == 240):
            raise RuntimeError("The recorded forecast length differs from the worker totals")
        if breadth is not None:
            finalists = json.loads(row["forecast_work"])[4]
            if type(finalists) is not int or not 0 <= finalists <= limit:
                raise RuntimeError("The watched fight has an invalid forecast count")
            label += f" · Вариантов {finalists}"
    elif any(int(row["tick"]) >= 0 for row in rows if row["side"] == args.side):
        raise RuntimeError("A forecast decision did not finish its recording")

    for result in results:
        side = result["side"]
        for role, win, score in (("stock", result["baseline_win"], result["baseline_score"]),
                                 ("candidate", result["outcome"], result["score"])):
            lab.emit("match", directory=directory, stage=STAGE, step=0, id=role, side=side, arena=name,
                     outcome=win, score=score, opponent="Rules", split="HOLDOUT_UNSEEN")
        if sealed is not None and side == args.side:
            lab.attempt(control, f"{label} · Без смены приказа", STAGE, 0, "battle-attempt",
                        directory=directory, candidate="stock", side=side, arena=name, split="HOLDOUT_UNSEEN",
                        score=result["baseline_score"], outcome=result["baseline_win"])
            lab.attempt(tape, f"{label} · {sealed[2]['tactic']}", STAGE, 0, "battle-attempt",
                        ordinal=ordinal, directory=directory, candidate="candidate", side=side, arena=name,
                        split="HOLDOUT_UNSEEN", score=result["score"], outcome=result["outcome"],
                        opening_choice=sealed[2])
    return results


def verify_arenas(args, directory, pack, weights, shortlist=None, breadth=None):
    (directory / "battle-attempts").mkdir()
    forecast_label = (f"прогноз {args.forecast_ticks} тиков" if not args.extend_forecast
                      else "прогноз 160–240 тиков по обстановке")
    if shortlist is not None:
        forecast_label += " · отбор приказов моделью"
    if breadth is not None:
        forecast_label += " · два или четыре варианта"
    count = len(args.arena) * len(SIDES)
    lab.stage(STAGE, f"Проверка приказов модели · {forecast_label}",
              count * 2, directory=directory, preview="live")
    lab.emit("generation", stage=STAGE, step=0, count=count, directory=directory, objective="score")
    lab.emit("match_plan", stage=STAGE, step=0, count=count * 2, directory=directory)
    results = []
    for ordinal, arena in enumerate(args.arena, 1):
        if (directory / "stop.request").exists():
            raise KeyboardInterrupt
        results.extend(run_arena(args, directory, arena, ordinal, pack, weights, shortlist, breadth))
        total = len(results)
        lab.metrics(STAGE, total * 2, directory=directory,
                    baseline=sum(row["baseline_score"] for row in results) / total,
                    final_score=sum(row["score"] for row in results) / total,
                    holdout_win_rate=sum((row["outcome"] + 1) / 2 for row in results) / total)
    return results


def run(args):
    directory = args.run_dir.resolve()
    directory.mkdir(parents=True)
    try:
        pack = directory / "base.ron"
        weights = directory / "forecast-gain.txt"
        shutil.copyfile(args.pack, pack)
        shutil.copyfile(args.weights, weights)
        parameters = dict(algorithm="learned-contact-forecast", forecast_ticks=args.forecast_ticks,
                          forecast_sha256=sha256(weights))
        if args.extend_forecast:
            parameters["forecast_extension"] = 240
        shortlist = None
        if args.shortlist is not None:
            shortlist = directory / "shortlist.txt"
            shutil.copyfile(args.shortlist, shortlist)
            parameters["shortlist_sha256"] = sha256(shortlist)
        breadth = "--forecast-confidence-breadth" if args.confidence_breadth else None
        if args.confidence_breadth:
            parameters["breadth_policy"] = "confidence"
        if args.breadth is not None:
            breadth_weights = directory / "forecast-breadth.txt"
            shutil.copyfile(args.breadth, breadth_weights)
            parameters["breadth_sha256"] = sha256(breadth_weights)
            breadth = f"--forecast-learned-breadth={breadth_weights}"
        manifest = dict(schema=1, id=directory.name, trainer="battle", profile="contact-check",
                        seed=int(args.arena[0][0]), threads=1, python=platform.python_version(),
                        started_at=datetime.now(timezone.utc).isoformat(),
                        worker_sha256=sha256(args.worker), base_sha256=sha256(pack),
                        parameters=parameters)
        (directory / "run.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        verify_arenas(args, directory, pack, weights, shortlist, breadth)
        lab.terminal("complete", "Проверка приказов завершена", directory=directory)
    except KeyboardInterrupt:
        lab.terminal("cancelled", "Проверка приказов остановлена", directory=directory)
        return 130
    except Exception as error:
        lab.terminal("failed", str(error), directory=directory)
        raise
    print(directory, flush=True)
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--pack", type=Path, required=True)
    parser.add_argument("--weights", type=Path, required=True)
    parser.add_argument("--shortlist", type=Path, help="Weights used to rank proposals before the forecast")
    breadth_modes = parser.add_mutually_exclusive_group()
    breadth_modes.add_argument("--breadth", type=Path, help="Weights that choose between two and four proposals")
    breadth_modes.add_argument("--confidence-breadth", action="store_true", help="Widen to four proposals on a close decision")
    parser.add_argument("--forecast-ticks", type=int, choices=(160, 240, 320), default=160)
    parser.add_argument("--extend-forecast", action="store_true", help="Extend 160-tick forecasts for close calls or large battles")
    parser.add_argument("--run-dir", type=Path, required=True)
    parser.add_argument("--arena", nargs=3, metavar=("SEED", "FAMILY", "START"), required=True, action="append")
    parser.add_argument("--side", choices=SIDES, default="Allied")
    args = parser.parse_args()
    if args.extend_forecast and args.forecast_ticks != 160:
        parser.error("--extend-forecast requires --forecast-ticks 160")
    if (args.breadth is not None or args.confidence_breadth) and (args.forecast_ticks != 240 or args.extend_forecast):
        parser.error("Adaptive breadth requires --forecast-ticks 240 and a fixed horizon")
    args.worker = args.worker.resolve()
    for path in (args.worker, args.pack, args.weights, args.shortlist, args.breadth):
        if path is None:
            continue
        if not path.is_file():
            parser.error(f"File does not exist: {path}")
    arenas = set()
    for seed, family, deployment in args.arena:
        if not seed.isascii() or not seed.isdecimal() or int(seed) >= 2**64:
            parser.error("SEED must be a nonnegative integer smaller than 2^64")
        if family not in ARENA_TITLES or deployment not in DEPLOYMENTS:
            parser.error(f"Expected a known family and a start of {', '.join(DEPLOYMENTS)}")
        arenas.add((int(seed), family, deployment))
    if len(arenas) != len(args.arena):
        parser.error("Each arena must be unique")
    args.arena = [(int(seed), family, deployment) for seed, family, deployment in args.arena]
    return run(args)


if __name__ == "__main__":
    raise SystemExit(main())
