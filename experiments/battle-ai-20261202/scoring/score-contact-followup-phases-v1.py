"""Replay only the 40/80-tick observations of already labeled second routes."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
horizons = import_module("score-contact-followup-horizon-v1")
historical = import_module("score-contact-followup-training-v1")
current, model = horizons.current, horizons.model
paired, BASE = model.paired, horizons.BASE
LAB = horizons.LAB
WORKER = LAB / "scoring/train_battle_contact_followup_phases_v1.exe"
SOURCES = {"current": horizons.SOURCE, "recorded": historical.ASSETS["recorded"]}
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": current.contact.MODEL,
          "table_reader": Path(horizons.__file__).resolve(), **SOURCES}
OUTPUT = "contact-followup-phases-index.json"
KEYS = ("family", "seed", "deployment", "mixed", "opponent")
IDENTITY = ("arena", "side", "first_tick", "first_action", "tick", "action", "features", "context")
SIDES = current.SIDES


def sources():
    starts = set()
    for cohort, path in SOURCES.items():
        index = json.loads(path.read_bytes())
        assert index["delay"] == current.followup.DELAY and index["followup_horizon"] == 80
        seeds = {c["seed"] for c in index["cases"]}
        assert not starts.intersection(seeds)
        starts.update(seeds)
        for case in index["cases"]:
            for record in (case["replays"] if cohort == "recorded" else [case]):
                yield cohort, case, path.parent / record["table"], record["sha256"]


def requested(rows):
    return {side: {action: row for action, row in rows[side].items() if action == BASE or action[0] == 1}
            for side in SIDES}


def run(case, path, first, flags, after_continue, *, worker=WORKER):
    family, seed, deployment, mixed, opponent = (case[k] for k in KEYS)
    keys = ":".join(",".join(map(str, first[side])) for side in SIDES)
    command = [str(worker), "--probe-adaptive-contact", str(current.contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--expanded-menu",
               f"--followup-after-order={current.followup.DELAY}", f"--followup-first-orders={keys}", *flags]
    if after_continue:
        command.append("--followup-after-continue")
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, elapsed = current.contact.run_worker(command, path.stem, threads=2)
    rows = horizons.load_table(path)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, rows.values()))}"
    return rows, elapsed


def order_flag(rows):
    return "--label-contact-orders=" + ":".join(";".join(",".join(map(str, action)) for action in sorted(rows[side])
                                                       if action != BASE) for side in SIDES)


def verify(observation, label):
    assert all(observation[key] == label[key] for key in IDENTITY)
    trace, exchange, maneuver = (json.loads(observation[key]) for key in ("preview_trace", "exchange", "maneuver"))
    if int(label["tick"]) < 0:
        assert not any((trace, exchange, maneuver)) and int(label["preview_ticks"]) == 0
        return
    assert len(trace) == len(exchange) == len(maneuver) == 2
    assert all(len(entry) == 9 for entry in trace) and 0 <= trace[0][0] <= 40 and trace[0][0] <= trace[1][0] <= 80
    assert all(len(entry) == 12 and min(entry) >= 0 for entry in exchange)
    assert all(len(entry) == 16 and min(entry) >= 0 for entry in maneuver)
    assert (trace[1][0], trace[1][-1]) == (int(label["preview_ticks"]), float(label["preview_score"]))
    if min(trace[1][4:6]) == 0:
        assert trace[1][1] == int(label["win"])


def evaluate(job):
    cohort, case, label_path, digest = job
    assert paired.digest(label_path) == digest
    labels = requested(horizons.load_table(label_path))
    first = {side: json.loads(labels[side][BASE]["first_action"]) for side in SIDES}
    path = Path(f"phases-{label_path.name}")
    rows, elapsed = run(case, path, first, (order_flag(labels), "--followup-phases-only"), after_continue=cohort == "current")
    for side in SIDES:
        assert set(labels[side]) == set(rows[side])
        for action, row in rows[side].items():
            verify(row, labels[side][action])
    print(f"Completed {path.stem} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(**{k: case[k] for k in KEYS}, cohort=cohort, table=path.name, sha256=paired.digest(path),
                original=str(label_path), original_sha256=digest, cpu_seconds=elapsed,
                games={side: len(rows[side]) - 1 for side in SIDES})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen second-route phase inputs differ from the request")
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(evaluate, sources()))
    routes = sum(sum(case["games"].values()) for case in cases)
    summary = dict(tables=len(cases), routes=routes, cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, summary=summary, cases=cases), indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": routes, **summary}), flush=True)


if __name__ == "__main__":
    main()
