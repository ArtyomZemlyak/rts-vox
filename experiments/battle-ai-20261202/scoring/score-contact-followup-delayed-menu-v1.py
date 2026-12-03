"""Measure the value of target and route orders after the frozen 120-tick delay."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
delayed = import_module("score-contact-followup-timing-transfer-v1")
expanded = import_module("score-contact-followup-menu-expansion-v1")
interactions = import_module("score-contact-order-interactions-v1")
timing, long, phases, BASE = delayed.timing, delayed.long, delayed.phases, delayed.BASE
audit = timing.audit
SOURCE = long.LAB / "runs/rts-vox-followup-timing-transfer-v1/nodes/node_0" / delayed.OUTPUT
WORKER = timing.plan.replay.WORKER
ASSETS = {**delayed.ASSETS, "scorer": Path(__file__).resolve(), "delayed_index": SOURCE, "worker": WORKER,
          "transfer_reader": Path(delayed.__file__).resolve(), "interaction_reader": Path(interactions.__file__).resolve(),
          "expanded_reader": Path(expanded.__file__).resolve(), "prior": expanded.PRIOR}
OUTPUT = "contact-followup-delayed-menu-index.json"
GROUPS = {"target": (0,), "route": (1,), "target-route": (2,), "two-routes": (4,)}
MODES = ("fixed-3", *GROUPS, "same-budget-oracle")


def cases():
    rows = json.loads(SOURCE.read_bytes())["cases"]
    families = sorted({row["family"] for row in rows})
    first = {}
    for row in sorted(rows, key=lambda r: r["seed"]):
        family, deployment = row["family"], row["deployment"]
        mixed = (families.index(family) + (deployment == "approach")) % 2 == 1
        if row["mixed"] == mixed:
            first.setdefault((family, deployment), row["seed"])
    assert len(first) == 10 and len(set(first.values())) == 10
    result = [row for row in rows if row["seed"] in first.values()]
    assert len(result) == 20
    return result


def replay(case, path):
    family, seed, deployment, mixed, opponent = (case[k] for k in phases.KEYS)
    starts = {s["side"]: s["first_action"] for s in case["states"]}
    orders = ":".join(",".join(map(str, starts[side])) for side in phases.SIDES)
    args = [str(WORKER), "--probe-adaptive-contact", str(phases.ASSETS["stock"]), str(path),
            str(seed), "1", deployment, "--family", family, "--expanded-menu",
            f"--followup-after-order={timing.LATE}", f"--followup-first-orders={orders}", "--followup-after-continue",
            "--followup-checkpoints=160,320"]
    if mixed:
        args.append("--mixed-armies")
    if opponent == "v18":
        args.append("--self-play")
    stdout, elapsed = phases.current.contact.run_worker(args, path.stem, threads=2)
    rows = phases.horizons.load_table(path)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, rows.values()))}"
    return rows, elapsed


def evaluate(case, prior):
    archive, = case["tables"]
    old = long.read_verified(SOURCE.parent / archive, case["tables"][archive])
    path = Path(f"delayed-menu-{case['seed']}-{case['opponent']}.tsv")
    labels, cpu = replay(case, path)
    states, contrasts = [], []
    for recorded in case["states"]:
        side = recorded["side"]
        rows = labels[side]
        for action, old_row in old[side].items():
            assert rows[action] == old_row, (case["seed"], side, action)
        fixed = sorted(set(old[side]) - {BASE})
        root, routes = timing.plan.ridge.decode(rows)
        original = timing.plan.ridge.choose(root, routes, fixed)
        assert original[0] == tuple(recorded["actions"][2]) and int(rows[original[0]]["win"]) == recorded["outcomes"][2]
        assert original[1] == recorded["work"][2]
        remaining = set(rows) - {BASE, *fixed}
        static = {a: expanded.static_features(r) for a, r in rows.items() if a[0] in (0, 1, 2)}
        swaps = {a: timing.plan.ridge.choose(root, routes, [*fixed[:2], a])
                 for a in sorted(remaining)} if len(fixed) == 3 else {}
        choices = [original]
        for kinds in GROUPS.values():
            alternative = min((a for a in swaps if a[0] in kinds),
                              key=lambda a: (-expanded.prior_score(a, static, prior), a), default=None)
            choices.append(swaps.get(alternative, original))
        oracle = max((original, *swaps.values()), key=lambda c: (int(rows[c[0]]["win"]), c[0] == original[0]))
        choices.append(oracle)
        states.append(dict(side=side, outcomes=[int(rows[a]["win"]) for a, _, _ in choices],
                           actions=[a for a, _, _ in choices], work=[w for _, w, _ in choices]))
        contrasts.append(interactions.measure("delay-120", case, side, {a: int(r["win"]) for a, r in rows.items()}))
    print(f"Completed {path.stem} rows={sum(map(len, labels.values()))} CPU={cpu:.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, contrasts=contrasts, table=path.name,
                sha256=long.paired.digest(path), prior_sha256=case["tables"][archive], cpu_seconds=cpu)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen delayed menu inputs differ from the request")
    selected = cases()
    prior = list(map(int, expanded.PRIOR.read_text(encoding="ascii").strip().split(",")))
    with ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(lambda case: evaluate(case, prior), selected))
    audit.normalize(results, MODES)
    states = [row for case in results for row in case["states"]]
    points = {k: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, k in enumerate(MODES)}
    work = {k: sum(sum(row["work"][i][:3]) for row in states) for i, k in enumerate(MODES)}
    comparisons = {mode: audit.compare(results, mode, MODES[0], MODES) for mode in GROUPS}
    audit.adjust_holm(comparisons)
    contrast = interactions.report([row for case in results for row in case["contrasts"]])
    result = dict(assets=frozen, modes=MODES, points=points, work=work,
                  comparisons=comparisons, interactions=contrast, cases=results)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": points["same-budget-oracle"] - points["fixed-3"], "points": points, "work": work}))


if __name__ == "__main__":
    main()
