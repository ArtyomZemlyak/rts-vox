"""Replay a frozen learned slate and its conventional replacement candidates."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
telemetry = import_module("score-contact-telemetry-corpus-v1")
native = import_module("score-contact-slate-transfer-v1")
paired, forecast, contact = telemetry.paired, telemetry.forecast, telemetry.contact
LAB = contact.LAB
SOURCE = LAB / "runs/rts-vox-slate-replication-v1/nodes/node_0/contact-slate-replication-index.json"
WORKER = LAB / "scoring/train_battle_contact_followup_horizon_v1.exe"
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "source": SOURCE, "stock": contact.MODEL,
          "prior": native.PRIOR, "reader": Path(telemetry.__file__).resolve(),
          "selection": Path(forecast.__file__).resolve()}
OUTPUT = "contact-slate-repair-labels-index.json"
BASE = paired.BASE
SIDES = ("Allied", "Enemy")
CONTROLS = ("control", "fixed-three", "ordinary-three", "ridge-slate")
CHECKPOINTS = telemetry.CHECKPOINTS


def run(path, scope, flags):
    family, seed, deployment, mixed, opponent = scope
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--contact-context", *flags]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, elapsed = contact.run_worker(command, path.stem, threads=2)
    rows, ticks = telemetry.read(path, scope, telemetry=False)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, rows.values()))}"
    return rows, ticks, elapsed


def replay(orders, measured):
    short = {a: measured[a][2][:3] for a in (*orders, BASE)}
    long = {a: measured[a][2][3:4] for a in (*orders, BASE)}
    return forecast.select_action(orders, short, long) or BASE


def replacements(fixed, slate):
    if len(slate) == 3:
        for add in sorted(set(fixed) - set(slate)):
            for drop in slate:
                yield add, drop, tuple(sorted((set(slate) - {drop}) | {add}))


def audit(state, fixed, ordinary, measured):
    frozen = tuple(map(tuple, state["slates"][3]))
    choices = (BASE, *(replay(orders, measured) for orders in (fixed, ordinary, frozen)))
    assert choices == tuple(map(tuple, state["actions"][:4])), (state["side"], choices, state["actions"])
    points = tuple(measured[a][1] for a in choices)
    assert tuple(p * 2 - 1 for p in points) == tuple(state["outcomes"][:4])
    swaps = []
    for add, drop, slate in replacements(fixed, frozen):
        used = replay(slate, measured)
        swaps.append(dict(add=add, drop=drop, action=used, points=measured[used][1]))
    fixed_absent = choices[1] != BASE and choices[1] not in frozen
    return dict(side=state["side"], tick=state["tick"], slates=(fixed, ordinary, frozen), actions=choices, points=points,
                better_fixed_absent=fixed_absent and points[1] > points[3],
                alternatives=swaps, oracle=max([points[3], *(row["points"] for row in swaps)]))


def evaluate(case, prior):
    scope = tuple(case[field] for field in telemetry.FIELDS)
    family, seed, deployment, _, opponent = scope
    name = f"slate-repair-{family}-{seed}-{opponent}"
    probe, raw = Path(f"{name}-scout.tsv"), Path(f"{name}-label.tsv")
    surveyed, ticks, scout_cpu = run(probe, scope, ("--expanded-menu", "--preview-checkpoints=1"))
    ref = {r["side"]: r for r in case["states"]}
    lists = {}
    for side in SIDES:
        ordinary = {a: (row[0],) for a, row in surveyed[side].items() if a[0] in (0, 1, 2)}
        lists[side] = (forecast.cascade.fixed_rank(ordinary, 3), forecast.cascade.ml_rank(ordinary, prior, 3))
    keys = {side: sorted(set(lists[side][0]) | set(lists[side][1]) | set(map(tuple, ref[side]["slates"][3]))) for side in SIDES}
    encoded = ":".join(";".join(",".join(map(str, a)) for a in keys[side]) for side in SIDES)
    offsets = ",".join(map(str, CHECKPOINTS))
    measured, measured_ticks, label_cpu = run(raw, scope, ("--label-paired-moves", f"--preview-checkpoints={offsets}",
                                                          f"--label-contact-orders={encoded}"))
    assert ticks == measured_ticks == {side: ref[side]["tick"] for side in SIDES}
    states = []
    for side in SIDES:
        rows = measured[side]
        assert set(rows) == {BASE, *keys[side]}, (scope, side, set(rows), keys[side])
        assert all(len(entry[2]) == len(CHECKPOINTS) and (entry[2][-1][0] + 1) / 2 == entry[1] for entry in rows.values())
        assert all(rows[a][0] == surveyed[side][a][0] for a in rows if a[0] != 4)
        states.append(audit(ref[side], *lists[side], rows))
    print(f"Completed {name} cpu_seconds={scout_cpu + label_cpu:.2f}", flush=True)
    return {**dict(zip(telemetry.FIELDS, scope, strict=True)), "states": states,
            "tables": {p.name: paired.digest(p) for p in (probe, raw)}, "scout": probe.name, "labels": raw.name,
            "cpu_seconds": {"scout": scout_cpu, "label": label_cpu}}


def summarize(cases):
    states = [r for case in cases for r in case["states"]]
    return dict(games=len(states), points={name: mean(r["points"][i] for r in states) for i, name in enumerate(CONTROLS)},
                missing_winning_fixed=sum(r["better_fixed_absent"] for r in states),
                replaceable=sum(bool(r["alternatives"]) for r in states),
                available_swaps=sum(len(r["alternatives"]) for r in states),
                improving_swaps=sum(s["points"] > r["points"][3] for r in states for s in r["alternatives"]),
                harmful_swaps=sum(s["points"] < r["points"][3] for r in states for s in r["alternatives"]),
                oracle_games=sum(r["oracle"] > r["points"][3] for r in states), oracle=mean(r["oracle"] for r in states))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen selective branch assets differ from the request")
    source = json.loads(SOURCE.read_bytes())
    assert tuple(source["policies"])[:4] == CONTROLS
    assert len(source["cases"]) == 40 and len({c["seed"] for c in source["cases"]}) == 20
    prior = list(map(int, native.PRIOR.read_text(encoding="ascii").strip().split(",")))
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda case: evaluate(case, prior), source["cases"]))
    overall = summarize(cases)
    output = dict(assets=frozen, checkpoints=CHECKPOINTS, overall=overall,
                  family={name: summarize([c for c in cases if c["family"] == name]) for name in contact.FAMILIES},
                  cpu_seconds={name: sum(c["cpu_seconds"][name] for c in cases) for name in ("scout", "label")}, cases=cases)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["oracle"], **overall}), flush=True)


if __name__ == "__main__":
    main()
