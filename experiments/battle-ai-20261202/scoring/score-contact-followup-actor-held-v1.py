"""Collect actor traces on Ridge starts excluded from the actor models."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
actor_fit = import_module("score-contact-followup-actor-fit-v1")
old_transfer = import_module("score-contact-followup-ridge-slot-transfer-v1")
replay, LAB, BASE, long = actor_fit.replay, actor_fit.LAB, actor_fit.BASE, actor_fit.long
phases = replay.phases
SOURCE = LAB / "runs/rts-vox-followup-ridge-slot-xfer-v1/nodes/node_0" / old_transfer.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "prior_actor_cases": actor_fit.SOURCE,
          **{key: replay.ASSETS[key] for key in ("worker", "stock", "table_reader", "label_reader")},
          "actor_reader": replay.ASSETS["scorer"]}
OUTPUT = "contact-followup-actor-held-index.json"


def previous(case, suffix):
    name = f"ridge-slot-{case['seed']}-{case['opponent']}-{suffix}.tsv"
    return long.read_verified(SOURCE.parent / name, case["tables"][name])


def verify_overlap(rows, previous_rows, all_rows):
    for action, old in previous_rows.items():
        row = rows[action]
        assert all(row[field] == old[field] for field in phases.IDENTITY)
        if all_rows:
            for field in ("preview_trace", "exchange", "maneuver"):
                assert json.loads(row[field]) == json.loads(old[field])[:3]


def evaluate(case):
    scout, prior = (previous(case, stage) for stage in ("scout", "preview"))
    first = {side: json.loads(scout[side][BASE]["first_action"]) for side in phases.SIDES}
    path = Path(f"actor-held-{case['seed']}-{case['opponent']}.tsv")
    measured, cpu = phases.run(case, path, first, (phases.order_flag(scout), *replay.FLAGS), True, worker=replay.WORKER)
    for side in phases.SIDES:
        rows = measured[side]
        assert set(rows) == set(scout[side])
        verify_overlap(rows, scout[side], False)
        verify_overlap(rows, prior[side], True)
        root_ids = [tuple(frame) for frame in replay.decode(rows[BASE], BASE)[1]]
        for action, row in rows.items():
            _, frames = replay.decode(row, action)
            assert [tuple(frame) for frame in frames] == root_ids
    print(f"Completed {path.stem} cpu_seconds={cpu:.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, table=path.name, sha256=long.paired.digest(path),
                orders=sum(len(rows) - 1 for rows in measured.values()),
                overlaps=sum(len(rows) for rows in prior.values()), cpu_seconds=cpu)


def cases():
    rows = json.loads(SOURCE.read_bytes())["cases"]
    seen = {c["seed"] for c in json.loads(actor_fit.SOURCE.read_bytes())["cases"]}
    assert len(rows) == 16 and {r["seed"] for r in rows} == set(range(20264461, 20264469))
    assert {r["family"] for r in rows} == {"ridge"} and not seen.intersection(r["seed"] for r in rows)
    for seed in range(20264461, 20264469):
        assert sorted(r["opponent"] for r in rows if r["seed"] == seed) == ["rules", "v18"]
    return rows


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen held Ridge replay inputs differ from the request")
    with ThreadPoolExecutor(max_workers=3) as pool:
        measured = list(pool.map(evaluate, cases()))
    summary = {k: sum(c[k] for c in measured) for k in ("orders", "overlaps", "cpu_seconds")}
    summary.update(tables=len(measured), games=2 * len(measured))
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, summary=summary, cases=measured), indent=2) + "\n",
                            encoding="utf-8")
    print(json.dumps({"objective": summary["orders"], **summary}), flush=True)


if __name__ == "__main__":
    main()
