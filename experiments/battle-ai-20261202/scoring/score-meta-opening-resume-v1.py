"""Measure exact continuation of unfinished RTS opening forecasts from checkpoints."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parent))
direction = import_module("score-meta-directional-flanks-v1")
release, paired, transfer, absolute = direction.release, direction.paired, direction.transfer, direction.absolute
sparse = release.sparse
LAB = direction.LAB
WORKER = LAB / "scoring/train_battle_meta_checkpoints_v1.exe"
SOURCE = direction.HELD_ARCHIVE
ASSETS = {**release.ASSETS, "scorer": Path(__file__).resolve(), "resume_worker": WORKER, "scope": SOURCE,
          "sparse_reader": sparse.ASSETS["scorer"]}
OUTPUT = "meta-opening-resume-index.json"
DENSE_OUTPUT = "meta-opening-resume-dense-index.json"
SEED = 20264772
FAMILIES = ("open", "spider")


def archive(job, kind, family):
    return {key: row for key, row in paired.archive(job, kind, SOURCE.parent).items()
            if transfer.ARENA.fullmatch(key[0])[2] == family}


def requests(rows):
    result = {}
    for arena, side, action in rows:
        result.setdefault((arena, side), set()).add(action)
    return result


def measure(job, family, paths, *, verify_hash=False, repetitions=2, dense=False):
    seed, mixed = job["seed"], job["mixed"]
    scope = f"{seed}-{absolute.ROSTERS[mixed]}-{family}"
    if verify_hash:
        scope += "-hash"
    archived = {mode: archive(job, name, family) for mode, name in (("preview", "preview"), ("terminal", "v18"))}
    keys = {mode: set(rows) for mode, rows in archived.items()}
    if dense:
        keys["terminal"] = {key for key, row in archived["preview"].items()
                            if min(json.loads(row["phase_trace"])[-1][4:6]) > 0}
        assert archived["terminal"].keys() <= keys["terminal"]
    plans = {mode: sparse.plan(Path(f"resume-{scope}-{mode}.tsv"), requests(rows)) for mode, rows in keys.items()}
    artifacts = {f"{mode}_plan": dict(table=p.name, sha256=transfer.digest(p)) for mode, p in plans.items()}
    hashes = ("--meta-order-end-hash",) if verify_hash else ()
    order = ([False, True, True, False] if mixed else [True, False, False, True])[:2 * repetitions]
    trials = []
    observed = {}
    checks = {}

    for i, resumed in enumerate(order):
        with TemporaryDirectory(prefix=f"opening-resume-{scope}-", dir=LAB) as scratch:
            cache = Path(scratch) / "cache"
            assert cache.resolve().is_relative_to(LAB.resolve())
            summary = dict(resumed=resumed)
            rows_by_phase = {}
            for phase in ("preview", "terminal"):
                is_preview = phase == "preview"
                flags = ("--meta-combined-orders", *release.STUDY.flags, "--meta-action-table",
                         "--meta-order-plan-partial", f"--meta-order-plan={plans[phase]}", *hashes)
                if is_preview:
                    offsets = ",".join(map(str, sparse.CHECKPOINTS))
                    flags += ("--meta-order-preview", f"--meta-order-checkpoints={offsets}")
                if resumed:
                    mode = "save" if is_preview else "resume"
                    flags += (f"--meta-order-{mode}={cache}",)
                name = f"resume-{scope}-{i}-{phase}"
                rows, metadata = sparse.execute(seed, mixed, paths, name, flags, family=family,
                                                worker=WORKER, action_count=release.STUDY.action_count)
                assert rows.keys() == keys[phase]
                for key, row in archived[phase].items():
                    assert all(v == rows[key][k] for k, v in row.items() if k != "reused")
                if verify_hash:
                    assert all(len(row["end_hash"]) == 16 for row in rows.values())
                assert observed.setdefault(phase, rows) == rows
                artifacts[name] = metadata
                summary[phase] = metadata
                rows_by_phase[phase] = rows
            if resumed:
                manifest = cache / "manifest.tsv"
                snapshots = list(cache.glob("*.snapshot"))
                summary.update(bytes_saved=sum(p.stat().st_size for p in snapshots), snapshot_files=len(snapshots),
                               snapshot_aliases=len(manifest.read_text(encoding="utf-8").splitlines()) - 1,
                               manifest_sha256=transfer.digest(manifest))
                reused = summary["terminal"]["checkpoint_ticks_reused"]
                expected_cap = sum(json.loads(rows_by_phase["preview"][key]["phase_trace"])[-1][0]
                                   for key in rows_by_phase["terminal"])
                assert 0 <= reused <= expected_cap
                assert bool(reused) == bool(expected_cap)
                checks.update(identical_table_rows=sum(map(len, rows_by_phase.values())),
                              matched_end_hashes=sum(map(len, rows_by_phase.values())) if verify_hash else 0)
            trials.append(summary)
    assert len(trials) == repetitions * 2
    cpu = {mode: {phase: median(t[phase]["cpu_seconds"] for t in trials if t["resumed"] == resumed)
                  for phase in ("preview", "terminal")} for mode, resumed in (("plain", False), ("resumed", True))}
    result = dict(seed=seed, roster=absolute.ROSTERS[mixed], family=family, median_cpu_seconds=cpu,
                  trials=trials, tables=artifacts, parity=checks)
    print(json.dumps({key: value for key, value in result.items() if key not in ("trials", "tables")}), flush=True)
    return result


def main():
    if sys.argv[2:] not in ([], ["--dense"]):
        raise ValueError("Expected a frozen input file and optional --dense")
    dense = sys.argv[2:] == ["--dense"]
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen opening continuation inputs differ from the request")
    source = json.loads(SOURCE.read_bytes())
    scopes = [(job, family) for job in source["jobs"] if job["seed"] == SEED for family in FAMILIES]
    paths = paired.create_controls(release.STUDY.action_count)
    with ThreadPoolExecutor(max_workers=2) as pool:
        if dense:
            scopes = [(j, f) for j, f in scopes if (j["mixed"], f) in ((True, "open"), (False, "spider"))]
            jobs = list(pool.map(lambda scope: measure(*scope, paths, verify_hash=True, dense=True), scopes))
            proofs = []
        else:
            jobs = list(pool.map(lambda scope: measure(*scope, paths), scopes))
            proofs = list(pool.map(lambda scope: measure(*scope, paths, verify_hash=True, repetitions=1), scopes))
    assert len(jobs) == (2 if dense else 4)
    cpu = {mode: {phase: sum(job["median_cpu_seconds"][mode][phase] for job in jobs) for phase in ("preview", "terminal")}
           for mode in ("plain", "resumed")}
    totals = {mode: sum(values.values()) for mode, values in cpu.items()}
    gain = 1 - totals["resumed"] / totals["plain"]
    report = dict(assets=frozen, jobs=[*jobs, *proofs], summary=dict(cpu_seconds=cpu, total_cpu_seconds=totals, saving=gain))
    Path(DENSE_OUTPUT if dense else OUTPUT).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=gain, **report["summary"])), flush=True)


if __name__ == "__main__":
    main()
