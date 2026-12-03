"""Replay delayed RTS finalists beyond 320 ticks without changing the offered orders."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
menu = import_module("score-contact-followup-delayed-menu-v1")
sparse = import_module("score-meta-opening-sparse-transfer-v1")
BASE, long, phases, audit = menu.BASE, menu.long, menu.phases, menu.audit
gate = menu.expanded.extension
ridge = menu.timing.plan.ridge
SOURCE = long.LAB / "runs/rts-vox-followup-delayed-menu-v1/nodes/node_0" / menu.OUTPUT
ASSETS = {**menu.ASSETS, "scorer": Path(__file__).resolve(), "worker": sparse.WORKER,
          "menu_reader": Path(menu.__file__).resolve(), "full_menu": SOURCE}
OUTPUT = "contact-followup-delayed-confirm-index.json"
SAMPLES = (40, 80, 160, 320, 480, 640)
MODES = ("fixed-320", "fixed-480", "fixed-640", "near-480", "near-640")


def choose(root, routes, finalists, index):
    passing = [a for a in finalists if gate.late_gate(root, routes[a], index)]
    return min(passing, key=lambda a: (-gate.margin(root, routes[a], index), a), default=BASE)


def selected(case, truth, old):
    decisions = {}
    for side in phases.SIDES:
        root, routes = ridge.decode(truth[side])
        fixed = sorted(set(old[side]) - {BASE})
        incumbent, work, final = ridge.choose(root, routes, fixed)
        near = [a for a in final if incumbent == BASE and gate.resolved(root["trace"][3]) is None
                and gate.resolved(routes[a]["trace"][3]) is None
                and abs(gate.margin(root, routes[a], 3)) < gate.fit.ph.MARGIN]
        extra = ((1, 0, 5),) if (case["seed"], case["opponent"], side) == (20264317, "v18", "Enemy") else ()
        decisions[side] = dict(incumbent=incumbent, work=work, finalists=tuple(final), near=near,
                               recorded={BASE, *final, *extra})
    return decisions


def replay(case, path, decisions, truth):
    family, seed, deployment, mixed, opponent = (case[k] for k in phases.KEYS)
    starts = {s: json.loads(truth[s][BASE]["first_action"]) for s in phases.SIDES}
    encoded = ":".join(",".join(map(str, starts[s])) for s in phases.SIDES)
    requested = phases.order_flag({s: d["recorded"] for s, d in decisions.items()})
    args = [str(sparse.WORKER), "--probe-adaptive-contact", str(phases.ASSETS["stock"]), str(path),
            str(seed), "1", deployment, "--family", family, "--expanded-menu",
            f"--followup-after-order={menu.timing.LATE}", f"--followup-first-orders={encoded}",
            "--followup-after-continue", "--followup-phases-only",
            "--followup-checkpoints=160,320,480,640", requested]
    if mixed:
        args.append("--mixed-armies")
    if opponent == "v18":
        args.append("--self-play")
    stdout, elapsed = phases.current.contact.run_worker(args, path.stem, threads=2)
    rows = phases.horizons.load_table(path)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, rows.values()))}"
    return rows, elapsed


def compare(side, rows, truth, decision):
    assert rows.keys() == decision["recorded"]
    traces, labels = {}, {}
    for a, row in rows.items():
        old = truth[a]
        assert all(row[field] == old[field] for field in phases.IDENTITY)
        trace = json.loads(row["preview_trace"])
        assert trace[1:4] == json.loads(old["preview_trace"])
        assert len(trace) == (len(SAMPLES) if int(old["tick"]) >= 0 else 0)
        labels[a] = int(old["win"])
        assert all(len(entry) == 9 and 0 <= entry[0] <= cap
                   for entry, cap in zip(trace, SAMPLES))
        assert all(gate.resolved(frame) in (None, labels[a]) for frame in trace)
        traces[a] = {"trace": trace}
    root = traces[BASE]
    finalists, near = decision["finalists"], decision["near"]
    incumbent = decision["incumbent"]
    assert choose(root, traces, finalists, 3) == incumbent
    states = [(incumbent, list(decision["work"]))]
    for candidates in (finalists, near):
        for index in (4, 5):
            elapsed = list(decision["work"])
            if candidates:
                elapsed[0] += root["trace"][index][0] - root["trace"][3][0]
                elapsed[2] += sum(traces[a]["trace"][index][0] - traces[a]["trace"][3][0] for a in candidates)
            states.append((choose(root, traces, candidates, index) if candidates else incumbent, elapsed))
    return dict(side=side, actions=[a for a, _ in states], outcomes=[labels[a] for a, _ in states],
                work=[w for _, w in states], near=near,
                margins={str(a): [gate.margin(root, traces[a], i) for i in (3, 4, 5)]
                         for a in traces if a != BASE},
                terminal={str(a): [gate.resolved(frame) for frame in r["trace"][3:]] for a, r in traces.items()})


def run(case, earlier):
    truth = long.read_verified(SOURCE.parent / case["table"], case["sha256"])
    archived, = earlier["tables"]
    old = long.read_verified(menu.SOURCE.parent / archived, earlier["tables"][archived])
    decisions = selected(case, truth, old)
    path = Path(f"delayed-confirm-{case['seed']}-{case['opponent']}.tsv")
    rows, elapsed = replay(case, path, decisions, truth)
    states = [compare(side, rows[side], truth[side], decisions[side]) for side in phases.SIDES]
    print(f"Completed {path.stem} rows={sum(map(len, rows.values()))} CPU={elapsed:.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, table=path.name,
                sha256=long.paired.digest(path), cpu_seconds=elapsed, rows=sum(map(len, rows.values())))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen delayed confirmation inputs differ from the request")
    cases = json.loads(SOURCE.read_bytes())["cases"]
    earlier = {long.paired.case_key(c): c for c in menu.cases()}
    with ThreadPoolExecutor(max_workers=2) as pool:
        result = list(pool.map(lambda c: run(c, earlier[long.paired.case_key(c)]), cases))
    audit.normalize(result, MODES)
    states = [r for case in result for r in case["states"]]
    points = {k: mean((r["outcomes"][i] + 1) / 2 for r in states) for i, k in enumerate(MODES)}
    work = {k: sum(sum(r["work"][i][:3]) for r in states) for i, k in enumerate(MODES)}
    comparisons = {mode: audit.compare(result, mode, MODES[0], MODES) for mode in MODES[1:]}
    audit.adjust_holm(comparisons)
    payload = dict(assets=frozen, modes=MODES, points=points, work=work, comparisons=comparisons, cases=result)
    Path(OUTPUT).write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": points["near-480"] - points["fixed-320"], "points": points, "work": work}))


if __name__ == "__main__":
    main()
