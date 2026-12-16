"""Paired unpaused native tests under the normal 200 FPS ceiling.

The comparison uses identical saved simulation inputs for both views. The
window stays in the background. Timing is measured by the game. Never use
screenshots or an offline capture as a frame-time estimate.
"""

import argparse
import csv
import json
import os
import re
import statistics
import subprocess
import time
from pathlib import Path

from native import COMMON, background, digest, model_digest, native_files

CASES = {
    # preset, pitch, camera, scale, duration. End near the middle of a 50 ms tick.
    "battle": ("battle", 200, "map", 0.44, 13.025),
    "collision": ("collision", 200, "map", 0.44, 5.025),
    "wreck": ("wreck-start", 200, "exposed", 1.08, 5.025),
    "fine": ("battle", 100, "map", 0.44, 13.025),
    "convoy": ("convoy", 200, "map", 0.44, 13.025),
    "traffic": ("traffic", 200, "map", 0.44, 13.025),
    "column": ("column", 200, "map", 0.44, 2.525),
    "cascade": ("cascade-start", 200, "exposed", 2.55, 5.025),
    "leg": ("iris-moving-wreck-start", 200, "exposed", 1.46, 5.025),
    "hinge": ("fumarole-moving-wreck-start", 200, "exposed", 1.5, 5.025),
    "atlas": ("battle", 200, "map", 0.44, 13.025),
}
LABELS = {
    "battle": "Группа в движении",
    "collision": "Столкновение",
    "wreck": "Разрушение",
    "fine": "Группа, шаг 10 см",
    "convoy": "Все три шасси в движении",
    "traffic": "Тесный разъезд",
    "column": "Колонна из 32 машин",
    "cascade": "Три разрушения",
    "leg": "Разрушение на ходу, Ирис",
    "hinge": "Разрушение на ходу, Фумарола",
    "atlas": "Группа, без атласа",
}


def stats(values):
    if not values:
        raise ValueError("Missing frame samples")
    q = statistics.quantiles(values, n=100, method="inclusive")
    return {
        "n": len(values),
        "avg": statistics.mean(values),
        "p50": statistics.median(values),
        "p95": q[94],
        "p99": q[98],
        "max": max(values),
    }


def samples(root, resolution="1920,1080"):
    with (root / "timing.csv").open(newline="", encoding="utf-8-sig") as f:
        rows = list(csv.DictReader(f))

    def column(k, select=lambda row: True):
        return [float(r[k]) for r in rows if r[k] and select(r)]

    values = column("observed_frame_ms")
    log = (root / "out.log").read_text(encoding="utf-8", errors="replace")
    err = (root / "err.log").read_text(encoding="utf-8", errors="replace")
    if re.search(r"panicked|Validation Error|ERROR |shader failed", err + "\n" + log):
        raise RuntimeError(f"Native errors in {root}")

    def find(pattern):
        match = re.search(pattern, log)
        if not match:
            raise ValueError(f"{root} missing {pattern}")
        return match.group(1)

    if not (
        len(values) > 20
        and int(rows[-1]["tick"]) > int(rows[0]["tick"])
        and sum(column("simulation_ticks")) > 0
    ):
        raise ValueError(f"Not enough active gameplay in {root}")
    if (
        "PROFILE fps_limit=200" not in log
        or "PROFILE background=true" not in log
        or f"physical_size: [{resolution.replace(',', ', ')}]" not in log
        or "PROFILE render_context_changed=false" not in log
    ):
        raise ValueError(f"Window or pacing changed in {root}")
    # Timestamp observations are not synchronized to frame numbers. Keep
    # individual named passes separate. Their sum is not total GPU frame time.
    gpu = {}
    with (root / "timing.gpu.csv").open(newline="", encoding="utf-8-sig") as f:
        for record in csv.DictReader(f):
            gpu.setdefault(record["path"], []).append(float(record["elapsed_gpu_ms"]))
    return {
        "resolution": resolution,
        "device": find(r'PROFILE adapter_name="([^"]+)"'),
        "backend": find(r"adapter_backend=(\w+)"),
        "binding": find(r"PROFILE (model_match=.+)"),
        "hash": find(r"PROFILE state_hash=([0-9a-f]+)"),
        "ticks": [int(rows[0]["tick"]), int(rows[-1]["tick"])],
        "dropped": sum(column("simulation_dropped_ticks")),
        "steps": sum(column("simulation_ticks")),
        "frames": stats(values),
        "first_second": stats(column("observed_frame_ms", lambda r: float(r["seconds"]) <= 1.0)),
        "fps": 1000 * len(values) / sum(values),
        "over_60hz": sum(x > 1000 / 60 for x in values),
        "cpu_unit_mesh": stats(column("unit_mesh_ms")),
        "cpu_fragments": stats(column("fragments_ms")),
        "cpu_sim_tick": stats(
            column("simulation_core_ms", lambda r: int(r["simulation_ticks"]) > 0)
        ),
        "gpu_passes": {s: stats(d) for s, d in gpu.items() if len(d) > 2},
    }


