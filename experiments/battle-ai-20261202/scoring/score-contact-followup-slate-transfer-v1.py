"""Verify whole-slate models on held Ridge and broader native second orders."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
fit = import_module("score-contact-followup-slate-fit-v1")
old_transfer = import_module("score-contact-followup-menu-transfer-v1")
ridge, expanded, long, BASE, LAB = fit.ridge, fit.expanded, fit.long, fit.BASE, fit.LAB
phases, audit = ridge.phases, fit.audit
RIDGE = LAB / "runs/rts-vox-followup-ridge-menu-v1/nodes/node_0" / ridge.OUTPUT
FITTED = LAB / "runs/rts-vox-followup-slate-fit-v2/nodes/node_0" / fit.OUTPUT
BROAD = old_transfer.SOURCE
REFERENCE = old_transfer.REFERENCE
PREVIOUS = {
    name: LAB / "runs" / f"rts-vox-followup-menu-xfer-{name}/nodes/node_0" / old_transfer.OUTPUT
    for name in ("v1", "v2")
}
ASSETS = {"scorer": Path(__file__).resolve(), "ridge": RIDGE, "broad": BROAD, "reference": REFERENCE,
          "fitted": FITTED, "fit": fit.ASSETS["scorer"], "training": fit.SOURCE, "prior": expanded.PRIOR,
          "worker": expanded.WORKER, "stock": phases.ASSETS["stock"], "reader": Path(old_transfer.__file__).resolve(),
          **PREVIOUS}
OUTPUT = "contact-followup-slate-transfer-index.json"


def stash(index):
    return {long.paired.case_key(c): c for c in json.loads(index.read_bytes())["cases"]}


def read_cached(old, cached, root):
    for filename, digest in sorted(cached["new_tables"].items(), key=lambda item: not item[0].startswith("transfer-preview-")):
        rows = long.read_verified(root / filename, digest)
        if filename.startswith("transfer-preview-"):
            for side in phases.SIDES:
                assert rows[side][BASE] == old["preview"][side][BASE]
                assert all(row[field] == old["scout"][side][a][field]
                           for a, row in rows[side].items() for field in phases.IDENTITY)
                old["preview"][side].update(rows[side])
        elif filename.startswith("transfer-label-"):
            for side in phases.SIDES:
                assert rows[side][BASE] == old["label"][side][BASE]
                for a, row in rows[side].items():
                    expanded.verify_extension(old["preview"][side][a], row)
                old["label"][side].update(rows[side])
        else:
            raise ValueError(f"Unknown cached table {filename}")


def preferred(menu, pool, fixed, bank, prior):
    features, support, fixed = fit.plan_features(menu, pool, fixed, prior)
    return fit.choices(dict(features=features, support=support, fixed=fixed), bank)


def evaluate_ridge(case, bank, prior):
    rows = long.read_verified(RIDGE.parent / case["table"], case["sha256"])
    states = []
    for origin in case["states"]:
        side = origin["side"]
        menu = rows[side]
        root, routes = ridge.decode(menu)
        outcomes = {key: int(row["win"]) for key, row in menu.items()}
        slates = preferred(menu, routes, origin["fixed"], bank, prior)
        trials = [ridge.choose(root, routes, slate) for slate in slates]
        actions = [key for key, _, _ in trials]
        work = [[a + b for a, b in zip(origin["first_work"], ticks, strict=True)] for _, ticks, _ in trials]
        assert actions[0] == tuple(origin["action"]) and outcomes[actions[0]] == origin["baseline"]
        states.append(dict(side=side, outcomes=[outcomes[key] for key in actions], slates=slates, actions=actions,
                           work=work, oracle=origin["slate_oracle"]))
    return dict(**{k: case[k] for k in phases.KEYS}, states=states)


def evaluate_broad(job, bank, prior):
    case, reference, cached = job
    old = old_transfer.swaps.load_existing(case, reference)
    fixed = long.select(old["scout"])
    for version, cache in cached.items():
        read_cached(old, cache, PREVIOUS[version].parent)
    slates = {}
    needed = {}
    for side in phases.SIDES:
        control = sorted(fixed[side] - {BASE})
        menu = old["scout"][side]
        extras = expanded.propose(menu, control, prior)
        pool = {*control, *extras.values()}
        slates[side] = preferred(menu, pool, control, bank, prior)
        needed[side] = set().union(*slates[side]) - set(old["preview"][side])
    tables = {}
    preview_cpu, label_cpu = 0.0, 0.0
    first = {side: json.loads(old["label"][side][BASE]["first_action"]) for side in phases.SIDES}
    if any(needed.values()):
        raw = Path(f"slate-preview-{case['family']}-{case['seed']}-{case['opponent']}.tsv")
        flags = (phases.order_flag(needed), "--followup-phases-only", "--followup-checkpoints=160,320")
        rows, preview_cpu = phases.run(case, raw, first, flags, True, worker=expanded.WORKER)
        for side in phases.SIDES:
            assert set(rows[side]) == needed[side] | {BASE}
            assert rows[side][BASE] == old["preview"][side][BASE]
            assert all(row[field] == old["scout"][side][a][field]
                       for a, row in rows[side].items() for field in phases.IDENTITY)
            old["preview"][side].update(rows[side])
        tables[raw.name] = long.paired.digest(raw)
    trials = {}
    missing = {}
    for side in phases.SIDES:
        root, routes = fit.snapshots(old["preview"][side])
        trials[side] = [ridge.choose(root, routes, slate) for slate in slates[side]]
        missing[side] = {a for a, _, _ in trials[side]} - set(old["label"][side])
    if any(missing.values()):
        raw = Path(f"slate-label-{case['family']}-{case['seed']}-{case['opponent']}.tsv")
        rows, label_cpu = phases.run(case, raw, first, (phases.order_flag(missing),), True, worker=expanded.WORKER)
        for side in phases.SIDES:
            assert set(rows[side]) == missing[side] | {BASE}
            assert rows[side][BASE] == old["label"][side][BASE]
            for a, row in rows[side].items():
                expanded.verify_extension(old["preview"][side][a], row)
            old["label"][side].update(rows[side])
        tables[raw.name] = long.paired.digest(raw)
    states = []
    for base in reference["states"]:
        side = base["side"]
        order = old_transfer.swaps.previous.MODES
        earlier = base["work"][order.index("continue")]
        actions = [a for a, _, _ in trials[side]]
        work = [[a + b for a, b in zip(earlier, ticks, strict=True)] for _, ticks, _ in trials[side]]
        outcomes = [int(old["label"][side][a]["win"]) for a in actions]
        i = order.index("fixed-160-2")
        assert (actions[0], outcomes[0], work[0]) == (tuple(base["actions"][i]), base["outcomes"][i], base["work"][i])
        states.append(dict(outcomes=outcomes, work=work, actions=actions, side=side, slates=slates[side],
                           oracle=max(outcomes)))
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, tables=tables, preview_cpu=preview_cpu,
                label_cpu=label_cpu, preview_orders=sum(map(len, needed.values())), new_branches=sum(map(len, missing.values())))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen slate-transfer inputs differ from the request")
    ridge_cases = json.loads(RIDGE.read_bytes())["cases"]
    broad = json.loads(BROAD.read_bytes())["cases"]
    train_starts = {r["seed"] for r in json.loads(fit.SOURCE.read_bytes())["cases"]}
    assert len(ridge_cases) == 16 and len(broad) == 40
    assert not train_starts.intersection(c["seed"] for c in (*ridge_cases, *broad))
    assert not {c["seed"] for c in ridge_cases} & {c["seed"] for c in broad}
    ref = stash(REFERENCE)
    cache = {version: stash(index) for version, index in PREVIOUS.items()}
    jobs = [(c, ref.pop(long.paired.case_key(c)), {version: b.pop(long.paired.case_key(c)) for version, b in cache.items()})
            for c in broad]
    assert not ref and not any(cache.values())
    prior = list(map(int, expanded.PRIOR.read_text(encoding="ascii").strip().split(",")))
    training = json.loads(FITTED.read_bytes())
    assert training["threshold"] == fit.THRESHOLD and training["harm_cost"] == fit.HARM_COST
    bank = training["weights"]
    ridge_results = [evaluate_ridge(c, bank, prior) for c in ridge_cases]
    with ThreadPoolExecutor(max_workers=3) as pool:
        broad_results = list(pool.map(lambda job: evaluate_broad(job, bank, prior), jobs))
    groups = {"ridge": ridge_results, "broad": broad_results}
    reports = {key: fit.summarize(c) for key, c in groups.items()}
    family = {key: fit.summarize(group) for key, group in audit.grouped(broad_results, ("family",)).items()}
    for summary in (reports["broad"], *family.values()):
        summary["best_measured_policy"] = summary.pop("oracle")
    extra = {field: sum(c[field] for c in broad_results) for field in ("preview_cpu", "label_cpu", "preview_orders", "new_branches")}
    output = dict(assets=frozen, modes=fit.MODES, reports=reports, broad_families=family, cases=groups, **extra)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["ridge"]["points"]["slate-risk"],
                      "ridge": reports["ridge"]["points"], "broad": reports["broad"]["points"], **extra}), flush=True)


if __name__ == "__main__":
    main()
