"""Add 40/80-tick actor observations for the broad corpus's proposed orders."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
early = import_module("score-contact-followup-early-width-v1")
actor, replay, long, BASE = early.actor, early.replay, early.long, early.BASE
phases, expanded, LAB = early.phases, early.expanded, early.replay.long.LAB
SOURCE = LAB / "runs/rts-vox-followup-menu-expansion-v1/nodes/node_0" / expanded.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "prior_actor_cases": actor.SOURCE,
          **{key: replay.ASSETS[key] for key in ("worker", "stock", "table_reader", "label_reader")},
          "actor_reader": replay.ASSETS["scorer"]}
OUTPUT = "contact-followup-early-corpus-index.json"


def cases():
    expanded_cases = json.loads(SOURCE.read_bytes())["cases"]
    prior = {c["archive_table"]: c for c in json.loads(actor.SOURCE.read_bytes())["cases"] if c["dataset"] == "broad"}
    assert len(expanded_cases) == len(prior) == 80
    for case in expanded_cases:
        matched = prior[case["table"]]
        assert all(matched[k] == case[k] for k in phases.KEYS)
        assert matched["archive_sha256"] == case["sha256"]
        yield case, matched


def evaluate(job):
    case, fixed = job
    files = case["new_table"]
    expected = {state["side"]: {BASE, *(tuple(option["added"]) for option in state["options"].values())}
                for state in case["states"]}
    counts = dict(orders=sum(len(row) - 1 for row in expected.values()),
                  target_orders=sum(a[0] == 0 for row in expected.values() for a in row),
                  route_orders=sum(a[0] == 1 for row in expected.values() for a in row),
                  joint_orders=sum(a[0] == 2 for row in expected.values() for a in row),
                  paired_orders=sum(a[0] == 4 for row in expected.values() for a in row))
    result = dict(**{k: case[k] for k in phases.KEYS}, cohort=case["cohort"], fixed_actor_table=fixed["table"],
                  fixed_actor_sha256=fixed["sha256"], archive_table=case["table"], **counts)
    if not counts["orders"]:
        assert not files
        return dict(result, table=None, sha256=None, cpu_seconds=0)
    name, digest = next(iter(files.items()))
    assert len(files) == 1
    reference = long.read_verified(SOURCE.parent / name, digest)
    actors = long.read_verified(actor.SOURCE.parent / fixed["table"], fixed["sha256"])
    first = {side: json.loads(reference[side][BASE]["first_action"]) for side in phases.SIDES}
    path = Path(f"early-{name}")
    flags = (phases.order_flag(reference), "--followup-phases-only", "--followup-actors")
    measured, cpu = phases.run(case, path, first, flags, case["cohort"] == "current", worker=replay.WORKER)
    for side in phases.SIDES:
        rows, archived = measured[side], reference[side]
        assert set(rows) == set(archived) == expected[side]
        for action, row in rows.items():
            old = archived[action]
            assert all(row[field] == old[field] for field in phases.IDENTITY)
            for field in ("preview_trace", "exchange", "maneuver"):
                assert json.loads(row[field]) == json.loads(old[field])[:2]
            _, frames = replay.decode(row, action)
            if action == BASE:
                assert frames == replay.decode(actors[side][BASE], BASE)[1][:2]
    print(f"Completed {path.stem} orders={counts['orders']} cpu_seconds={cpu:.2f}", flush=True)
    return dict(result, table=path.name, sha256=long.paired.digest(path), cpu_seconds=cpu)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen wide early corpus inputs differ from the request")
    with ThreadPoolExecutor(max_workers=3) as pool:
        measured = list(pool.map(evaluate, cases()))
    keys = ("orders", "target_orders", "route_orders", "joint_orders", "paired_orders", "cpu_seconds")
    summary = {k: sum(c[k] for c in measured) for k in keys}
    summary.update(games=2 * len(measured), tables=sum(c["table"] is not None for c in measured))
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, summary=summary, cases=measured), indent=2) + "\n",
                            encoding="utf-8")
    print(json.dumps({"objective": summary["orders"], **summary}), flush=True)


if __name__ == "__main__":
    main()
