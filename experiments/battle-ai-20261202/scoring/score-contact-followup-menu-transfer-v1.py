"""Transfer frozen third-slot policies while reusing verified long forecasts."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
fit = import_module("score-contact-followup-menu-fit-v1")
expanded, long, audit, BASE = fit.expanded, fit.long, fit.audit, fit.BASE
swaps, phases, LAB = expanded.swaps, expanded.phases, expanded.LAB
SOURCE = swaps.SOURCE
REFERENCE = swaps.REFERENCE
FITTED = LAB / "runs/rts-vox-followup-menu-fit-v1/nodes/node_0" / fit.OUTPUT
EARLIER = LAB / "runs/rts-vox-followup-menu-xfer-v1/nodes/node_0/contact-followup-menu-transfer-index.json"
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "reference": REFERENCE, "fitted": FITTED,
          "selection": fit.ASSETS["scorer"], "menu": expanded.ASSETS["scorer"], "reader": swaps.ASSETS["scorer"],
          "training": fit.SOURCE, "prior": expanded.PRIOR, "worker": expanded.WORKER, "stock": phases.ASSETS["stock"],
          "earlier": EARLIER}
OUTPUT = "contact-followup-menu-transfer-index.json"
MODES = ("fixed-160-2", "swap-pair", "learned-net", "learned-risk")


def evaluate(job, bank, prior):
    case, reference, cached = job
    old = swaps.load_existing(case, reference)
    needed = {}
    fixed, selected = {}, {}
    for side in phases.SIDES:
        scout = old["scout"][side]
        preview = old["preview"][side]
        assert set(preview) == long.select(old["scout"])[side]
        assert all(row[field] == scout[key][field] for key, row in preview.items() for field in phases.IDENTITY)
        fixed[side] = sorted(set(preview) - {BASE})
        proposed = expanded.propose(scout, fixed[side], prior)
        vectors = fit.vectors(scout, fixed[side], proposed, prior) if proposed else {}
        features = {name: vectors[action] for name, action in proposed.items()}
        groups = [fit.select(features, bank, risk) for risk in (False, True)]
        selected[side] = [proposed.get("pair"), *(proposed[name] if name is not None else None for name in groups)]
        needed[side] = {key for key in selected[side] if key is not None}
    for name, digest in cached["new_tables"].items():
        rows = long.read_verified(EARLIER.parent / name, digest)
        if name.startswith("transfer-preview-"):
            for side in phases.SIDES:
                assert rows[side][BASE] == old["preview"][side][BASE]
                assert all(row[field] == old["scout"][side][key][field]
                           for key, row in rows[side].items() for field in phases.IDENTITY)
                old["preview"][side].update(rows[side])
        elif name.startswith("transfer-label-"):
            for side in phases.SIDES:
                assert rows[side][BASE] == old["label"][side][BASE]
                for key, row in rows[side].items():
                    expanded.verify_extension(old["preview"][side][key], row)
                old["label"][side].update(rows[side])
        else:
            raise ValueError(f"Unknown cached table kind for {name}")
    needed = {side: keys - set(old["preview"][side]) for side, keys in needed.items()}
    tags = {}
    preview_cpu, label_cpu = 0.0, 0.0
    first = {side: json.loads(old["label"][side][BASE]["first_action"]) for side in phases.SIDES}
    if any(needed.values()):
        raw = Path(f"transfer-preview-{case['family']}-{case['seed']}-{case['opponent']}.tsv")
        flags = (phases.order_flag(needed), "--followup-phases-only", "--followup-checkpoints=160,320")
        rows, preview_cpu = phases.run(case, raw, first, flags, True, worker=expanded.WORKER)
        for side in phases.SIDES:
            assert set(rows[side]) == needed[side] | {BASE}
            assert rows[side][BASE] == old["preview"][side][BASE]
            assert all(row[field] == old["scout"][side][key][field]
                       for key, row in rows[side].items() for field in phases.IDENTITY)
            old["preview"][side].update(rows[side])
        tags[raw.name] = long.paired.digest(raw)
    trials = {}
    missing = {}
    for side in phases.SIDES:
        preview = old["preview"][side]
        slates = [fixed[side] if key is None else [*fixed[side][:2], key] for key in (None, *selected[side])]
        trials[side] = [expanded.choose_slate(preview, slate) for slate in slates]
        missing[side] = {action for action, _, _ in trials[side]} - set(old["label"][side])
    if any(missing.values()):
        raw = Path(f"transfer-label-{case['family']}-{case['seed']}-{case['opponent']}.tsv")
        rows, label_cpu = phases.run(case, raw, first, (phases.order_flag(missing),), True, worker=expanded.WORKER)
        for side in phases.SIDES:
            assert set(rows[side]) == missing[side] | {BASE}
            assert rows[side][BASE] == old["label"][side][BASE]
            for key, row in rows[side].items():
                expanded.verify_extension(old["preview"][side][key], row)
            old["label"][side].update(rows[side])
        tags[raw.name] = long.paired.digest(raw)
    states = []
    for reference_row in reference["states"]:
        side = reference_row["side"]
        before = reference_row["work"][swaps.previous.MODES.index("continue")]
        actions = [action for action, _, _ in trials[side]]
        wdl = [int(old["label"][side][key]["win"]) for key in actions]
        work = [[x + y for x, y in zip(before, cost, strict=True)] for _, cost, _ in trials[side]]
        i = swaps.previous.MODES.index("fixed-160-2")
        assert actions[0] == tuple(reference_row["actions"][i]) and wdl[0] == reference_row["outcomes"][i]
        assert work[0] == reference_row["work"][i]
        states.append(dict(side=side, actions=actions, outcomes=wdl, work=work, selected=selected[side]))
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, new_tables=tags, preview_cpu=preview_cpu,
                label_cpu=label_cpu, preview_orders=sum(map(len, needed.values())), new_branches=sum(map(len, missing.values())))


def summarize(cases):
    rows = [r for case in cases for r in case["states"]]
    points = {name: mean((r["outcomes"][i] + 1) / 2 for r in rows) for i, name in enumerate(MODES)}
    work = {name: sum(sum(r["work"][i][:3]) for r in rows) for i, name in enumerate(MODES)}
    comparisons = {name: audit.compare(cases, name, MODES[0], MODES) for name in MODES[1:]}
    audit.adjust_holm(comparisons)
    return dict(points=points, ticks=work, games=len(rows), comparisons=comparisons,
                activated={name: sum(r["selected"][i] is not None for r in rows) for i, name in enumerate(MODES[1:])})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen expanded-menu transfer inputs differ from the request")
    source = json.loads(SOURCE.read_bytes())
    reference = json.loads(REFERENCE.read_bytes())
    earlier = json.loads(EARLIER.read_bytes())
    trained = json.loads(FITTED.read_bytes())
    train_starts = {row["seed"] for row in json.loads(fit.SOURCE.read_bytes())["cases"]}
    assert not train_starts.intersection(c["seed"] for c in source["cases"])
    assert trained["threshold"] == fit.THRESHOLD and trained["harm_cost"] == fit.HARM_COST
    previous = {long.paired.case_key(c): c for c in reference["cases"]}
    cached = {long.paired.case_key(c): c for c in earlier["cases"]}
    jobs = [(c, previous.pop(long.paired.case_key(c)), cached.pop(long.paired.case_key(c))) for c in source["cases"]]
    assert len(jobs) == 40 and not previous and not cached
    prior = list(map(int, expanded.PRIOR.read_text(encoding="ascii").strip().split(",")))
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda job: evaluate(job, trained["weights"], prior), jobs))
    audit.normalize(cases, MODES)
    overall = summarize(cases)
    strata = {name: summarize(group) for name, group in audit.grouped(cases, ("family",)).items()}
    extra = {field: sum(c[field] for c in cases) for field in ("preview_cpu", "label_cpu", "preview_orders", "new_branches")}
    result = dict(assets=frozen, modes=MODES, overall=overall, family=strata, cases=cases, **extra)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["learned-risk"], "points": overall["points"],
                      "activated": overall["activated"], **extra}), flush=True)


if __name__ == "__main__":
    main()
