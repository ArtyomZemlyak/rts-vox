"""Replay actor traces alongside unchanged, archived second-order observations."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
ridge = import_module("score-contact-followup-ridge-menu-v1")
extension = import_module("score-contact-followup-extension-fit-v1")
long, phases, BASE = ridge.long, ridge.phases, ridge.BASE
RIDGE = long.LAB / "runs/rts-vox-followup-ridge-menu-v1/nodes/node_0" / ridge.OUTPUT
WORKER = long.LAB / "scoring/train_battle_contact_followup_actors_v1.exe"
SOURCES = {"broad": extension.SOURCE, "ridge": RIDGE}
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": phases.ASSETS["stock"],
          "table_reader": Path(phases.__file__).resolve(), "label_reader": Path(long.__file__).resolve(),
          **SOURCES}
OUTPUT = "contact-followup-actor-replay-index.json"
FLAGS = ("--followup-phases-only", "--followup-checkpoints=160", "--followup-actors")
ROLE_COUNTS = {0: (True, False, False), 1: (False, True, False), 2: (True, True, False),
               3: (False, False, False), 4: (False, True, True)}


def decode(row, action):
    roles, frames, trace = (json.loads(row[key]) for key in ("order_actors", "actor_frames", "preview_trace"))
    assert tuple(actor >= 0 for actor in roles) == ROLE_COUNTS[action[0]]
    ordered = [i for i in roles if i >= 0]
    assert len(ordered) == len(set(ordered))
    assert len(frames) == len(trace)
    if frames:
        ids = [sample[0] for sample in frames[0]]
        assert ids == sorted(set(ids)) and set(ordered).issubset(ids)
        assert all([sample[0] for sample in frame] == ids for frame in frames)
        for frame in frames:
            for sample in frame:
                assert len(sample) == 16 and all(type(value) is int for value in sample)
                assert all(sample[i] in (0, 1) for i in (1, 2, 6, 8, 9, 15))
                assert sample[7] >= 0 and sample[10] >= 0 and sample[11] >= -1
                assert sample[12] >= -1 and sample[13] >= 0 and -1 <= sample[14] < 14
    return roles, [{sample[0]: sample[1:] for sample in frame} for frame in frames]


def evaluate(job):
    cohort, source, case = job
    path = Path(f"actors-{cohort}-{case['table']}")
    prior = long.read_verified(source.parent / case["table"], case["sha256"])
    first = {side: json.loads(prior[side][BASE]["first_action"]) for side in phases.SIDES}
    flags = (phases.order_flag(prior), *FLAGS)
    rows, elapsed = phases.run(case, path, first, flags, cohort == "ridge" or case.get("cohort") == "current",
                               worker=WORKER)
    for side in phases.SIDES:
        assert set(rows[side]) == set(prior[side])
        for action, row in rows[side].items():
            old = prior[side][action]
            assert all(row[key] == old[key] for key in phases.IDENTITY), (side, action, cohort, path)
            trace = json.loads(row["preview_trace"])
            archived = json.loads(old["preview_trace"])
            if cohort == "broad":
                assert trace == archived[:3], (side, action, trace, archived)
                assert all(json.loads(row[key]) == json.loads(old[key])[:3] for key in ("exchange", "maneuver"))
            else:
                assert trace[1:] == archived[:2], (side, action, trace, archived)
            _, frames = decode(row, action)
            _, baseline = decode(rows[side][BASE], BASE)
            assert [list(frame) for frame in frames] == [list(frame) for frame in baseline]
    print(f"Completed {path.stem} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(**{key: case[key] for key in phases.KEYS}, dataset=cohort, table=path.name,
                sha256=long.paired.digest(path), archive_table=case["table"], archive_sha256=case["sha256"],
                cpu_seconds=elapsed, rows=sum(map(len, rows.values())))


def jobs():
    for cohort, source in SOURCES.items():
        for case in json.loads(source.read_bytes())["cases"]:
            yield cohort, source, case


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen actor replay inputs differ from the request")
    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(evaluate, jobs()))
    summary = {cohort: dict(tables=len(cases), states=2 * len(cases),
                           orders=sum(case["rows"] - 2 for case in cases),
                           cpu_seconds=sum(case["cpu_seconds"] for case in cases))
               for cohort in SOURCES if (cases := [case for case in results if case["dataset"] == cohort])}
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, summary=summary, cases=results), indent=2) + "\n",
                            encoding="utf-8")
    print(json.dumps({"objective": sum(s["orders"] for s in summary.values()), **summary}), flush=True)


if __name__ == "__main__":
    main()
