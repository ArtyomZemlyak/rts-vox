"""Record forecast telemetry on fixed RTS orders for a matched train/test comparison."""

import csv
import json
import os
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-extended-transfer-v1")
paired, forecast, contact = transfer.paired, transfer.forecast, transfer.contact
RIDGE_LABELS = transfer.ASSETS["ridge"]
TRANSFER_LABELS = contact.LAB / "runs/rts-vox-contact-extended-transfer-v1/nodes/node_0/contact-extended-transfer-index.json"
WORKER = contact.LAB / "scoring/train_battle_contact_telemetry_v1.exe"
ASSETS = {**transfer.ASSETS, "worker": WORKER, "scout-worker": transfer.ASSETS["worker"], "scorer": Path(__file__).resolve(),
          "transfer-scorer": Path(transfer.__file__).resolve(), "transfer-labels": TRANSFER_LABELS}
OUTPUT = "contact-telemetry-corpus-index.json"
CHECKPOINTS = (40, 80, 160, 320, 4294967295)
SIDES = transfer.SIDES
FIELDS = ("family", "seed", "deployment", "mixed", "opponent")


def fresh_scopes():
    families = contact.FAMILIES
    for roster in range(2):
        for distance, deployment in enumerate(("close", "approach")):
            for i, family in enumerate(families):
                seed = 20264241 + len(families) * (2 * roster + distance) + i
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, roster == 1, opponent


def training_jobs():
    manifest = json.loads(TRANSFER_LABELS.read_bytes())
    for case in manifest["cases"]:
        old_path, digest = next((name, sha) for name, sha in case["tables"].items() if not name.endswith("-screen.tsv"))
        raw = TRANSFER_LABELS.parent / old_path
        assert paired.digest(raw) == digest
        plans = {row["side"]: {name: list(map(tuple, values["orders"])) for name, values in row["slates"].items()}
                 for row in case["states"]}
        yield tuple(case[field] for field in FIELDS), plans, raw

    cases = json.loads(RIDGE_LABELS.read_bytes())["cases"]
    chosen = set()
    for i, family in enumerate(contact.FAMILIES):
        deployment = ("close", "approach")[i % 2]
        chosen.add(min(case["seed"] for case in cases if case["family"] == family and case["deployment"] == deployment))
    chosen.add(min(case["seed"] for case in cases if case["family"] == "ridge" and case["deployment"] == "approach"))
    assert len(chosen) == 6
    for case in cases:
        if case["seed"] in chosen:
            raw = RIDGE_LABELS.parent / case["table"]
            assert paired.digest(raw) == case["sha256"]
            yield tuple(case[field] for field in FIELDS), None, raw


def read(path, scope, *, telemetry):
    family, seed, deployment, _, opponent = scope
    prefix = "approach" if deployment == "approach" else "generated"
    expected = f"{prefix}_{family}_{seed}_00"
    data = {side: {} for side in SIDES}
    ticks = {}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            side = row["side"]
            action = tuple(json.loads(row["action"]))
            tick = int(row["tick"])
            assert row["arena"] == expected and side in data and len(action) == 3 and action not in data[side]
            assert ticks.setdefault(side, tick) == tick
            features = forecast.interactions.expand(json.loads(row["features"]) + json.loads(row["context"]))
            trace = json.loads(row["trajectory"])
            outcome = int(row["win"])
            assert outcome in (-1, 0, 1) and trace[-1][0] == outcome
            assert all(len(frame) == 8 for frame in trace)
            exchange = json.loads(row["exchange"]) if telemetry else []
            maneuver = json.loads(row["maneuver"]) if telemetry else []
            if telemetry:
                assert len(trace) == len(exchange) == len(maneuver) == len(CHECKPOINTS)
                for frames, width in ((exchange, 12), (maneuver, 16)):
                    assert all(len(frame) == width and all(type(value) is int and value >= 0 for value in frame)
                               for frame in frames)
            data[side][action] = features, (outcome + 1) / 2, trace, exchange, maneuver
    assert all(paired.BASE in rows for rows in data.values())
    return data, ticks


