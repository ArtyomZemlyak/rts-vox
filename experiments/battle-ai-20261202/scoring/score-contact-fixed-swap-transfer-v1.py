"""Compare fixed-swap models in the engine at the same three-forecast limit."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
fit = import_module("score-contact-fixed-swap-v1")
opening = import_module("score-contact-forecast-opening-v1")
contact, caps, budget = opening.contact, opening.caps, opening.budget
WORKER = contact.LAB / "scoring/train_battle_contact_fixed_swap_v1.exe"
FIT = contact.LAB / "runs/rts-vox-contact-fixed-swap-v1/nodes/node_0/contact-fixed-swap-index.json"
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(), "fit": FIT,
          "prior": fit.ASSETS["prior"], "opening": Path(opening.__file__).resolve(),
          "budget": Path(budget.__file__).resolve(), "caps": Path(caps.__file__).resolve()}
MODES = ("control", "fixed-three", "ordinary-three", "ridge-swap", "expected-swap")
FLAGS = (*opening.FLAGS, "--forecast-fixed-swap")
KEEP = (-1, 3, 0, 0)


def scopes():
    for family, seed, deployment, mixed, opponent in opening.scopes():
        yield family, seed + 360, deployment, mixed, opponent


def write_weights():
    width = 13 + 2 * fit.WIDTH
    result = json.loads(FIT.read_bytes())
    assert result["assets"]["prior"] == fit.paired.digest(ASSETS["prior"])
    arrays = ([0] * fit.WIDTH, [0] * width, result["weights"]["ridge-swap"], result["weights"]["expected-swap"])
    names = ("continue", "fixed", "ridge", "expected")
    paths = []
    for name, weights in zip(names, arrays, strict=True):
        assert len(weights) == (fit.WIDTH if name == "continue" else width)
        path = Path(f"early-swap-{name}.txt").resolve()
        path.write_text(",".join(map(str, weights)), encoding="ascii")
        paths.append(path)
    return (*paths[:2], ASSETS["prior"], *paths[2:])


def evaluate(scope, paths, *, verify_fixed=False):
    family, seed, deployment, mixed, opponent = scope
    name = "fixed-swap-batch"
    settings = dict(worker=WORKER, statistics=True, threads=2, after_shot=False, horizon=160)
    batch, seconds = budget.forecast(scope, name, FLAGS, batch_weights=paths, **settings)
    raw = Path(f"forecast-{name}-{family}-{seed}-{opponent}.tsv")
    swaps = {}
    with raw.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["side"], int(row["policy"])
            replacement = tuple(json.loads(row["forecast_swap"]))
            assert key not in swaps and len(replacement) == 4
            assert replacement == KEEP or (replacement[0] in range(3) and replacement[1] in fit.KINDS)
            swaps[key] = replacement
    if verify_fixed:
        reference, _ = budget.forecast(scope, "exact-fixed-three", opening.FLAGS, **settings)
        assert batch[1] == reference, (scope, batch[1], reference)
    states = []
    for side in ("Allied", "Enemy"):
        arms = [rows[side] for rows in batch]
        base = arms[0]
        offered = [swaps[side, index] for index in range(len(arms))]
        assert base["action"] == contact.BASE and base["work"] == [0] * 5 and offered[:3] == [KEEP] * 3
        for arm, replacement in zip(arms, offered, strict=True):
            assert arm["tick"] == base["tick"] and arm["work"][4] <= 3 and arm["work"][1] == arm["work"][3] == 0
            assert arm["outcome"] in (-1, 0, 1)
            if arm["action"] == contact.BASE:
                assert arm["outcome"] == base["outcome"]
            if arm["action"][0] == 4:
                assert arm["action"] == replacement[1:]
        states.append(dict(side=side, tick=base["tick"], swaps=offered,
                           actions=[arm["action"] for arm in arms], outcomes=[arm["outcome"] for arm in arms],
                           menus=[arm["menu"] for arm in arms], work=[arm["work"] for arm in arms],
                           extended=[arm["extended"] for arm in arms]))
    case = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=states,
                cpu_seconds={"shared-batch": seconds})
    path = Path(f"fixed-swap-{family}-{seed}-{opponent}.json")
    path.write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {path.stem} cpu_seconds={seconds:.2f}", flush=True)
    return case


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    assert frozen == {key: fit.paired.digest(path) for key, path in ASSETS.items()}
    paths = write_weights()
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda scope: evaluate(scope, paths), scopes()))
    comparisons = dict.fromkeys(MODES[-2:], MODES[1:3])
    caps.write_report(cases, MODES, comparisons, "expected-swap", "native_fixed_swap_points",
                      "contact-fixed-swap-transfer-index.json")


if __name__ == "__main__":
    main()
