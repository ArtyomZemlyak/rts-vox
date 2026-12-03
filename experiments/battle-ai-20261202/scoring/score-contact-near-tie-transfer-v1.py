"""Verify near-tie rechecks natively on unseen RTS Vox maps."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-slate-transfer-v1")
audit = import_module("score-contact-forecast-transfer-summary-v1")
contact, budget = transfer.contact, transfer.budget
WORKER = contact.LAB / "scoring/train_battle_contact_near_tie_v1.exe"
ASSETS = {**transfer.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "transfer": Path(transfer.__file__).resolve(), "audit": Path(audit.__file__).resolve()}
OUTPUT = "contact-near-tie-transfer-index.json"
MODES = ("control", "fixed-three", "fixed-near-tie", "ordinary-three", "ordinary-near-tie", "ridge-slate", "ridge-near-tie")
PAIRS = ((1, 2), (3, 4), (5, 6))
FLAGS = (*transfer.FLAGS, "--forecast-near-tie=2,4,6")


def scopes():
    families = contact.FAMILIES
    for roster in range(2):
        for distance, deployment in enumerate(("close", "approach")):
            for i, family in enumerate(families):
                seed = 20264301 + len(families) * (2 * roster + distance) + i
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, roster == 1, opponent


def write_weights():
    control, fixed, ordinary, ridge, _ = transfer.write_weights()
    return control, fixed, fixed, ordinary, ordinary, ridge, ridge


def evaluate(scope, paths):
    family, seed, deployment, mixed, opponent = scope
    name = "near-tie-native"
    batch, seconds = budget.forecast(scope, name, FLAGS, worker=WORKER, statistics=True, threads=2,
                                     after_shot=False, horizon=160, batch_weights=paths)
    raw = Path(f"forecast-{name}-{family}-{seed}-{opponent}.tsv")
    telemetry = {}
    with raw.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["side"], int(row["policy"])
            orders = tuple(tuple(a) for a in json.loads(row["forecast_slate"]))
            assert key not in telemetry and len(set(orders)) == len(orders) <= 3
            telemetry[key] = orders, int(row["forecast_recheck_ticks"])
    states = []
    for side in ("Allied", "Enemy"):
        arms = [policy[side] for policy in batch]
        offered, recheck = zip(*(telemetry[side, index] for index in range(len(arms))), strict=True)
        assert arms[0]["action"] == contact.BASE and arms[0]["work"] == [0] * 5 and not recheck[0]
        assert all(arm["tick"] == arms[0]["tick"] and arm["work"][4] <= 3 for arm in arms)
        for baseline, candidate in PAIRS:
            before, after = arms[baseline], arms[candidate]
            assert not recheck[baseline] and 0 <= recheck[candidate] <= 320
            assert offered[baseline] == offered[candidate]
            if recheck[candidate]:
                assert before["extended"] == 0 and after["extended"] == 2
                assert before["work"][:2] == after["work"][:2] and before["work"][3:] == after["work"][3:]
                assert before["work"][2] + recheck[candidate] == after["work"][2]
                assert before["action"] != contact.BASE and after["action"] != contact.BASE
                if offered[candidate]:
                    assert after["action"] in offered[candidate]
            else:
                assert before == after, (scope, side, baseline, before, after)
        states.append(dict(side=side, tick=arms[0]["tick"], slates=offered, actions=[arm["action"] for arm in arms],
                           outcomes=[arm["outcome"] for arm in arms], menus=[arm["menu"] for arm in arms],
                           work=[arm["work"] for arm in arms], extended=[arm["extended"] for arm in arms], recheck=recheck))
    result = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=states,
                  cpu_seconds=seconds, table=raw.name, sha256=transfer.slate.paired.digest(raw))
    Path(f"{name}-{family}-{seed}-{opponent}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {raw.stem} shared_cpu_seconds={seconds:.2f}", flush=True)
    return result


def summarize(cases):
    rows = [row for case in cases for row in case["states"]]
    points = {name: mean((row["outcomes"][i] + 1) / 2 for row in rows) for i, name in enumerate(MODES)}
    differences = {}
    for baseline, candidate in PAIRS:
        item = differences[MODES[candidate]] = audit.paired(cases, MODES[candidate], MODES[baseline], MODES)
        item["rechecked_games"] = sum(row["recheck"][candidate] > 0 for row in rows)
        item["changed_orders"] = sum(row["actions"][candidate] != row["actions"][baseline] for row in rows)
        item["improved"] = sum(row["outcomes"][candidate] > row["outcomes"][baseline] for row in rows)
        item["regressed"] = sum(row["outcomes"][candidate] < row["outcomes"][baseline] for row in rows)
        item["extra_ticks"] = sum(row["recheck"][candidate] for row in rows)
    across_models = {control: audit.paired(cases, "ridge-near-tie", control, MODES) for control in ("fixed-three", "fixed-near-tie")}
    return dict(points=points, near_tie=differences, against_fixed=across_models, games=len(rows),
                shared_cpu_seconds=sum(case["cpu_seconds"] for case in cases))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.slate.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen native near-tie transfer assets differ from the request")
    paths = write_weights()
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda scope: evaluate(scope, paths), scopes()))
    assert len(cases) == 40
    overall = summarize(cases)
    strata = {}
    for field in ("family", "deployment", "mixed", "opponent"):
        strata[field] = {key: summarize([case for case in cases if case[field] == key])
                         for key in sorted({case[field] for case in cases})}
    result = dict(assets=frozen, overall=overall, strata=strata, cases=cases)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"ridge_near_tie_points": overall["points"]["ridge-near-tie"], **overall}), flush=True)


if __name__ == "__main__":
    main()
