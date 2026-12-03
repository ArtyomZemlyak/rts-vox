"""Replay every legal second order on a separate set of Ridge starts."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from itertools import combinations
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
expanded = import_module("score-contact-followup-menu-expansion-v1")
extension, phases, long, progressive = expanded.extension, expanded.phases, expanded.long, expanded.progressive
BASE, LAB = long.BASE, long.LAB
SOURCE = LAB / "runs/rts-vox-long-confirm-xfer-v1/nodes/node_0/contact-long-confirm-transfer-index.json"
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "worker": expanded.WORKER,
          "stock": phases.ASSETS["stock"], "reader": long.ASSETS["scorer"],
          "selection": Path(progressive.__file__).resolve(), "gate": Path(extension.__file__).resolve()}
OUTPUT = "contact-followup-ridge-menu-index.json"


def cases():
    source = json.loads(SOURCE.read_bytes())
    rows = [c for c in source["cases"] if 20264521 <= c["seed"] <= 20264528]
    assert len(rows) == 16 and {c["family"] for c in rows} == {"ridge"}
    assert len({c["seed"] for c in rows}) == 8
    for seed in range(20264521, 20264529):
        assert {c["opponent"] for c in rows if c["seed"] == seed} == {"rules", "v18"}
    return rows, tuple(source["modes"])


def read_observation(row):
    observed = json.loads(row["preview_trace"])
    if int(row["tick"]) < 0:
        assert not observed and int(row["preview_ticks"]) == 0
        return []
    assert len(observed) == 3 and observed[0][0] == int(row["preview_ticks"])
    assert observed[0][-1] == float(row["preview_score"])
    assert all(len(entry) == 9 and 0 <= entry[0] <= cap
               for entry, cap in zip(observed, long.SAMPLES[1:], strict=True))
    for snapshot in observed:
        if extension.resolved(snapshot) is not None:
            assert snapshot[1] == int(row["win"])
    return [None, *observed]


def decode(table):
    observations = {a: {"trace": read_observation(row)} for a, row in table.items()}
    return observations.pop(BASE), observations


def choose(root, routes, slate):
    assert len(slate) <= 3 and len(set(slate)) == len(slate)
    subset = {action: routes[action] for action in slate}
    return progressive.decide({"root": root, "routes": subset}, 2, 2, (), False)


def slate_options(routes):
    return combinations(sorted(routes), min(3, len(routes)))


def measure(side, labels):
    root, routes = decode(labels)
    points = {action: int(row["win"]) for action, row in labels.items()}
    fixed = sorted(a for a in routes if a[0] == 1)[:3]
    choice, work, finalists = choose(root, routes, fixed)
    slate_oracle = max([points[choice], *(points[choose(root, routes, slate)[0]] for slate in slate_options(routes))])
    return dict(side=side, routes=len(routes), kinds={k: sum(a[0] == k for a in routes) for k in (0, 1, 2, 4)},
                fixed=fixed, action=choice, finalists=finalists, work=work, baseline=points[choice],
                continue_points=points[BASE], fixed_oracle=max(points[a] for a in (BASE, *fixed)),
                slate_oracle=slate_oracle, full_oracle=max(points.values()))


def evaluate(case, fixed_index, first_index):
    raw = SOURCE.parent / case["table"]
    assert long.paired.digest(raw) == case["sha256"]
    with raw.open(newline="", encoding="utf-8") as file:
        prior = {row["side"]: row for row in csv.DictReader(file, delimiter="\t") if int(row["policy"]) == first_index}
    states = {row["side"]: row for row in case["states"]}
    first = {side: states[side]["actions"][first_index] for side in phases.SIDES}
    path = Path(f"ridge-menu-{case['seed']}-{case['opponent']}.tsv")
    labels, cpu = phases.run(case, path, first, ("--followup-checkpoints=160,320",), True, worker=expanded.WORKER)
    rows = []
    for side in phases.SIDES:
        row, expected = labels[side][BASE], prior[side]
        assert (row["first_tick"], row["first_action"], row["win"], row["score"]) == (
            expected["tick"], expected["action"], expected["win"], expected["score"])
        for value in labels[side].values():
            assert all(value[key] == row[key] for key in ("arena", "side", "first_tick", "first_action", "tick"))
        row = measure(side, labels[side])
        row.update(first_work=states[side]["work"][first_index],
                   fixed_first_work=states[side]["work"][fixed_index], fixed_first=states[side]["outcomes"][fixed_index])
        rows.append(row)
    print(f"Completed {path.stem} cpu_seconds={cpu:.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=rows, table=path.name, sha256=long.paired.digest(path), cpu_seconds=cpu)


def summarize(results):
    states = [r for case in results for r in case["states"]]
    fields = ("fixed_first", "continue_points", "baseline", "fixed_oracle", "slate_oracle", "full_oracle")
    return dict(games=len(states), orders=sum(r["routes"] for r in states),
                points={k: mean((r[k] + 1) / 2 for r in states) for k in fields},
                improved_by_slate=sum(r["slate_oracle"] > r["baseline"] for r in states),
                improved_full=sum(r["full_oracle"] > r["slate_oracle"] for r in states),
                cpu_seconds=sum(c["cpu_seconds"] for c in results))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen full Ridge menu inputs differ from the request")
    rows, modes = cases()
    fixed, first = (modes.index(name) for name in ("fixed-three", "ridge-slate"))
    with ThreadPoolExecutor(max_workers=3) as pool:
        evaluated = list(pool.map(lambda c: evaluate(c, fixed, first), rows))
    summary = summarize(evaluated)
    result = dict(assets=frozen, summary=summary, cases=evaluated)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["points"]["slate_oracle"], **summary}), flush=True)


if __name__ == "__main__":
    main()