def scout(scope, prefix):
    path = Path(f"{prefix}-scout.tsv")
    data, ticks, cpu = transfer.read(path, scope, ("--preview-checkpoints=1",))
    return data, ticks, cpu, {path.name: paired.digest(path)}


def choose(scope, observed, prior, ridge, expanded):
    return {side: transfer.shortlist(scope, side, {a: row[:3] for a, row in observed[side].items()},
                                    prior, ridge, expanded) for side in SIDES}


def evaluate(job, prior, ridge, expanded):
    scope, old_plans, old_path = job
    family, seed, deployment, mixed, opponent = scope
    name = f"maneuver-{family}-{seed}-{opponent}"
    if old_path is None:
        observed, ticks, scout_cpu, source = scout(scope, name)
    else:
        observed, ticks = read(old_path, scope, telemetry=False)
        scout_cpu, source = 0, {}
    plans = old_plans if old_plans is not None else choose(scope, observed, prior, ridge, expanded)
    requested = {side: sorted({a for orders in plans[side].values() for a in orders}) for side in SIDES}
    specification = ":".join(";".join(",".join(map(str, order)) for order in requested[side]) for side in SIDES)
    path = Path(f"{name}.tsv")
    offsets = ",".join(map(str, CHECKPOINTS))
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--label-paired-moves", "--contact-context",
               f"--label-contact-orders={specification}", f"--preview-checkpoints={offsets}",
               "--preview-exchange", "--preview-maneuver"]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, label_cpu = contact.run_worker(command, name, threads=2)
    measured, actual_ticks = read(path, scope, telemetry=True)
    assert ticks == actual_ticks
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, measured.values()))}"
    for side, data in measured.items():
        assert data.keys() == {paired.BASE, *requested[side]}
        for action, (features, points, trace, _, _) in data.items():
            earlier = observed[side][action]
            assert features == earlier[0]
            if old_path is not None:
                assert points == earlier[1] and trace == [*earlier[2][:4], earlier[2][-1]], (scope, side, action)
    return dict(zip(FIELDS, scope, strict=True), ticks=ticks, slates=plans, table=path.name,
                sha256=paired.digest(path), scout_tables=source,
                cpu_seconds={"scout": scout_cpu, "label": label_cpu})


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    if request["assets"] != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen forecast telemetry assets differ from the request")
    training = list(training_jobs())
    fresh = list(fresh_scopes())
    assert len(training) == 36 and len(fresh) == 40
    assert {job[0][1] for job in training}.isdisjoint(scope[1] for scope in fresh)
    role = request["role"]
    if role == "history":
        jobs, workers = training, 3
    elif role == "fresh":
        jobs, workers = [(scope, None, None) for scope in fresh], 2
    else:
        raise ValueError(f"Unknown telemetry corpus role {role}")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    ridge = json.loads(ASSETS["ridge-fit"].read_bytes())["weights"]["ridge-slate"]
    expanded = json.loads(ASSETS["pair-fit"].read_bytes())["weights"]["expanded-refit"]
    cases = []
    with ThreadPoolExecutor(max_workers=workers) as pool:
        for case in pool.map(lambda job: evaluate(job, prior, ridge, expanded), jobs):
            cases.append(case)
            print(f"Completed {case['table']} cpu_seconds={sum(case['cpu_seconds'].values()):.2f}", flush=True)
    record = dict(assets=request["assets"], cohort=role, states=len(cases) * 2, checkpoints=CHECKPOINTS,
                  cpu_seconds={key: sum(case["cpu_seconds"][key] for case in cases) for key in ("scout", "label")},
                  cases=cases)
    Path(OUTPUT).write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({key: record[key] for key in ("cohort", "states", "cpu_seconds")}), flush=True)


if __name__ == "__main__":
    main()
