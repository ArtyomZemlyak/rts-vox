"""Measure the cost of omitting already resolved RTS opening continuations."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import median

sys.path.insert(0, str(Path(__file__).resolve().parent))
held = import_module("score-meta-opening-combined-transfer-v1")
combined, sparse, transfer, absolute = held.combined, held.sparse, held.transfer, held.absolute
SOURCE = sparse.fresh.LAB / "runs/rts-vox-meta-combined-transfer-v1/nodes/node_0" / held.OUTPUT
WORKER = sparse.fresh.LAB / "scoring/train_battle_meta_partial_plan_v1.exe"
ASSETS = {**held.ASSETS, "scorer": Path(__file__).resolve(), "held_reader": held.ASSETS["scorer"],
          "held_results": SOURCE, "partial_worker": WORKER}
OUTPUT = "meta-opening-partial-plan-index.json"
SEED = 20264752
FAMILIES = ("open", "spider")
BASELINE = combined.BASELINE


def archived_read(job, kind):
    info = job["tables"][kind]
    path = SOURCE.parent / info["table"]
    assert transfer.digest(path) == info["sha256"]
    return sparse.load_rows(path)


def schedules(job, older, family):
    menu = {(case["arena"], state["side"]): set(state["actions"]) | {BASELINE}
            for case in job["cases"] if case["opponent"] == "v18" and case["family"] == family
            for state in case["states"]}
    preview = {**combined.labels.recorded(older, "preview"), **archived_read(job, "preview")}
    truth = {key: value for case in job["cases"] if case["opponent"] == "v18" and case["family"] == family
             for state in case["states"] for key, value in
             [((case["arena"], state["side"], action), w) for action, w in zip(state["actions"], state["outcomes"], strict=True)]}
    known = sparse.resolved_outcomes(preview, {key: dict(actions=a) for key, a in menu.items()})
    assert all(known[k] == truth[k] for k in known.keys() & truth.keys())
    need = {key: {a for a in actions if (*key, a) not in known} for key, actions in menu.items()}
    strict = {key: actions or {BASELINE} for key, actions in need.items()}
    return need, strict, known, truth


def measure(job, older, family, paths):
    seed, mixed = job["seed"], job["mixed"]
    partial, strict, known, truth = schedules(job, older, family)
    order = (False, True, True, False) if (family == "open") != mixed else (True, False, False, True)
    prefix = f"{seed}-{absolute.ROSTERS[mixed]}-{family}"
    rows_by_mode, trials, tables = {}, [], {}
    for i, reduced in enumerate(order):
        mode = "partial" if reduced else "strict"
        requested = partial if reduced else strict
        name = f"partial-plan-{family}-{i}-{mode}"
        plan = sparse.plan(Path(f"{prefix}-{name}.tsv"), requested)
        opts = ("--meta-combined-orders", "--meta-action-table", f"--meta-order-plan={plan}")
        if reduced:
            opts += ("--meta-order-plan-partial",)
        rows, tables[name] = sparse.execute(seed, mixed, paths, name, opts, family=family,
                                           worker=WORKER, action_count=combined.ACTION_COUNT)
        tables[f"{name}-plan"] = dict(table=plan.name, sha256=transfer.digest(plan))
        assert rows.keys() == {(*key, a) for key, actions in requested.items() for a in actions}
        exact = {key: int(row["win"]) for key, row in rows.items()}
        assert all(w == exact[key] for key, w in known.items() if key in exact)
        assert all((exact | known)[key] == w for key, w in truth.items())
        # A dropped placeholder may change whether an identical retained branch ran first.
        comparable = {key: {k: v for k, v in row.items() if k != "reused"} for key, row in rows.items()}
        assert rows_by_mode.setdefault(mode, comparable) == comparable
        trials.append(dict(mode=mode, **tables[name]))
    assert all(rows_by_mode["strict"][key] == row for key, row in rows_by_mode["partial"].items())
    counts = {mode: len(rows) for mode, rows in rows_by_mode.items()}
    cpu = {mode: median(t["cpu_seconds"] for t in trials if t["mode"] == mode) for mode in counts}
    result = dict(seed=seed, roster=absolute.ROSTERS[mixed], family=family, resolved=len(known),
                  rows=counts, median_cpu_seconds=cpu, trials=trials, tables=tables)
    print(json.dumps({key: value for key, value in result.items() if key not in ("trials", "tables")}), flush=True)
    return result


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen partial-plan inputs differ from the request")
    old = {(d["seed"], d["mixed"]): d for d in json.loads(combined.labels.SOURCE.read_bytes())["jobs"]}
    record = json.loads(SOURCE.read_bytes())
    scopes = [(job, old[SEED, job["mixed"]], family) for job in record["jobs"] if job["seed"] == SEED
              for family in FAMILIES]
    paths = combined.create_controls()
    with ThreadPoolExecutor(max_workers=2) as pool:
        jobs = list(pool.map(lambda scope: measure(*scope, paths), scopes))
    assert len(jobs) == 4
    cpu = {mode: sum(job["median_cpu_seconds"][mode] for job in jobs) for mode in ("strict", "partial")}
    rows = {mode: sum(job["rows"][mode] for job in jobs) for mode in ("strict", "partial")}
    summary = dict(paired_rows=rows, cpu_seconds=cpu, cpu_reduction=1 - cpu["partial"] / cpu["strict"])
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, jobs=jobs, summary=summary), indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=summary["cpu_reduction"], **summary)), flush=True)


if __name__ == "__main__":
    main()
