"""Label single-order changes after the exact fixed RTS opening."""

import ast
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import csv
from importlib import import_module
import json
import os
from pathlib import Path
import subprocess
import sys
from time import perf_counter

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

sys.path.insert(0, str(Path(__file__).resolve().parent))
formation = import_module("score-meta-opening-formations-v1")
router, sparse, direction, transfer = formation.router, formation.sparse, formation.direction, formation.transfer
LAB = direction.LAB
WORKER = LAB / "scoring/train_battle_meta_contact_trials_v2.exe"
OPPONENTS, COUNT = router.OPPONENTS, direction.STUDY.action_count
OUTPUT = "meta-contact-trials-index.json"
ASSETS = {**formation.ASSETS, "formation_labels": formation.LABELS, "formation_reader": formation.ASSETS["scorer"],
          "scorer": Path(__file__).resolve(), "trial_worker": WORKER,
          "fixed_gate": Path(router.gate.__file__).resolve()}
CONTINUE = (3, 0, 0)
MODES = ("continue", "fixed-80", "fixed-160", "oracle-target", "oracle-move", "oracle")


def sources():
    labels = json.loads(formation.LABELS.read_bytes())
    assert labels["assets"] == {k: transfer.digest(p) for k, p in formation.ASSETS.items()}
    budget = json.loads(router.LABELS.read_bytes())
    assert budget["assets"] == {k: transfer.digest(p) for k, p in router.ASSETS.items()}
    controls = {(row["seed"], row["roster"], *row["key"]): row for job in budget["jobs"] for row in job["rows"]}
    for job in labels["jobs"]:
        for row in job["rows"]:
            control = controls[row["seed"], row["roster"], *row["key"]]
            row["opening"] = control["choices"]["main"]
            arena, side = row["key"]
            other_side = "Enemy" if side == "Allied" else "Allied"
            row["opponent_start_distance"] = controls[row["seed"], row["roster"], arena, other_side]["context"][10]
            assert row["outcomes"][formation.CONTROL] == control["outcomes"]["main"]
            assert row["forecast_ticks"][formation.CONTROL] == control["forecast_ticks"]["main"]
    return [job["rows"] for job in labels["jobs"]]


