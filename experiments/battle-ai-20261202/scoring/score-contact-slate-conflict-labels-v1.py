"""Replay RTS shortlist disagreements and a disjoint sample of new map starts."""

import json
import os
import sys
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

sys.path.insert(0, str(Path(__file__).resolve().parent))
coverage = import_module("score-contact-slate-coverage-v1")
corpus = import_module("score-contact-paired-move-corpus-v1")
slate, swap, forecast, paired = coverage.slate, coverage.swap, coverage.forecast, coverage.paired
contact = corpus.contact
RUNS = contact.LAB / "runs"
SOURCES = {
    "first": RUNS / "rts-vox-slate-native-v1/nodes/node_0/contact-slate-transfer-index.json",
    "second": RUNS / "rts-vox-slate-replication-v1/nodes/node_0/contact-slate-replication-index.json",
    "third": RUNS / "rts-vox-contact-slate-anchor-transfer-v1/nodes/node_0/contact-slate-anchor-transfer-index.json",
    "ridge-extra": RUNS / "rts-vox-contact-slate-anchor-transfer-v1/nodes/node_0/contact-slate-anchor-ridge-index.json",
}
ASSETS = {**corpus.ASSETS, "scorer": Path(__file__).resolve(), "corpus": Path(corpus.__file__).resolve(),
          "coverage": Path(coverage.__file__).resolve(), "slate": Path(slate.__file__).resolve(),
          "prior": slate.ASSETS["prior"], "fit": coverage.ASSETS["previous_fit"], **SOURCES}
OUTPUT = "contact-slate-conflict-index.json"
CONTROLS = ("control", "fixed-three", "ordinary-three", "ridge-slate")


def source_jobs():
    starts = defaultdict(list)
    for source, path in SOURCES.items():
        report = json.loads(path.read_bytes())
        modes = tuple(report["policies"])
        assert modes[:4] == CONTROLS
        index = modes.index("anchored-slate") if "anchored-slate" in modes else None
        for case in report["cases"]:
            key = case["family"], case["deployment"], case["seed"]
            fixed_missing = free_displaced = conflicts = 0
            for row in case["states"]:
                _, fixed, ordinary, free = row["outcomes"][:4]
                fixed_key = row["actions"][1]
                free_key = row["actions"][3]
                fixed_missing += fixed > free and fixed_key not in row["slates"][3]
                free_displaced += (index is not None and free > row["outcomes"][index]
                                   and free_key not in row["slates"][index])
                conflicts += max(fixed, ordinary, free) - min(fixed, ordinary, free)
            starts[key].append((source, case, (fixed_missing, free_displaced, conflicts)))
    families = defaultdict(list)
    for (family, deployment, seed), jobs in starts.items():
        assert {case["opponent"] for _, case, _ in jobs} == set(contact.OPPONENTS) and len(jobs) == 2
        missed, displaced, conflicts = (sum(x) for x in zip(*(row for _, _, row in jobs), strict=True))
        priority = (missed + displaced, min(missed, displaced), conflicts, -seed)
        families[family, deployment].append((priority, jobs))
    for group in sorted(families):
        _, selected = max(families[group], key=lambda option: option[0])
        for source, case, _ in selected:
            yield "diagnostic", source, case


def fresh_jobs():
    for distance, deployment in enumerate(("close", "approach")):
        for i, family in enumerate(contact.FAMILIES):
            seed = 20264021 + 5 * distance + i
            for opponent in contact.OPPONENTS:
                yield "fresh", None, dict(family=family, seed=seed, deployment=deployment,
                                          mixed=(i + distance) % 2 == 0, opponent=opponent)


def rank_model(example, weights, fallback):
    alternatives = example["alternatives"]
    if not alternatives:
        return fallback
    score, orders = min((-sum(x * w for x, w in zip(row[0], weights, strict=True)), orders)
                        for orders, row in alternatives.items())
    return orders if score < 0 else fallback


