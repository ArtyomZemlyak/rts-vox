#!/usr/bin/env python3
"""Publish the measured second orders and their controls as RTS Vox replays."""

import argparse
import csv
import json
import math
import os
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from ml_lab_host_score import digest, publish_replay_artifacts, run_checked


SIDES = ("Allied", "Enemy")
CONTINUE = (3, 0, 0)


def parse_orders(spec: str, *, first: bool) -> dict:
    sides = spec.split(":")
    if len(sides) != len(SIDES):
        raise ValueError("Разделите приказы Allied и Enemy двоеточием")
    orders = {}
    for side, value in zip(SIDES, sides, strict=True):
        if not value and not first:
            continue
        parts = value.split(",")
        if len(parts) != 3 or not all(part.isascii() and part.isdecimal() for part in parts):
            raise ValueError("Ключ приказа состоит из трёх неотрицательных целых чисел")
        kind, target, route = key = tuple(map(int, parts))
        if not (kind == 0 and route == 0 or kind == 1 and target == 0 or kind == 2
                or first and key == CONTINUE or kind == 4 and target < route):
            raise ValueError(f"Недопустимый ключ приказа {key}")
        orders[side] = key
    if not orders:
        raise ValueError("Укажите хотя бы одну ветку второго приказа")
    return orders


def load_rows(path: Path) -> dict:
    rows = {}
    with path.open(encoding="utf-8", newline="") as stream:
        for row in csv.DictReader(stream, delimiter="\t"):
            key = row["side"], tuple(json.loads(row["action"]))
            if key in rows:
                raise ValueError(f"Повтор строки {key} в {path.name}")
            rows[key] = row
    return rows


def order_label(action: tuple[int, int, int]) -> str:
    kind, first, second = action
    return {
        0: f"цель {first}", 1: f"маршрут {second}",
        2: f"цель {first} + маршрут {second}", 3: "продолжение",
        4: f"маршруты {first} + {second}",
    }[kind]


def score(args) -> dict:
    first = parse_orders(args.first_orders, first=True)
    selected = parse_orders(args.second_orders, first=False)
    workspace = Path.cwd()
    model, worker = args.model.resolve(strict=True), args.worker.resolve(strict=True)
    producer = {"model_sha256": digest(model), "worker_sha256": digest(worker)}
    if (args.reference_tsv is None) != (args.reference_sha256 is None):
        raise ValueError("Для сверки с архивом укажите TSV и его SHA-256")
    reference = None
    if args.reference_tsv is not None:
        archive_hash = digest(args.reference_tsv)
        if archive_hash != args.reference_sha256.lower():
            raise ValueError("SHA-256 архивной таблицы не совпал")
        producer["reference_sha256"] = archive_hash
        reference = load_rows(args.reference_tsv)

    def flags(orders):
        return ":".join(",".join(map(str, orders.get(side, ()))) for side in SIDES)

    with TemporaryDirectory(prefix=".followup-", dir=workspace) as temp:
        staging = Path(temp)
        table, tapes = staging / "followup-replay.tsv", staging / "tapes"
        command = [
            str(worker), "--probe-adaptive-contact", str(model), str(table), str(args.seed), "1",
            args.deployment, "--family", args.family, "--expanded-menu",
            f"--followup-after-order={args.delay}", f"--followup-first-orders={flags(first)}",
            "--followup-after-continue", f"--label-contact-orders={flags(selected)}",
            f"--followup-replay-dir={tapes}",
        ]
        if args.checkpoints:
            command.append(f"--followup-checkpoints={args.checkpoints}")
        if args.self_play:
            command.append("--self-play")
        if args.mixed_armies:
            command.append("--mixed-armies")
        env = os.environ.copy()
        env["RAYON_NUM_THREADS"] = str(args.threads)
        run_checked(command, workspace, env)
        measured = load_rows(table)
        entries = []
        changes = {}
        for side, action in selected.items():
            outcomes = {}
            for key in (action, CONTINUE):
                row = measured.get((side, key))
                if row is None or int(row["tick"]) < 0:
                    raise ValueError(f"Приказ {side} {key} недоступен в этом состоянии")
                if reference is not None and row != reference.get((side, key)):
                    raise ValueError(f"Результат {side} {key} отличается от архивной таблицы")
                tape = tapes / f"{side}-{'-'.join(map(str, key))}.rtsr"
                with tape.open("rb") as stream:
                    magic, version, start, end, terminal_hash = struct.unpack("<8sIIIQ", stream.read(28))
                decision = int(row["tick"])
                if (magic, version, start) != (b"RTSLAB01", 1, decision + (key != CONTINUE)) or end < start:
                    raise ValueError(f"Время записи {side} {key} не совпадает с измерением")
                win, value = int(row["win"]), float(row["score"])
                if win not in (-1, 0, 1) or not math.isfinite(value):
                    raise ValueError(f"Неверный результат {side} {key}")
                outcomes[key] = win
                entries.append((tape, {
                    "label": f"{side} · {order_label(key)}",
                    "scope": {"arena": row["arena"], "side": side, "seed": args.seed, "delay": args.delay,
                              "deployment": args.deployment, "mixed_armies": args.mixed_armies,
                              "opponent": "Self-play" if args.self_play else "Rules",
                              "first_order": json.loads(row["first_action"]), "first_tick": int(row["first_tick"]),
                              "action": key, "decision_tick": decision, "start_tick": start, "end_tick": end,
                              "terminal_state_hash": f"{terminal_hash:016x}"},
                    "metrics": {"win": win, "score": value},
                }))
            changes[side] = (outcomes[action] - outcomes[CONTINUE]) / 2
        publication = publish_replay_artifacts(workspace, staging, entries, producer)
        if publication is None:
            raise ValueError("Не удалось опубликовать полный набор записей")
        table.replace(workspace / table.name)
    publication_id, manifest_sha256 = publication
    return {
        "metric": sum(changes.values()) / len(changes),
        "metric_name": "followup_branch_points_delta",
        "points_delta": changes,
        "reference_verified": reference is not None,
        "artifact_manifest": "looplab-artifacts.json",
        "artifact_manifest_id": publication_id,
        "artifact_manifest_sha256": manifest_sha256,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--family", required=True)
    parser.add_argument("--seed", type=int, required=True)
    parser.add_argument("--deployment", required=True)
    parser.add_argument("--delay", type=int, required=True)
    parser.add_argument("--first-orders", required=True)
    parser.add_argument("--second-orders", required=True)
    parser.add_argument("--checkpoints", default="160,320")
    parser.add_argument("--self-play", action="store_true")
    parser.add_argument("--mixed-armies", action="store_true")
    parser.add_argument("--threads", type=int, default=2)
    parser.add_argument("--reference-tsv", type=Path)
    parser.add_argument("--reference-sha256")
    args = parser.parse_args()
    if args.delay < 1 or args.threads < 1:
        parser.error("--delay и --threads должны быть положительными")
    try:
        print(json.dumps(score(args), ensure_ascii=False, allow_nan=False), flush=True)
    except (OSError, RuntimeError, ValueError, KeyError, struct.error) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
