"""Verify three-order slate models in full native RTS battles on fresh starts."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
slate = import_module("score-contact-slate-v1")
native = import_module("score-contact-fixed-swap-transfer-v1")
contact, caps, budget = native.contact, native.caps, native.budget
WORKER = contact.LAB / "scoring/train_battle_contact_slate_v1.exe"
FIT = contact.LAB / "runs/rts-vox-contact-slate-v1/nodes/node_0/contact-slate-index.json"
PRIOR = slate.ASSETS["prior"]
ASSETS = {**native.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(), "fit": FIT,
          "native": Path(native.__file__).resolve(), "slate": Path(slate.__file__).resolve()}
MODES = (*native.MODES[:3], *slate.MODELS)
FLAGS = (*native.FLAGS, f"--forecast-slate-prior={PRIOR}")


def scopes():
    for family, seed, deployment, mixed, opponent in native.scopes():
        yield family, seed + 80, deployment, not mixed, opponent


def write_weights():
    result = json.loads(FIT.read_bytes())
    assert result["assets"]["prior"] == slate.paired.digest(PRIOR)
    weights = {"control": [0] * slate.swap.WIDTH, "fixed-three": [0] * (13 + 2 * slate.swap.WIDTH),
               **result["weights"]}
    paths = {}
    for name, coefficients in weights.items():
        assert name not in slate.MODELS or len(coefficients) == 186
        path = Path(f"early-slate-{name}.txt").resolve()
        path.write_text(",".join(map(str, coefficients)), encoding="ascii")
        paths[name] = path
    return tuple(PRIOR if name == "ordinary-three" else paths[name] for name in MODES)


def evaluate(scope, paths, *, verify_fixed=False):
    family, seed, deployment, mixed, opponent = scope
    name = "slate-batch"
    settings = dict(worker=WORKER, statistics=True, threads=2, after_shot=False, horizon=160)
    batch, seconds = budget.forecast(scope, name, FLAGS, batch_weights=paths, **settings)
    raw = Path(f"forecast-{name}-{family}-{seed}-{opponent}.tsv")
    selected = {}
    with raw.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["side"], int(row["policy"])
            orders = tuple(tuple(action) for action in json.loads(row["forecast_slate"]))
            assert key not in selected and len(orders) == len(set(orders)) and len(orders) <= 3
            assert all(len(action) == 3 and action[0] in slate.swap.KINDS for action in orders)
            selected[key] = orders
    if verify_fixed:
        reference, _ = budget.forecast(scope, "exact-fixed-three", native.opening.FLAGS, **settings)
        assert batch[1] == reference, (scope, batch[1], reference)
    states = []
    for side in ("Allied", "Enemy"):
        arms = [rows[side] for rows in batch]
        base = arms[0]
        offered = [selected[side, index] for index in range(len(arms))]
        assert base["action"] == contact.BASE and base["work"] == [0] * 5 and offered[:3] == [()] * 3
        for arm, orders in zip(arms, offered, strict=True):
            assert arm["tick"] == base["tick"] and arm["work"][4] <= 3 and arm["work"][1] == arm["work"][3] == 0
            if arm["action"] == contact.BASE:
                assert arm["outcome"] == base["outcome"]
            if orders:
                assert arm["action"] == contact.BASE or arm["action"] in orders
                assert arm["work"][4] == len(orders)
        states.append(dict(side=side, tick=base["tick"], slates=offered, actions=[arm["action"] for arm in arms],
                           outcomes=[arm["outcome"] for arm in arms], menus=[arm["menu"] for arm in arms],
                           work=[arm["work"] for arm in arms], extended=[arm["extended"] for arm in arms]))
    case = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=states,
                cpu_seconds={"shared-batch": seconds})
    path = Path(f"slate-{family}-{seed}-{opponent}.json")
    path.write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {path.stem} cpu_seconds={seconds:.2f}", flush=True)
    return case


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    assert frozen == {key: slate.paired.digest(path) for key, path in ASSETS.items()}
    paths = write_weights()
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda scope: evaluate(scope, paths), scopes()))
    comparisons = dict.fromkeys(MODES[-2:], MODES[1:3])
    caps.write_report(cases, MODES, comparisons, "expected-slate", "native_slate_points", "contact-slate-transfer-index.json")


if __name__ == "__main__":
    main()