def execute(rows, paths, plan, opponent, worker):
    seed, roster = rows[0]["seed"], rows[0]["roster"]
    table = Path(f"meta-contact-{seed}-{roster}-{opponent}.tsv")
    command = [str(worker), "--rollout-meta", str(paths["v18"]), str(paths[opponent]), str(table), "-",
               str(seed), "1", "0", str(transfer.STOCK), "--meta-order-actions",
               f"--meta-order-ticks={sparse.corpus.ORDER_TICKS}", "--meta-combined-orders", *direction.STUDY.flags,
               "--meta-action-table", "--meta-contact-trials", "--meta-order-plan-partial", f"--meta-order-plan={plan}"]
    if roster == formation.absolute.ROSTERS[True]:
        command.append("--mixed-armies")
    start = perf_counter()
    with subprocess.Popen(command, env={**os.environ, "RTS_ML_THREADS": "2"}, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as child:
        try:
            stdout, stderr = child.communicate(timeout=900)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate()
            raise
        if child.returncode or stdout.strip() != f"META_CONTACT_TRIALS 20 {COUNT}":
            raise RuntimeError(f"{table.stem}: {child.returncode}: {stdout[-400:]} {stderr[-800:]}")
        cpu = transfer.contact.cpu_time(child)
    with table.open(newline="", encoding="utf-8") as file:
        raw = list(csv.DictReader(file, delimiter="\t"))
    variants = {}
    for row in raw:
        start_key = (row["arena"], row["side"], int(row["opening"]))
        arm = ast.literal_eval(row["arm"])
        cases = variants.setdefault(start_key, {})
        assert tuple(arm) not in cases and arm[0] in (0, 1, 3)
        cases[tuple(arm)] = dict(
            arm=arm, fire=int(row["first_fire"]), tick=int(row["decision"]), win=int(row["win"]),
            features=ast.literal_eval(row["features"]), exchange=ast.literal_eval(row["initial_exchange"]),
            preview=ast.literal_eval(row["preview"]), end_hash=row["end_hash"],
        )
    info = dict(table=table.name, sha256=transfer.digest(table), rows=len(raw), cpu_seconds=cpu,
                wall_seconds=perf_counter() - start)
    return variants, info


def collect(rows, paths, worker=WORKER):
    seed, roster = rows[0]["seed"], rows[0]["roster"]
    requests = {tuple(r["key"]): [r["opening"]] for r in rows}
    plan = sparse.plan(Path(f"meta-contact-{seed}-{roster}-orders.tsv"), requests)
    tables = [dict(table=plan.name, sha256=transfer.digest(plan))]
    results = []
    salvo = {}
    for index, opponent in enumerate(OPPONENTS):
        active = rows
        job_plan = plan
        if opponent == "salvo-or-pressure":
            active = [r for r in rows if r["opponent_start_distance"] >= formation.paired.fresh.PRESSURE_DISTANCE]
            job_plan = sparse.plan(Path(f"meta-contact-{seed}-{roster}-pressure-orders.tsv"),
                                   {tuple(r["key"]): [r["opening"]] for r in active})
            tables.append(dict(table=job_plan.name, sha256=transfer.digest(job_plan)))
        variants = {}
        if active:
            variants, info = execute(active, paths, job_plan, opponent, worker)
            assert variants.keys() == {(*r["key"], r["opening"]) for r in active}
            tables.append(info)
            sample = active[0]
            audit_plan = sparse.plan(Path(f"meta-contact-{seed}-{roster}-{opponent}-audit.tsv"),
                                     {tuple(sample["key"]): [sample["opening"]]})
            flags = ("--meta-combined-orders", *direction.STUDY.flags, "--meta-action-table", "--meta-order-end-hash",
                     "--meta-order-plan-partial", f"--meta-order-plan={audit_plan}")
            exact, info = sparse.execute(seed, roster == formation.absolute.ROSTERS[True], paths,
                                        f"contact-audit-{opponent}", flags, opponent, worker=worker, action_count=COUNT)
            audit_key = (*sample["key"], sample["opening"])
            assert variants[audit_key][CONTINUE]["end_hash"] == exact[audit_key]["end_hash"], audit_key
            tables.extend((dict(table=audit_plan.name, sha256=transfer.digest(audit_plan)), {**info, "exact_control": True}))
        if opponent == "salvo":
            salvo = variants
        for r in rows:
            opening = requests[tuple(r["key"])][0]
            key = (*r["key"], opening)
            cases = variants.get(key, salvo.get(key))
            base = cases[CONTINUE]
            if base["win"] != r["outcomes"][formation.CONTROL][index]:
                raise ValueError(f"Different continuation outcome at {seed}/{roster}/{opponent}/{r['key']}")
            assert -1 <= base["fire"] <= (base["tick"] if base["tick"] != -1 else 2**32)
            assert base["tick"] == -1 or base["tick"] >= sparse.corpus.ORDER_TICKS
            assert len(cases) <= 5 and (base["tick"] != -1 or len(cases) == 1)
            for case in cases.values():
                assert (case["fire"], case["tick"], case["exchange"]) == (base["fire"], base["tick"], base["exchange"])
                assert len(case["preview"]) == (0 if base["tick"] == -1 else 2)
                assert all(1 <= snapshot[0] <= cap for snapshot, cap in zip(case["preview"], (80, 160)))
            results.append(dict(seed=seed, roster=roster, key=r["key"], opponent=opponent, family=r["family"],
                                deployment=r["deployment"], opening=opening, opening_context=r["context"],
                                opening_ticks=r["forecast_ticks"][formation.CONTROL], reused=key not in variants,
                                arms=list(cases.values())))
    cpu = sum(t.get("cpu_seconds", 0) for t in tables)
    print(json.dumps(dict(seed=seed, roster=roster, games=len(results), labels=sum(len(r["arms"]) for r in results),
                          cpu_seconds=cpu)), flush=True)
    return results, tables


def baseline(row):
    return next(arm for arm in row["arms"] if tuple(arm["arm"]) == CONTINUE)


def fixed(row, phase):
    base = baseline(row)
    if not base["preview"]:
        return base
    def trace(arm):
        elapsed, win, own_armed, other_armed, score, _ = arm["preview"][phase]
        return {"trace": [[elapsed, win, 0, 0, own_armed, other_armed, score]]}

    root = trace(base)
    passing = [(arm, trace(arm)) for arm in row["arms"] if arm is not base]
    passing = [(arm, trial) for arm, trial in passing if router.gate.late_gate(root, trial, 0)]
    return max(passing, key=lambda pair: (router.gate.resolved(pair[1]["trace"][0]) == 1,
                                          router.gate.margin(root, pair[1], 0), tuple(-a for a in pair[0]["arm"])),
               default=(base, root))[0]


def assess(rows):
    records, work, differs, counts = [], Counter(), Counter(), Counter()
    for row in rows:
        base = baseline(row)
        counts["with_deadline"] += base["tick"] != -1
        counts["with_replacement"] += len(row["arms"]) > 1
        counts["reused_matches"] += row["reused"]
        counts["labels"] += len(row["arms"])
        if base["tick"] != -1:
            counts["prefix_ticks_at_least"] += (len(row["arms"]) - 1) * base["tick"]
        for label, kind in (("target", 0), ("move", 1)):
            candidates = [arm for arm in row["arms"] if arm["arm"][0] == kind]
            counts[f"with_{label}"] += bool(candidates)
            counts[f"better_{label}"] += any(arm["win"] > base["win"] for arm in candidates)
            counts[f"worse_{label}"] += any(arm["win"] < base["win"] for arm in candidates)
        picks = (base, fixed(row, 0), fixed(row, 1),
                 *(max((arm for arm in row["arms"] if arm["arm"][0] == kind), key=lambda x: x["win"], default=base)
                   for kind in (0, 1)),
                 max(row["arms"], key=lambda arm: (arm["win"], arm is base)))
        outcomes = [pick["win"] if pos not in (3, 4) else max(base["win"], pick["win"]) for pos, pick in enumerate(picks)]
        for mode, pick, outcome in zip(MODES, picks, outcomes, strict=True):
            differs[f"{mode}/better"] += outcome > base["win"]
            differs[f"{mode}/worse"] += outcome < base["win"]
        if len(row["arms"]) > 1:
            for phase, mode in enumerate(MODES[1:3]):
                ticks = sum(arm["preview"][phase][0] for arm in row["arms"])
                assert ticks <= (400, 800)[phase]
                work[mode] += ticks
        records.append({**{field: row[field] for field in ("seed", "family", "roster", "opponent", "deployment")},
                        "states": [dict(outcomes=outcomes)]})
    audit = formation.absolute.audit
    points = formation.absolute.points
    groups = {field: {key: points(group, MODES) for key, group in audit.grouped(records, (field,)).items()}
              for field in ("family", "opponent", "deployment", "roster")}
    comparisons = {mode: audit.paired(records, mode, "continue", MODES) for mode in MODES[1:]}
    return dict(games=len(records), points=points(records, MODES), groups=groups, comparison=comparisons,
                coverage=dict(counts), forecast_ticks=dict(work), differing_matches=dict(differs))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen contact trial inputs differ from the request")
    paths = formation.paired.create_controls(COUNT)
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = list(pool.map(lambda rows: collect(rows, paths), sources()))
    rows = [row for cases, _ in jobs for row in cases]
    tables = [table for _, artifacts in jobs for table in artifacts]
    training = assess([row for row in rows if row["seed"] in direction.TRAIN])
    held = assess([row for row in rows if row["seed"] in direction.HOLDOUT])
    assert training["games"] == held["games"] == 180
    cpu = sum(t.get("cpu_seconds", 0) for t in tables)
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, rows=rows, tables=tables, training=training, held=held,
                                           cpu_seconds=cpu), indent=2) + "\n", encoding="utf-8")
    print(json.dumps(dict(objective=held["points"]["oracle"] - held["points"]["continue"],
                          held=held["points"], coverage=held["coverage"], cpu_seconds=cpu)), flush=True)


if __name__ == "__main__":
    main()
