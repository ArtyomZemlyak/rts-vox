"""Verify fixed-budget horizon reallocation on unseen RTS Vox starts."""

import csv
import json
import os
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

sys.path.insert(0, str(Path(__file__).resolve().parent))
long = import_module("score-contact-extended-branch-v1")
veto = import_module("score-contact-pair-veto-v1")
pool, paired, contact = long.pool, long.paired, long.contact
forecast, BASE = long.forecast, long.BASE
ASSETS = {**long.ASSETS, "worker": veto.WORKER, "scorer": Path(__file__).resolve(),
          "long-scorer": Path(long.__file__).resolve(), "selective-scorer": Path(veto.__file__).resolve()}
OUTPUT = "contact-extended-transfer-index.json"
SIDES = ("Allied", "Enemy")
SLATES = ("fixed-three", "ridge-slate", "expanded-refit")
POLICIES = ("heuristic", "long_score", "long_learned")
CHECKPOINTS = (40, 80, 160, 320, 400, 480, 4294967295)


def scopes():
    families = (*contact.FAMILIES, "ridge")
    for distance, deployment in enumerate(("close", "approach")):
        for i, family in enumerate(families):
            seed = 20264181 + distance * len(families) + i
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (i + distance) % 2 == 0, opponent


def read(path, scope, flags):
    family, seed, deployment, mixed, opponent = scope
    command = [str(veto.WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--label-paired-moves", "--contact-context", *flags]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, path.stem, threads=2)
    prefix = "approach" if deployment == "approach" else "generated"
    data = {side: {} for side in SIDES}
    ticks = {}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            side = row["side"]
            tick = int(row["tick"])
            order = tuple(json.loads(row["action"]))
            assert row["arena"] == f"{prefix}_{family}_{seed}_00"
            assert ticks.setdefault(side, tick) == tick and order not in data[side]
            assert len(order) == 3 and order[0] in range(5)
            features = forecast.interactions.expand(json.loads(row["features"]) + json.loads(row["context"]))
            points = (int(row["win"]) + 1) / 2
            trace = json.loads(row["trajectory"]) if "trajectory" in row else []
            data[side][order] = features, points, trace
    assert all(BASE in rows for rows in data.values())
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, data.values()))}"
    return data, ticks, cpu


def state(scope, side, data):
    family, seed, deployment, _, opponent = scope
    return pool.swap.Battle("fresh-transfer", family, seed, deployment, opponent, side,
                            {a: (row[0],) for a, row in data.items() if a[0] in range(3)},
                            tuple(sorted(a for a in data if a[0] == 4)),
                            {a: row[1] for a, row in data.items()},
                            {a: row[2][:3] for a, row in data.items()},
                            {a: row[2][3:4] for a, row in data.items()} if len(data[BASE][2]) >= 4 else {})


def shortlist(scope, side, rows, prior, ridge, enlarged):
    # The labels and the elapsed horizon play no role in the score of a candidate triple.
    # Supply the observed one-tick score only to reuse the existing feature construction.
    battle = state(scope, side, rows)
    original, expanded, ordinary, _ = pool.build(battle, prior)
    return {"fixed-three": tuple(forecast.cascade.fixed_rank(battle.ordinary, pool.slate.LIMIT)),
            "ridge-slate": pool.conflict.rank_model(original, ridge, ordinary),
            "expanded-refit": pool.conflict.rank_model(expanded, enlarged, ordinary)}


