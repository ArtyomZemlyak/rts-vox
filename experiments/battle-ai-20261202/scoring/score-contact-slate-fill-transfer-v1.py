"""Screen new RTS maps for a vacant paired-route slot and verify affected games."""

import csv
import json
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-slate-transfer-v1")
contact, budget = transfer.contact, transfer.budget
WORKER = contact.LAB / "scoring/train_battle_contact_slate_fill_v1.exe"
ASSETS = {**transfer.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "transfer": Path(transfer.__file__).resolve()}
OUTPUT = "contact-slate-fill-transfer-index.json"
SIDES = ("Allied", "Enemy")


def scopes():
    families = ("shield",) * 16 + tuple(family for family in contact.FAMILIES if family != "shield")
    for distance, deployment in enumerate(("close", "approach")):
        for i, family in enumerate(families):
            seed = 20264101 + distance * len(families) + i
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (i + distance) % 2 == 0, opponent


def screen(scope):
    family, seed, deployment, mixed, opponent = scope
    raw = Path(f"fill-admission-{family}-{seed}-{opponent}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--expanded-menu", "--preview-ticks=1"]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, raw.stem, threads=2)
    prefix = "approach" if deployment == "approach" else "generated"
    accepted = {side: set() for side in SIDES}
    ticks = {}
    with raw.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            side = row["side"]
            order = tuple(json.loads(row["action"]))
            tick = int(row["tick"])
            assert row["arena"] == f"{prefix}_{family}_{seed}_00"
            assert len(order) == 3 and order[0] in range(4) and order not in accepted[side]
            assert ticks.setdefault(side, tick) == tick
            accepted[side].add(order)
    assert all(contact.BASE in accepted[side] for side in SIDES)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, accepted.values()))}"
    singles = {side: sorted(orders - {contact.BASE}) for side, orders in accepted.items()}
    eligible = [side for side, orders in singles.items() if len(orders) == 2 and all(order[0] == 1 for order in orders)]
    # No forecast score or outcome participates in admission.
    row = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent,
               ticks=ticks, option_counts={side: len(orders) for side, orders in singles.items()},
               eligible={side: singles[side] for side in eligible}, cpu_seconds=cpu)
    Path(f"{raw.stem}.json").write_text(json.dumps(row, indent=2), encoding="utf-8")
    return row


def replay(case, paths):
    scope = tuple(case[key] for key in ("family", "seed", "deployment", "mixed", "opponent"))
    name = "fill-screened"
    # A five-arm shared batch also records the original fixed and ordinary controls.
    batch, seconds = budget.forecast(scope, name, (*transfer.FLAGS, "--forecast-slate-fill-pair=4"),
                                     worker=WORKER, statistics=True, threads=2, after_shot=False,
                                     batch_weights=(*paths[:4], paths[3]))
    raw = Path(f"forecast-{name}-{case['family']}-{case['seed']}-{case['opponent']}.tsv")
    slates = {}
    with raw.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            offered = tuple(tuple(a) for a in json.loads(row["forecast_slate"]))
            key = row["side"], int(row["policy"])
            assert key not in slates and len(offered) == len(set(offered)) <= 3
            slates[key] = offered
    differences = {}
    for side in SIDES:
        old, new = (policy[side] for policy in batch[-2:])
        original, filled = (slates[side, index] for index in (3, 4))
        assert old["tick"] == new["tick"] == case["ticks"][side]
        assert (len(original), len(filled)) == (old["work"][4], new["work"][4])
        assert old["action"] in (contact.BASE, *original) and new["action"] in (contact.BASE, *filled)
        if side in case["eligible"]:
            parents = sorted(case["eligible"][side])
            assert sorted(original) == parents
            if filled != original:
                assert filled == (*original, (4, parents[0][2], parents[1][2]))
        else:
            assert filled == original
        if filled == original:
            assert new == old
        differences[side] = dict(original=old, fill=new, original_slate=original, filled_slate=filled,
                                 fixed=batch[1][side]["outcome"], ordinary=batch[2][side]["outcome"])
    result = dict(case, native=differences, replay_cpu_seconds=seconds)
    Path(f"fill-replay-{case['family']}-{case['seed']}-{case['opponent']}.json").write_text(
        json.dumps(result, indent=2), encoding="utf-8")
    return result


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.slate.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen vacant-slot assets differ from the request")
    paths = transfer.write_weights()
    with ThreadPoolExecutor(max_workers=3) as pool:
        screened = list(pool.map(screen, scopes()))
        replayed = list(pool.map(lambda row: replay(row, paths), (row for row in screened if row["eligible"])))
    assert len(screened) == 80
    eligible = sum(len(row["eligible"]) for row in screened)
    affected = [row for case in replayed for row in case["native"].values()
                if row["original_slate"] != row["filled_slate"]]
    deltas = Counter(row["fill"]["outcome"] - row["original"]["outcome"] for row in affected)
    stats = dict(screened_games=2 * len(screened), eligible_games=eligible, filled_games=len(affected),
                 improved_games=sum(n for gain, n in deltas.items() if gain > 0),
                 regressed_games=sum(n for gain, n in deltas.items() if gain < 0),
                 outcome_deltas=dict(sorted(deltas.items())),
                 screen_cpu_seconds=sum(row["cpu_seconds"] for row in screened),
                 replay_cpu_seconds=sum(row["replay_cpu_seconds"] for row in replayed),
                 extra_forecast_ticks=sum(sum(row["fill"]["work"][:3]) - sum(row["original"]["work"][:3])
                                          for row in affected))
    result = dict(assets=frozen, **stats, screened=screened, replayed=replayed)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(stats), flush=True)


if __name__ == "__main__":
    main()