def impact(folder, start_tick):
    """The measured frame interval is start-to-start and ends in the next CSV row."""
    with (folder / "timing.csv").open(newline="", encoding="utf-8-sig") as f:
        rows = list(csv.DictReader(f))
    events = []
    for i, row in enumerate(rows):
        if not int(row["simulation_ticks"]):
            continue
        if int(row["tick"]) != start_tick + len(events) + 1 or i + 1 == len(rows):
            # A slow machine can batch several ticks. The full-run timing
            # remains useful, but assigning it to a single tick would mislead.
            return None
        events.append(
            {
                "tick": int(row["tick"]),
                "fragments_ms": float(row["fragments_ms"]),
                "next_interval_ms": float(rows[i + 1]["observed_frame_ms"]),
            }
        )
        if len(events) == 3:
            return events
    return None


def monitored_run(argv, timeout, **kwargs):
    """Sample our own child. Peak working set includes startup and shared RAM."""
    if os.name != "nt":
        subprocess.run(argv, timeout=timeout, check=True, **kwargs)
        return None
    import ctypes as c
    from ctypes import wintypes as w

    class Counters(c.Structure):
        _fields_ = [
            ("cb", w.DWORD),
            ("faults", w.DWORD),
            ("peak_ram", c.c_size_t),
            ("ram", c.c_size_t),
            ("pool", c.c_size_t * 4),
            ("committed", c.c_size_t),
            ("peak_committed", c.c_size_t),
            ("private", c.c_size_t),
        ]

    read = c.WinDLL("psapi").GetProcessMemoryInfo
    read.argtypes = (w.HANDLE, c.POINTER(Counters), w.DWORD)
    read.restype = w.BOOL
    peak_ram = peak_commit = sampled_private = 0
    stats = Counters(cb=c.sizeof(Counters))
    deadline = time.monotonic() + timeout
    with subprocess.Popen(argv, **kwargs) as child:
        try:
            while child.poll() is None:
                # The process handle belongs to Popen. Never reopen by PID.
                if read(w.HANDLE(int(child._handle)), c.byref(stats), stats.cb):
                    peak_ram = max(peak_ram, stats.peak_ram)
                    peak_commit = max(peak_commit, stats.peak_committed)
                    sampled_private = max(sampled_private, stats.private)
                try:
                    child.wait(timeout=0.25)
                except subprocess.TimeoutExpired:
                    if time.monotonic() >= deadline:
                        raise subprocess.TimeoutExpired(argv, timeout) from None
        except BaseException:
            child.kill()
            child.wait()
            raise
        if child.returncode:
            raise subprocess.CalledProcessError(child.returncode, argv)
    return (
        {
            "peak_working_set_bytes": peak_ram,
            "peak_commit_bytes": peak_commit,
            "sampled_private_bytes": sampled_private,
        }
        if peak_ram
        else None
    )


def profile(game, folder, case, view, resolution):
    fixture, pitch, camera, zoom, duration = CASES[case]
    sub, model = native_files(pitch, fixture)
    env = os.environ.copy()
    env.update(
        RTS_VOX_MODEL_PACK=model,
        RTS_VOX_MODEL="voxels" if view == "voxels" else "mesh",
        RTS_VOX_MODEL_ATLAS="off" if view == "plain" else "on",
        RTS_VOX_GRID="0",
        RAYON_NUM_THREADS="1",
    )
    argv = [
        str(game / "RTS-VOX.exe"),
        "--load",
        f"{sub}/{fixture}.bin",
        "--view",
        camera,
        "--zoom",
        str(zoom),
        *COMMON.replace("1600,1000", resolution).split(),
        "--profile-background",
        "--profile",
        str(folder / "timing.csv"),
        "--profile-seconds",
        str(duration),
        "--profile-gpu",
    ]
    folder.mkdir(parents=True, exist_ok=False)
    start = time.monotonic()
    with (folder / "out.log").open("wb") as out, (folder / "err.log").open("wb") as err:
        memory = monitored_run(
            argv,
            cwd=game,
            env=env,
            stdout=out,
            stderr=err,
            startupinfo=background(),
            timeout=140,
        )
    data = samples(folder, resolution)
    if memory:
        data["process"] = memory
    count = {"wreck": 1, "leg": 1, "hinge": 1, "column": 32, "cascade": 3}.get(case, 8)
    expected = (
        f"model_match={count} pitch_mm={pitch} "
        f"mesh={str(view != 'voxels').lower()} atlas={str(view == 'mesh').lower()} overlay=false"
    )
    if data["binding"] != expected:
        raise RuntimeError(f"Incorrect visual or physics pack in {folder}, expected {expected}")
    data.update(
        total_wall_seconds=time.monotonic() - start,
        model=model_digest(game, model),
        fixture=digest(game / sub / (fixture + ".bin")),
    )
    # Compare against a separately replayed fixture, never a hard-coded
    # hash surviving from a previous tuning file or game version.
    if case in ("battle", "atlas", "fine", "convoy", "collision", "traffic", "column", "cascade"):
        first, last = {"collision": (0, 100), "column": (0, 50), "cascade": (38, 138)}.get(
            case, (0, 260)
        )
        if data["ticks"] == [first, last]:
            expected_hash = (game / sub / (fixture + ".hash")).read_text().strip()
            if data["hash"] != expected_hash:
                raise RuntimeError(f"{case} diverged from replay at tick {last}")
    return data


