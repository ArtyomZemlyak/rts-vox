"""Verify that already finished native previews can supply opening WDL labels."""

import json
import os
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

sys.path.insert(0, str(Path(__file__).resolve().parent))
sparse = import_module("score-meta-opening-sparse-transfer-v1")
SOURCE = sparse.fresh.LAB / "runs/rts-vox-meta-sparse-transfer-v1/nodes/node_0" / sparse.OUTPUT
ASSETS = {**sparse.ASSETS, "scorer": Path(__file__).resolve(), "sparse_reader": sparse.ASSETS["scorer"],
          "recorded": SOURCE}
OUTPUT = "meta-opening-preview-reuse-index.json"
SCOPES = ((20264751, False), (20264751, True))


def verify(job):
    preview_info, terminal_info = (job["tables"][key] for key in ("preview", "v18"))
    paths = [SOURCE.parent / row["table"] for row in (preview_info, terminal_info)]
    assert [sparse.transfer.digest(path) for path in paths] == [preview_info["sha256"], terminal_info["sha256"]]
    preview, truth = map(sparse.load_rows, paths)
    decisions = {(c["arena"], s["side"]): s for c in job["cases"] if c["opponent"] == "v18" for s in c["states"]}
    known = sparse.resolved_outcomes(preview, decisions)
    assert all(int(truth[key]["win"]) == outcome for key, outcome in known.items())
    return decisions, known, truth


def bench(job, paths):
    seed, mixed = job["seed"], job["mixed"]
    roster = sparse.absolute.ROSTERS[mixed]
    decisions, known, truth = verify(job)
    full = {key: tuple(d["actions"]) for key, d in decisions.items()}
    reduced = sparse.remaining_actions(decisions, known)
    schedules = (("reuse-full", full), ("reuse-reduced", reduced))
    if mixed:
        schedules = tuple(reversed(schedules))
    tables, result = {}, {}
    for mode, actions in schedules:
        plan = sparse.plan(Path(f"{mode}-{seed}-{roster}-plan.tsv"), actions)
        rows, elapsed = sparse.execute(seed, mixed, paths, mode,
                                       ("--meta-action-table", f"--meta-order-plan={plan}"))
        assert rows.keys() == {(*key, a) for key, choices in actions.items() for a in choices}
        assert all({k: v for k, v in row.items() if k != "reused"}
                   == {k: v for k, v in truth[action].items() if k != "reused"} for action, row in rows.items())
        tables[mode] = elapsed
        result[mode] = {k: int(r["win"]) for k, r in rows.items()}
    assert result["reuse-full"] == {**known, **result["reuse-reduced"]}
    print(f"{seed} {roster}: {len(truth)} labels restored exactly, {tables['reuse-reduced']['rows']} full repeats",
          flush=True)
    return dict(seed=seed, mixed=mixed, labels=len(truth), resolved=len(known), results=tables)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: sparse.transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen preview reuse inputs differ from the request")
    jobs = json.loads(SOURCE.read_bytes())["jobs"]
    verified = [verify(job) for job in jobs]
    paths = sparse.create_controls()
    scoped = { (job["seed"], job["mixed"]): job for job in jobs }
    with ThreadPoolExecutor(max_workers=2) as pool:
        measured = list(pool.map(lambda key: bench(scoped[key], paths), SCOPES))
    totals = {mode: sum(r["results"][mode]["cpu_seconds"] for r in measured)
              for mode in ("reuse-full", "reuse-reduced")}
    commands = {mode: sum(r["results"][mode]["rows"] for r in measured) for mode in totals}
    out = dict(assets=frozen, historical_labels=sum(len(truth) for _, _, truth in verified),
               exact_observed=sum(len(known) for _, known, _ in verified),
               full_repeats={mode: commands[mode] for mode in totals}, cpu=totals, cases=measured)
    Path(OUTPUT).write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": 1 - totals["reuse-reduced"] / totals["reuse-full"],
                      "cpu": totals, "rows": commands}), flush=True)


if __name__ == "__main__":
    main()