def evaluate(scope, prior, ridge, enlarged, after_weights):
    family, seed, deployment, mixed, opponent = scope
    name = f"extended-transfer-{family}-{seed}-{opponent}"
    screen_path = Path(f"{name}-screen.tsv")
    observed, ticks, screen_cpu = read(screen_path, scope, ("--preview-checkpoints=1",))
    lists = {side: shortlist(scope, side, observed[side], prior, ridge, enlarged) for side in SIDES}
    requested = {side: sorted({a for orders in lists[side].values() for a in orders}) for side in SIDES}
    specification = ":".join(";".join(",".join(map(str, order)) for order in requested[side]) for side in SIDES)
    label_path = Path(f"{name}.tsv")
    offsets = ",".join(map(str, CHECKPOINTS))
    measured, measured_ticks, label_cpu = read(label_path, scope, (f"--preview-checkpoints={offsets}",
                                                                   f"--label-contact-orders={specification}"))
    assert ticks == measured_ticks
    rows = []
    for side in SIDES:
        data = measured[side]
        assert data.keys() == {BASE, *requested[side]}
        assert all(data[a][0] == observed[side][a][0] for a in data)
        assert all(len(entry[2]) == len(CHECKPOINTS) and (entry[2][-1][0] + 1) / 2 == entry[1] for entry in data.values())
        battle = state(scope, side, data)
        # realloc uses the offsets of the full diagnostic grid, but only reads 160, 320, 400 and 480.
        mapped = {k: ([points[CHECKPOINTS.index(h)] if h in CHECKPOINTS else None for h in long.CHECKPOINTS], None)
                  for k, (_, _, points) in data.items()}
        slates = {}
        for slate_name, orders in lists[side].items():
            choices, eligible, offset, ceiling = long.realloc(battle, orders, mapped, after_weights)
            slates[slate_name] = dict(orders=orders, choices=choices, points={k: battle.points[a] for k, a in choices.items()},
                                      eligible=eligible, horizon=offset, oracle=ceiling)
        rows.append(dict(side=side, tick=ticks[side], slates=slates))
    case = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=rows,
                cpu_seconds={"screen": screen_cpu, "label": label_cpu},
                tables={path.name: paired.digest(path) for path in (screen_path, label_path)})
    Path(f"{name}.json").write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {name} cpu_seconds={screen_cpu + label_cpu:.2f}", flush=True)
    return case


def summary(cases):
    result = {}
    for slate_name in SLATES:
        rows = [row["slates"][slate_name] for case in cases for row in case["states"]]
        paired_games = [dict(seed=case["seed"], states=[dict(outcomes=[
            int(2 * row["slates"][slate_name]["points"][mode] - 1) for mode in POLICIES]) for row in case["states"]])
                        for case in cases]
        result[slate_name] = dict(points={mode: mean(row["points"][mode] for row in rows) for mode in POLICIES},
                                  eligible=sum(bool(row["eligible"]) for row in rows),
                                  horizons={offset: sum(row["horizon"] == offset for row in rows) for offset in (320, 400, 480)},
                                  oracle=mean(row["oracle"] for row in rows),
                                  matched={mode: long.after.audit.paired(paired_games, mode, "heuristic", POLICIES)
                                           for mode in POLICIES[1:]})
    return result


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late forecast transfer assets differ from the request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    ridge = json.loads(ASSETS["ridge-fit"].read_bytes())["weights"]["ridge-slate"]
    enlarged = json.loads(ASSETS["pair-fit"].read_bytes())["weights"]["expanded-refit"]
    after_weights = json.loads(ASSETS["after-fit"].read_bytes())["weights"]["paired"]
    tracked = {case["seed"] for source in long.SOURCES.values() for case in json.loads(source.read_bytes())["cases"]}
    archived, difficult = pool.swap.read_battles()
    tracked.update(row.seed for row in (*archived, *difficult))
    assert not tracked.intersection(scope[1] for scope in scopes())
    with ThreadPoolExecutor(max_workers=3) as workers:
        cases = list(workers.map(lambda scope: evaluate(scope, prior, ridge, enlarged, after_weights), scopes()))
    assert len(cases) == 24
    report = summary(cases)
    groups = {family: summary([case for case in cases if case["family"] == family]) for family in contact.FAMILIES}
    result = dict(assets=frozen, states=2 * len(cases), checkpoints=CHECKPOINTS, report=report, families=groups, cases=cases)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"fresh_reallocated_points": report["expanded-refit"]["points"]["long_learned"],
                      "states": len(cases) * 2, "report": report}), flush=True)


if __name__ == "__main__":
    main()
