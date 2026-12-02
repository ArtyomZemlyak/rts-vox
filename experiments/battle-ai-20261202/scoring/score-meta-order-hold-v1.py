"""Compare opening order duration on matched starts in the native RTS Vox simulator."""

import csv
import ctypes
import hashlib
import json
import os
import subprocess
import sys
from ctypes import wintypes
from pathlib import Path
from statistics import mean


LAB = Path("D:/rts-vox-ml")
WORKER = LAB / "scoring/train_battle_meta_hold_v1.exe"
STOCK = LAB / "meta-packs/opponent-salvo-v18-f3066975.ron"
ASSETS = {"worker": WORKER, "stock": STOCK, "scorer": Path(__file__).resolve()}
CASES = (
    ("spider", 20262481, True),
    ("open", 20262482, False),
    ("shield", 20262483, True),
    ("ridge", 20262484, False),
    ("crossing", 20262485, True),
)
WINDOWS = (1, 100)
ACTIONS = ("rules", "v18", "focus", "left", "right", "pressure", "cover", "joint-salvo-live")


def cpu_time(child):
    times = [wintypes.FILETIME() for _ in range(4)]
    query = ctypes.WinDLL("kernel32", use_last_error=True).GetProcessTimes
    query.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4
    if not query(int(child._handle), *(ctypes.byref(t) for t in times)):
        raise ctypes.WinError(ctypes.get_last_error())
    return sum((t.dwHighDateTime << 32) + t.dwLowDateTime for t in times[2:]) / 10_000_000


def evaluate(family, seed, mixed, ticks, policy):
    label = f"{family}-{seed}-{ticks}"
    table = Path(f"actions-{label}.tsv")
    command = [str(WORKER), "--rollout-meta", str(policy), str(policy), str(table), "-", str(seed),
               "1", "0", str(STOCK), f"--meta-family={family}", "--meta-action-table",
               "--meta-order-actions", f"--meta-order-ticks={ticks}"]
    if mixed:
        command.append("--mixed-armies")
    observed_cpu = 0.0
    with subprocess.Popen(command, env={**os.environ, "RTS_ML_THREADS": "1"}, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as child:
        for _ in range(24):
            try:
                stdout, stderr = child.communicate(timeout=45)
                break
            except subprocess.TimeoutExpired:
                cpu = cpu_time(child)
                if child.poll() is None and cpu > observed_cpu:
                    print(f"{label} pid={child.pid} cpu_seconds={cpu:.2f}", flush=True)
                    observed_cpu = cpu
        else:
            child.kill()
            child.communicate()
            raise TimeoutError(f"{label} exceeded 1080 seconds")
        if child.returncode or stdout.strip() != f"META_ACTIONS 4 {len(ACTIONS)}":
            raise RuntimeError(f"{label}: {child.returncode}: {stdout[-400:]} {stderr[-800:]}")
        cpu = cpu_time(child)
    rows = {}
    with table.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["arena"], row["side"], int(row["action"])
            assert key not in rows, key
            rows[key] = row
    expected = {(f"{prefix}_{family}_{seed}_00", side, action)
                for prefix in ("generated", "approach") for side in ("Allied", "Enemy")
                for action in range(len(ACTIONS))}
    assert rows.keys() == expected
    print(f"Completed {label} {len(rows)} labels cpu_seconds={cpu:.2f}", flush=True)
    return rows, cpu


def compare(short, held):
    for key, row in short.items():
        assert row["features"] == held[key]["features"]
        if key[-1] < 2:
            assert row == held[key], (key, row, held[key])
    starts = sorted({key[:2] for key in short})

    def ceiling(rows):
        return mean((max(int(rows[(*start, action)]["win"]) for action in range(len(ACTIONS))) + 1) / 2
                    for start in starts)

    def totals(rows):
        return {key: sum(int(row[key]) for row in rows.values()) for key in ("moves", "attacks", "reused")}

    changes = []
    for key, row in short.items():
        before, after = int(row["win"]), int(held[key]["win"])
        if before != after:
            arena, side, action = key
            changes.append(dict(arena=arena, side=side, action=ACTIONS[action], before=before, after=after))
    return dict(control_ceiling=ceiling(short), held_ceiling=ceiling(held),
                control_orders=totals(short), held_orders=totals(held), changes=changes)


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    policy = Path("v18-fixed.tsv")
    coefficients = ["0"] * (len(ACTIONS) * 23)
    coefficients[2 * 23 - 1] = "10000"
    policy.write_text(",".join(coefficients), encoding="ascii")
    cases = []
    for family, seed, mixed in CASES:
        short, short_cpu = evaluate(family, seed, mixed, WINDOWS[0], policy)
        held, held_cpu = evaluate(family, seed, mixed, WINDOWS[1], policy)
        case = dict(family=family, seed=seed, mixed=mixed, cpu_seconds=[short_cpu, held_cpu], **compare(short, held))
        Path(f"paired-{family}.json").write_text(json.dumps(case, indent=2), encoding="utf-8")
        cases.append(case)
    report = dict(windows=WINDOWS, states=4 * len(cases), label_count=8 * len(ACTIONS) * len(cases),
                  control_ceiling=mean(case["control_ceiling"] for case in cases),
                  held_ceiling=mean(case["held_ceiling"] for case in cases),
                  gains=sum(change["after"] > change["before"] for case in cases for change in case["changes"]),
                  losses=sum(change["after"] < change["before"] for case in cases for change in case["changes"]))
    Path("orders-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
