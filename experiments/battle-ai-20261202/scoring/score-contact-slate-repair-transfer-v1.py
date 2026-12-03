"""Verify trained first-order repairs in new native RTS battles."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
fit = import_module("score-contact-slate-repair-fit-v1")
labels, audit, paired = fit.labels, fit.audit, fit.paired
contact, native = labels.contact, labels.native
LAB = contact.LAB
FITTED = LAB / "runs/rts-vox-slate-repair-fit-v1/nodes/node_0" / fit.OUTPUT
WORKER = LAB / "scoring/train_battle_contact_slate_repair_v1.exe"
ASSETS = {**native.ASSETS, "scorer": Path(__file__).resolve(), "worker": WORKER, "native": Path(native.__file__).resolve(),
          "repair": FITTED, "fit_scorer": Path(fit.__file__).resolve(), "audit": Path(audit.__file__).resolve()}
OUTPUT = "contact-slate-repair-transfer-index.json"
MODES = (*labels.CONTROLS, "net-repair", "risk-repair")


def scopes():
    families = contact.FAMILIES
    for roster in range(2):
        for distance, deployment in enumerate(("close", "approach")):
            for i, family in enumerate(families):
                seed = 20264441 + len(families) * (2 * roster + distance) + i
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, roster == 1, opponent
    for replica in range(2):
        for roster in range(2):
            for distance, deployment in enumerate(("close", "approach")):
                seed = 20264461 + 4 * replica + 2 * roster + distance
                for opponent in contact.OPPONENTS:
                    yield "ridge", seed, deployment, roster == 1, opponent


def write_weights():
    banks = json.loads(FITTED.read_bytes())["weights"]
    assert len(banks) == 3 and all(len(weights) == 205 for weights in banks)
    control, fixed, ordinary, ridge, _ = native.write_weights()
    paths = []
    for i, (name, coefficients) in enumerate(zip(MODES[-2:], (banks[0], banks[1] + banks[2]), strict=True), start=4):
        file = Path(f"{name}-weights.txt").resolve()
        file.write_text(",".join(map(str, coefficients)), encoding="ascii")
        paths.append(f"--forecast-slate-repair={i},{file}")
    return (control, fixed, ordinary, ridge, ridge, ridge), (*native.FLAGS, *paths)


def evaluate(scope, paths, flags):
    family, seed, deployment, mixed, opponent = scope
    name = "repair-native"
    batch, elapsed = native.budget.forecast(scope, name, flags, worker=WORKER, statistics=True,
                                            threads=2, after_shot=False, horizon=160, batch_weights=paths)
    raw = Path(f"forecast-{name}-{family}-{seed}-{opponent}.tsv")
    slates = {}
    with raw.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["side"], int(row["policy"])
            options = tuple(tuple(a) for a in json.loads(row["forecast_slate"]))
            assert key not in slates and len(set(options)) == len(options) <= 3
            slates[key] = options
    states = []
    for side in labels.SIDES:
        arms = [rows[side] for rows in batch]
        offered = [slates[side, i] for i in range(len(arms))]
        assert all(arm["tick"] == arms[0]["tick"] and arm["work"][4] <= 3 for arm in arms)
        assert arms[0]["action"] == labels.BASE and not any(arms[0]["work"])
        for i in (4, 5):
            assert len(offered[i]) == len(offered[3]) and len(set(offered[i]) - set(offered[3])) <= 1
            if offered[i] == offered[3]:
                assert arms[i] == arms[3], (scope, side, i, arms[i], arms[3])
            else:
                assert arms[i]["action"] == labels.BASE or arms[i]["action"] in offered[i]
        states.append(dict(side=side, tick=arms[0]["tick"], slates=offered, actions=[arm["action"] for arm in arms],
                           outcomes=[arm["outcome"] for arm in arms], work=[arm["work"] for arm in arms]))
    print(f"Completed {raw.stem} shared_cpu_seconds={elapsed:.2f}", flush=True)
    return dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=states,
                cpu_seconds=elapsed, table=raw.name, sha256=paired.digest(raw))


def summarize(cases):
    states = [row for case in cases for row in case["states"]]
    points = {name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)}
    return dict(games=len(states), points=points,
                changes={name: sum(row["slates"][i] != row["slates"][3] for row in states)
                         for i, name in enumerate(MODES) if i >= 4})


def compare(cases):
    results = {reference: {name: audit.compare(cases, name, reference, MODES) for name in MODES[-2:]}
               for reference in ("fixed-three", "ridge-slate")}
    for comparisons in results.values():
        audit.adjust_holm(comparisons)
    return results


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen native slate repair assets differ from the request")
    paths, flags = write_weights()
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda scope: evaluate(scope, paths, flags), scopes()))
    broad = [case for case in cases if case["seed"] < 20264461]
    extra = [case for case in cases if case["seed"] >= 20264461]
    assert len(broad) == 40 and len(extra) == 16
    overall = summarize(broad)
    strata = {field: {str(key): summarize([c for c in broad if c[field] == key])
                      for key in sorted({c[field] for c in broad})}
              for field in ("family", "deployment", "mixed", "opponent")}
    output = dict(assets=frozen, modes=MODES, overall=overall, comparisons=compare(broad), strata=strata,
                  ridge_extra=dict(summary=summarize(extra), comparisons=compare(extra)),
                  shared_cpu_seconds=sum(case["cpu_seconds"] for case in cases), cases=cases)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["risk-repair"], **overall}), flush=True)


if __name__ == "__main__":
    main()
