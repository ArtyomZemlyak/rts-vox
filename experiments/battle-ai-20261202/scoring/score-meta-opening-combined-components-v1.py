"""Verify solo components for RTS openings that improved the measured menu."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
combined = import_module("score-meta-opening-combined-labels-v1")
sparse, transfer, absolute = combined.sparse, combined.transfer, combined.absolute
SOURCE = sparse.fresh.LAB / "runs/rts-vox-meta-combined-labels-v1/nodes/node_0" / combined.OUTPUT
ASSETS = {**combined.ASSETS, "scorer": Path(__file__).resolve(), "combined_reader": combined.ASSETS["scorer"],
          "combined_labels": SOURCE}
OUTPUT = "meta-opening-combined-components-index.json"
BASELINE = combined.BASELINE
COMPONENTS = {a: (BASELINE, parent, sparse.SALVO, a) for a, parent in combined.COMBINED.items()}


def witnesses(rows):
    results = []
    for row in rows:
        arena, side = row["arena"], row["side"]
        for opponent, points in row["terminal"].items():
            y = {int(a): outcome for a, outcome in points.items()}
            best_old = max(outcome for a, outcome in y.items() if a not in combined.COMBINED)
            for a in sorted(combined.COMBINED.keys() & y.keys()):
                if y[a] > best_old:
                    results.append(dict(arena=arena, side=side, opponent=opponent, hybrid=a,
                                        previous=best_old, labels=y.copy()))
    return results


def run(job, paths):
    seed, mixed = job["seed"], job["mixed"]
    prefix = f"{seed}-{absolute.ROSTERS[mixed]}"
    rows = job["observations"]
    table = job["tables"]["features"]
    feature_path = SOURCE.parent / table["table"]
    assert transfer.digest(feature_path) == table["sha256"]
    features = sparse.load_rows(feature_path)
    findings = witnesses(rows)
    initial = {(row["arena"], row["side"]): row for row in rows}
    tables = {}
    for opponent in sparse.OPPONENTS:
        needed = {key: set() for key in initial}
        cases = [case for case in findings if case["opponent"] == opponent]
        for case in cases:
            missing = set(COMPONENTS[case["hybrid"]]) - case["labels"].keys()
            needed[case["arena"], case["side"]].update(missing)
        if not any(needed.values()):
            continue
        requested = {key: options or {BASELINE} for key, options in needed.items()}
        schedule = sparse.plan(Path(f"combined-components-{prefix}-{opponent}.tsv"), requested)
        output, tables[opponent] = combined.execute(seed, mixed, paths, f"combined-components-{opponent}",
                                                     ("--meta-action-table", f"--meta-order-plan={schedule}"), opponent)
        tables[f"{opponent}-plan"] = {"table": schedule.name, "sha256": transfer.digest(schedule)}
        assert output.keys() == {(*key, a) for key, choices in requested.items() for a in choices}
        for (arena, side, a), result in output.items():
            assert result["features"] == features[arena, side, a]["features"]
            if a == BASELINE:
                assert int(result["win"]) == initial[arena, side]["terminal"][opponent][str(a)]
        for case in cases:
            key = case["arena"], case["side"]
            case["labels"].update({a: int(output[(*key, a)]["win"]) for a in needed[key]})
    checked = []
    for case in findings:
        y = case.pop("labels")
        base, move, aim, both = [y[a] for a in COMPONENTS[case["hybrid"]]]
        checked.append(dict(case, base=base, route=move, salvo=aim, combined=both,
                            stronger_than_components=both > max(base, move, aim),
                            interaction_points=(both - move - aim + base) / 2))
    print(f"Completed {seed} mixed={mixed} witnesses={len(checked)}", flush=True)
    return dict(seed=seed, mixed=mixed, cases=checked, tables=tables)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen component inputs differ from the request")
    paths = combined.create_controls()
    data = json.loads(SOURCE.read_bytes())
    with ThreadPoolExecutor(max_workers=2) as pool:
        result = list(pool.map(lambda job: run(job, paths), data["jobs"]))
    cases = [r for job in result for r in job["cases"]]
    counts = {opponent: dict(witnesses=sum(r["opponent"] == opponent for r in cases),
                             stricter=sum(r["opponent"] == opponent and r["stronger_than_components"] for r in cases))
              for opponent in sparse.OPPONENTS}
    out = dict(assets=frozen, counts=counts, jobs=result)
    Path(OUTPUT).write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": sum(v["stricter"] for v in counts.values()), "counts": counts}))


if __name__ == "__main__":
    main()
