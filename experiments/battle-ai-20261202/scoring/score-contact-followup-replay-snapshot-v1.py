"""Verify the adaptive replay without serializing an unused world snapshot."""

import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parent))
replay = import_module("score-contact-followup-actor-replay-v1")
long, phases, BASE = replay.long, replay.phases, replay.BASE
SOURCE = replay.SOURCES["broad"]
NEW = long.LAB / "scoring/train_battle_contact_no_adaptive_snapshot_v1.exe"
WORKERS = {"old": replay.WORKER, "new": NEW}
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "worker_old": replay.WORKER, "worker_new": NEW,
          "stock": phases.ASSETS["stock"], "reader": replay.ASSETS["table_reader"]}
OUTPUT = "contact-followup-replay-snapshot-index.json"


def choose_cases():
    cases = json.loads(SOURCE.read_bytes())["cases"]
    strata = (("open", "close", "rules"), ("ridge", "approach", "rules"),
              ("crossing", "approach", "rules"), ("spider", "close", "v18"))
    return [next(c for c in cases if c["cohort"] == "current" and tuple(c[k] for k in ("family", "deployment", "opponent")) == s)
            for s in strata]


def probe(case, name, flags, repetitions):
    archived = long.read_verified(SOURCE.parent / case["table"], case["sha256"])
    first = {side: json.loads(archived[side][BASE]["first_action"]) for side in phases.SIDES}
    elapsed = {key: [] for key in WORKERS}
    digest, rows = None, 0
    for repetition in range(repetitions):
        order = WORKERS if repetition % 2 == 0 else reversed(WORKERS)
        for label in order:
            path = Path(f"snapshot-{name}-{case['seed']}-{repetition}-{label}.tsv")
            measured, cpu = phases.run(case, path, first, flags, True, worker=WORKERS[label])
            actual = long.paired.digest(path)
            if digest is None:
                digest, rows = actual, sum(map(len, measured.values()))
            assert actual == digest
            elapsed[label].append(cpu)
    print(f"Matched {name} {case['family']} {case['seed']} rows={rows}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, probe=name, rows=rows, sha256=digest, elapsed=elapsed,
                cpu_median={label: median(values) for label, values in elapsed.items()})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen snapshot benchmark inputs differ from the request")
    cases = choose_cases()
    benchmarks = [probe(c, "features", ("--followup-features-only",), 3) for c in cases]
    benchmarks.append(probe(cases[1], "phases", ("--followup-fixed-routes=3", *replay.FLAGS), 1))
    benchmarks.append(probe(cases[0], "labels", ("--followup-fixed-routes=3", "--followup-checkpoints=160,320"), 1))
    summary = dict(tables=len(benchmarks), rows=sum(b["rows"] for b in benchmarks),
                   features_cpu={key: sum(b["cpu_median"][key] for b in benchmarks if b["probe"] == "features")
                                 for key in WORKERS})
    result = dict(assets=frozen, summary=summary, benchmarks=benchmarks)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["features_cpu"]["old"] - summary["features_cpu"]["new"], **summary}), flush=True)


if __name__ == "__main__":
    main()
