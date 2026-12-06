#!/usr/bin/env python3
"""Publish illustrative matched training probes as a local F9 run."""

import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import platform
import struct

import battle_tactics_warmup as warmup
import ml_lab_events as lab
from battle_tactics_policy import arena_title, portable_settings
from ml_lab_tactics_score import digest, match, open_worker
from train_battle_meta_rl import tactic_titles


class Pulse:
    def __init__(self, window, action):
        self.window = window
        self.action = action
        self.next = 0

    def actions(self, _observations):
        choice = self.action if self.next == self.window else 0
        self.next += 1
        return [choice]


def examples(rows):
    improved = next((row for row in rows if row["alternate_outcome"] > row["control_outcome"]), None)
    declined = [row for row in rows if row["alternate_outcome"] < row["control_outcome"]]
    reference = improved or (declined.pop(0) if declined else rows[0])
    contrast = next((row for row in declined if row["case"][1] != reference["case"][1] and row["window"] > 0),
                    next(iter(declined), None))
    return [reference, contrast] if contrast else [reference]


def publish(args):
    report = warmup.read_metadata(args.warmup_data)
    _, _, rows = warmup.load(args.warmup_data, report)
    if not rows:
        raise ValueError("No matching tactical comparisons are available")
    settings = report["settings"]
    worker_hash = digest(args.worker)
    packs = [dict(path=pack, sha256=digest(pack)) for pack in args.packs]
    with open_worker(args.worker, args.packs, settings["decision_ticks"]) as simulator:
        protocol = simulator.call("HELLO")
        if portable_settings(protocol, worker_hash, [pack["sha256"] for pack in packs],
                             settings["decision_ticks"]) != settings:
            raise ValueError("The recorder must use the same worker, packs and observations as the probes")
        run = args.run_dir.resolve()
        recordings = run / "battle-attempts"
        run.mkdir(parents=True)
        recordings.mkdir()
        manifest = dict(schema=1, trainer="battle", profile="tactic-probes", seed=report["seed"],
                        threads=1, python=platform.python_version(), worker_sha256=worker_hash,
                        started_at=datetime.now(timezone.utc).isoformat(),
                        parameters=dict(tactics=[dict(title=title) for title in tactic_titles(packs)[1:]],
                                        source_sha256=digest(args.warmup_data)))
        (run / "run.json").write_text(json.dumps(manifest, ensure_ascii=False) + "\n", encoding="utf-8")
        status, message = "complete", "Пробные бои готовы к просмотру"
        try:
            selected = examples(rows)
            lab.stage("prepare", "Одна смена тактики · две записи одного боя", len(selected), directory=run)
            for index, row in enumerate(selected, 1):
                record_pair(simulator, row, settings, run, recordings, index)
                lab.metrics("prepare", index, directory=run)
        except BaseException as error:
            status, message = "failed", str(error) or type(error).__name__
            raise
        finally:
            lab.terminal(status, message, directory=run)
    return run


def record_pair(simulator, row, settings, run, recordings, index):
    case = row["case"]
    side = {"blue": 0, "red": 1}[row["side"]]
    scale = settings["layout"]["scale"]
    pulse = Pulse(row["window"], row["action"])
    paths = [recordings / f"attempt-{ordinal:08}.rtsr" for ordinal in (2 * index - 1, 2 * index)]
    roles = ("probe", "rules")
    ticks = []
    results = []
    for role, policy, path in zip(roles, (pulse, None), paths, strict=True):
        result = match(simulator, case, scale, policy, side, path)
        key = "alternate" if role == "probe" else "control"
        if (result["end_hash"], result["outcome"], result["score"]) != (
            row[f"{key}_hash"], row[f"{key}_outcome"], row[f"{key}_score"],
        ):
            raise RuntimeError("The reproduced fight differs from the frozen comparison")
        with path.open("rb") as stream:
            _, _, start, end, _ = struct.unpack("<8sIIIQ", stream.read(28))
        if not start <= row["tick"] < end:
            raise RuntimeError("The tactical decision is outside the recorded fight")
        ticks.append(row["tick"] - start)
        results.append(result)
    if pulse.next <= pulse.window or ticks[0] != ticks[1] or results[0]["arena"] != results[1]["arena"]:
        raise RuntimeError("The two recordings do not describe the same probe")
    title = arena_title(case[1], case[2], results[0]["initial_units"], mixed=True)
    title += " · " + ("Синие" if side == 0 else "Красные")
    title += f" · Проба на тике {ticks[0]}"
    for offset, (role, path, result) in enumerate(zip(roles, paths, results, strict=True)):
        lab.attempt(path, title, "prepare", index, "battle-attempt", ordinal=2 * index - 1 + offset,
                    candidate=role, score=result["score"], outcome=result["outcome"], arena=result["arena"],
                    side=("Allied", "Enemy")[side], tactic_probe_tick=ticks[0], directory=run)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--warmup-data", type=Path, required=True)
    parser.add_argument("--run-dir", type=Path, required=True)
    parser.add_argument("packs", type=Path, nargs="+")
    args = parser.parse_args()
    print(publish(args))


if __name__ == "__main__":
    main()