def save(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def summary(rows):
    groups = {}
    seen = {}
    device = rows[0]["device"]
    for row in rows:
        key = (row["fixture"], *row["ticks"])
        if seen.setdefault(key, row["hash"]) != row["hash"]:
            raise RuntimeError(f"Different final states at the same tick {key}")
        if (
            row["device"] != device
            or row["resolution"] != rows[0]["resolution"]
            or row["backend"] != rows[0]["backend"]
        ):
            raise RuntimeError("Adapter or resolution changed")
        groups.setdefault((row["case"], row["view"]), []).append(row)
    result = []
    for case in CASES:
        if (case, "mesh") not in groups:
            continue
        control = "plain" if case == "atlas" else "voxels"
        for mode in [control, "mesh"]:
            group = groups[case, mode]

            def median(field, group=group):
                return statistics.median(field(r) for r in group)

            def fmt(n, precision=2):
                return f"{n:.{precision}f}".replace(".", ",")

            title = LABELS[case]
            if case == "atlas" and mode == "mesh":
                title = "Группа, с атласом"
            elif case != "atlas":
                title += " · " + ("воксели" if mode == "voxels" else "3D")
            result.append(
                {
                    "mode": mode,
                    "cells": [
                        title,
                        len(group),
                        fmt(median(lambda r: r["fps"]), 1),
                        *(
                            fmt(median(lambda r, k=k: r["frames"][k]))
                            for k in ("p50", "p95", "p99")
                        ),
                    ],
                }
            )
    res = rows[0]["resolution"].replace(",", " × ")
    return {
        "cols": ["Сцена", "Запуски", "Кадр/с", "p50, мс", "p95, мс", "p99, мс"],
        "rows": result,
        "method": f"{device} · {rows[0]['backend']} · {res}. Игра работала без паузы с ограничением 200 кадров/с. Для каждой строки показаны медианы повторных запусков.",
        "note": "Семь роверов движутся, восьмой стоит. В этой сцене нет стрельбы. На полигоне столкновения движутся все восемь. Время между кадрами измерено на стороне игры. Чем меньше p95, тем короче задержка у 95% кадров. Разница у лимита частоты не показывает запас видеокарты.",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("game", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--cases", nargs="+", choices=list(CASES), default=list(CASES))
    parser.add_argument("--resolution", choices=["1920,1080", "3840,2160"], default="1920,1080")
    parser.add_argument("--rounds", type=int, default=2, help="paired repetitions per case")
    parser.add_argument(
        "--impact-pairs", type=int, help="override pair count for the single wreck event"
    )
    parser.add_argument(
        "--resume", action="store_true", help="reuse complete runs with identical inputs"
    )
    args = parser.parse_args()
    if args.rounds < 1 or (args.impact_pairs is not None and args.impact_pairs < 1):
        parser.error("Pass at least one pair")
    game = args.game.resolve()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    identity = digest(game / "RTS-VOX.exe")
    complete = []
    for case in args.cases:
        control = "plain" if case == "atlas" else "voxels"
        pairs = args.impact_pairs if case == "wreck" and args.impact_pairs else args.rounds
        for loop in range(pairs):
            pair = [control, "mesh"] if loop % 2 == 0 else ["mesh", control]
            for view in pair:
                folder = out / f"{case}-{loop + 1:02d}-{view}"
                key = folder / "samples.json"
                if args.resume and key.exists():
                    data = read_previous(key)
                    fixture, pitch, *_ = CASES[case]
                    sub, model = native_files(pitch, fixture)
                    if (
                        data["resolution"] != args.resolution
                        or data["build"] != identity
                        or data["fixture"] != digest(game / sub / (fixture + ".bin"))
                        or data["model"] != model_digest(game, model)
                        or data["settings"] != list(CASES[case])
                        or data["view"] != view
                        or data["case"] != case
                        or data["pair"] != loop + 1
                    ):
                        raise RuntimeError(f"Stale inputs in {key}")
                else:
                    data = profile(game, folder, case, view, args.resolution)
                    data.update(
                        case=case, view=view, pair=loop + 1, build=identity, settings=CASES[case]
                    )
                    save(key, data)
                if case in ("wreck", "leg", "hinge"):
                    data["impact"] = impact(folder, data["ticks"][0])
                complete.append(data)
                print(
                    folder.name,
                    data["ticks"],
                    data["hash"],
                    round(data["fps"], 1),
                    round(data["frames"]["p95"], 3),
                    "dropped",
                    data["dropped"],
                    flush=True,
                )
            if complete[-2]["ticks"] != complete[-1]["ticks"]:
                print(
                    "Different end ticks in pair, exclude from state equality evidence", flush=True
                )
    save(out / "overview.json", summary(complete))
    save(out / "runs.json", complete)


def read_previous(path):
    return json.loads(path.read_text(encoding="utf-8"))


if __name__ == "__main__":
    main()
