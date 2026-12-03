"""Verify every terminal label produced by the 400-tick checkpoint route."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
router = import_module("score-meta-opening-budget-router-v1")
sparse, transfer, direction = router.sparse, router.transfer, router.direction
ASSETS = {**router.ASSETS, "scorer": Path(__file__).resolve(), "labels": router.LABELS,
          "router": router.ASSETS["scorer"]}
OUTPUT = "meta-opening-budget-replay-audit-index.json"


def verify(job, controls):
    seed, mixed, info = job
    source = router.LABELS.parent / info["table"]
    assert transfer.digest(source) == info["sha256"]
    prior = sparse.load_rows(source)
    if "checkpoint_ticks_reused" not in info:
        raise ValueError(f"{info['table']} did not use the checkpoint route")
    requests = {}
    for arena, side, a in prior:
        requests.setdefault((arena, side), []).append(a)
    plan = sparse.plan(Path(info["table"]).with_name(f"no-resume-{info['table']}"), requests)
    flags = ("--meta-combined-orders", *direction.STUDY.flags, "--meta-action-table", "--meta-order-plan-partial",
             f"--meta-order-plan={plan}", "--meta-order-end-hash")
    measured, info = sparse.execute(seed, mixed, controls, "no-resume-v18", flags, worker=router.WORKER,
                                    action_count=direction.STUDY.action_count)
    assert measured.keys() == prior.keys()
    changes = []
    for key, record in measured.items():
        old = prior[key]
        assert all(record[name] == old[name] for name in ("features", "tick", "moves", "attacks"))
        changes.extend(dict(key=key, field=name, resumed=old[name], full=record[name])
                       for name in ("win", "score") if old[name] != record[name])
    return dict(rows=len(prior), changes=changes, artifacts=[dict(table=plan.name, sha256=transfer.digest(plan)), info])


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen checkpoint audit inputs differ from the request")
    source = json.loads(router.LABELS.read_bytes())
    indexed = []
    for job in source["jobs"]:
        row = job["rows"][0]
        mixed = row["roster"] == router.absolute.ROSTERS[True]
        indexed.extend((row["seed"], mixed, info) for info in job["tables"] if info["table"].endswith("-budget-v18.tsv"))
    controls = router.actors.paired.create_controls(direction.STUDY.action_count)
    with ThreadPoolExecutor(max_workers=3) as pool:
        verified = list(pool.map(lambda job: verify(job, controls), indexed))
    changes = [r for result in verified for r in result["changes"]]
    rows = sum(result["rows"] for result in verified)
    assert rows == source["coverage"]["v18/simulated"]
    win_changes = sum(change["field"] == "win" for change in changes)
    result = dict(assets=frozen, verified_rows=rows, outcome_changes=win_changes, different_scores=len(changes) - win_changes,
                  changes=changes, jobs=verified)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=rows - win_changes, rows=rows, score_changes=result["different_scores"],
                          outcome_changes=win_changes)), flush=True)


if __name__ == "__main__":
    main()