def audit_state(battle, prior, weights, old):
    key = paired.BASE
    fixed = forecast.cascade.fixed_rank(battle.ordinary, slate.LIMIT)
    ordinary = forecast.cascade.ml_rank(battle.ordinary, prior, slate.LIMIT)
    example = slate.build_example(battle, prior)
    model = rank_model(example, weights[0], tuple(sorted(ordinary)))
    orders = ((), fixed, ordinary, model)
    actions = [forecast.select_action(candidate, battle.short, battle.long) or key for candidate in orders]
    if old is not None:
        assert actions == [tuple(a) for a in old["actions"][:4]], (battle.seed, battle.side, old, actions)
        assert [(battle.points[a] * 2 - 1) for a in actions] == old["outcomes"][:4]
        assert set(model) == {tuple(a) for a in old["slates"][3]}, (battle.seed, battle.side, old, model)
    report = coverage.audit(battle, prior, weights)
    pool = set(ordinary)
    for candidate in example["alternatives"]:
        pool.update(candidate)
    # A perfect final selector can always keep the running order.
    pool_terminal = max(battle.points[a] for a in pool | {key})
    model_terminal = max(battle.points[a] for a in (*model, key))
    assert report["terminal"] >= pool_terminal >= model_terminal >= battle.points[actions[3]]
    oracle_metrics = dict(menu_loss=report["terminal"] - pool_terminal,
                          shortlist_loss=pool_terminal - model_terminal,
                          forecast_loss=model_terminal - battle.points[actions[3]])
    return dict(**report, **oracle_metrics, orders=orders, actions=actions,
                better_orders=[a for a in sorted(battle.points) if battle.points[a] > battle.points[actions[3]]])


def evaluate(job, prior, weights):
    cohort, source, reference = job
    family, seed, deployment, opponent = paired.case_key(reference)
    result = corpus.pairs.evaluate(family, seed, reference["mixed"], deployment=deployment, opponent=opponent)
    old = {row["side"]: row for row in reference.get("states", [])}
    for row in result["states"]:
        if old:
            ref = old[row["side"]]
            assert (row["tick"], row["baseline"]) == (ref["tick"], ref["outcomes"][0])
    observations = paired.read_table(Path(result["table"]), result)
    audited = []
    for side, orders in observations.items():
        recorded = swap.Battle(cohort, family, seed, deployment, opponent, side,
                               {a: (row.features,) for a, row in orders.items() if a[0] in range(3)},
                               tuple(sorted(a for a in orders if a[0] == 4)),
                               {a: (row.outcome + 1) / 2 for a, row in orders.items()},
                               {a: row.trajectory[:3] for a, row in orders.items()},
                               {a: row.trajectory[3:4] for a, row in orders.items()})
        audited.append(audit_state(recorded, prior, weights, old.get(side)))
    record = dict(result, cohort=cohort, comparison_source=source, disagreements=audited)
    Path(f"conflict-{family}-{seed}-{opponent}.json").write_text(json.dumps(record, indent=2), encoding="utf-8")
    return record


def summarize(rows):
    return dict(**coverage.summarize(rows),
                regrets={name: mean(row[name] for row in rows)
                         for name in ("menu_loss", "shortlist_loss", "forecast_loss")})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen conflict replay assets differ from the request")
    previous = json.loads(ASSETS["fit"].read_bytes())
    weights = tuple(previous["weights"][model] for model in slate.MODELS)
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    diagnostic, fresh = list(source_jobs()), list(fresh_jobs())
    assert len(diagnostic) == len(fresh) == 20
    assert {job[2]["seed"] for job in diagnostic}.isdisjoint(job[2]["seed"] for job in fresh)
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda job: evaluate(job, prior, weights), (*diagnostic, *fresh)))
    reports = {}
    for cohort in ("diagnostic", "fresh"):
        partition = [case for case in cases if case["cohort"] == cohort]
        rows = [row for case in partition for row in case["disagreements"]]
        reports[cohort] = dict(summary=summarize(rows), cpu_seconds=sum(case["cpu_seconds"] for case in partition),
                               family={family: summarize([row for row in rows if row["family"] == family])
                                       for family in contact.FAMILIES})
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, checkpoints=paired.CHECKPOINTS,
                                           decision_stage="first-sight", states=2 * len(cases),
                                           reports=reports, cases=cases), indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"fresh_shortlist_loss": reports["fresh"]["summary"]["regrets"]["shortlist_loss"],
                      "summary": {name: report["summary"] for name, report in reports.items()}}), flush=True)


if __name__ == "__main__":
    main()
