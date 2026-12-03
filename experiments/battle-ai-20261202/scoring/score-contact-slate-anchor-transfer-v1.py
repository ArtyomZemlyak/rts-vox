"""Compare the protected fixed order with three controls on fresh RTS Vox maps."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-slate-transfer-v1")
contact, caps, budget = transfer.contact, transfer.caps, transfer.budget
WORKER = contact.LAB / "scoring/train_battle_contact_slate_anchor_v1.exe"
FIT = contact.LAB / "runs/rts-vox-contact-slate-anchor-v1/nodes/node_0/contact-slate-anchor-index.json"
ASSETS = {**transfer.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(),
          "transfer": Path(transfer.__file__).resolve(), "anchor_fit": FIT}
MODES = (*transfer.MODES[:4], "anchored-slate")
ANCHOR_INDEX = MODES.index("anchored-slate")
FLAGS = (*transfer.FLAGS, f"--forecast-slate-anchor={ANCHOR_INDEX}")
BALANCED_INDEX = "contact-slate-anchor-transfer-index.json"
RIDGE_INDEX = "contact-slate-anchor-ridge-index.json"


def balanced_scopes():
    for family, seed, deployment, mixed, opponent in transfer.scopes():
        yield family, seed + 160, deployment, mixed, opponent


def ridge_scopes():
    for offset in range(12):
        deployment = ("close", "approach")[offset % 2]
        mixed = (offset // 2) % 2 == 0
        for opponent in contact.OPPONENTS:
            yield "ridge", 20263981 + offset, deployment, mixed, opponent


def write_weights():
    control, fixed, ordinary, ridge, _ = transfer.write_weights()
    fitted = json.loads(FIT.read_bytes())
    assert fitted["assets"]["prior"] == transfer.slate.paired.digest(transfer.PRIOR)
    weights = fitted["weights"]
    assert len(weights) == 186
    anchored = Path("anchored-slate.txt").resolve()
    anchored.write_text(",".join(map(str, weights)), encoding="ascii")
    return control, fixed, ordinary, ridge, anchored


def evaluate(scope, paths):
    family, seed, deployment, mixed, opponent = scope
    name = "anchor-batch"
    settings = dict(worker=WORKER, statistics=True, threads=2, after_shot=False, horizon=160)
    batch, seconds = budget.forecast(scope, name, FLAGS, batch_weights=paths, **settings)
    raw = Path(f"forecast-{name}-{family}-{seed}-{opponent}.tsv")
    selected = {}
    with raw.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["side"], int(row["policy"])
            orders = tuple(tuple(action) for action in json.loads(row["forecast_slate"]))
            assert key not in selected and len(orders) == len(set(orders)) and len(orders) <= 3
            assert all(len(action) == 3 and action[0] in transfer.slate.swap.KINDS for action in orders)
            selected[key] = orders
    states = []
    for side in ("Allied", "Enemy"):
        arms = [rows[side] for rows in batch]
        base = arms[0]
        offered = [selected[side, index] for index in range(len(arms))]
        assert base["action"] == contact.BASE and base["work"] == [0] * 5 and offered[:3] == [()] * 3
        for mode, arm, orders in zip(MODES, arms, offered, strict=True):
            assert arm["tick"] == base["tick"] and arm["work"][4] <= 3 and arm["work"][1] == arm["work"][3] == 0
            if arm["action"] == contact.BASE:
                assert arm["outcome"] == base["outcome"]
            if mode in MODES[3:]:
                assert arm["action"] == contact.BASE or arm["action"] in orders
                assert arm["work"][4] == len(orders)
        if offered[-2] == offered[-1]:
            assert arms[-2] == arms[-1], (scope, side, offered, arms)
        states.append(dict(side=side, tick=base["tick"], slates=offered, actions=[arm["action"] for arm in arms],
                           outcomes=[arm["outcome"] for arm in arms], menus=[arm["menu"] for arm in arms],
                           work=[arm["work"] for arm in arms], extended=[arm["extended"] for arm in arms]))
    case = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=states,
                cpu_seconds={"shared-batch": seconds})
    path = Path(f"anchor-{family}-{seed}-{opponent}.json")
    path.write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {path.stem} cpu_seconds={seconds:.2f}", flush=True)
    return case


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.slate.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen anchored slate assets differ from the request")
    balanced, ridge = list(balanced_scopes()), list(ridge_scopes())
    assert len({scope[1] for scope in (*balanced, *ridge)}) == 32
    paths = write_weights()
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda scope: evaluate(scope, paths), (*balanced, *ridge)))
    comparisons = {"anchored-slate": MODES[1:4], "ridge-slate": MODES[1:3]}
    ridge_cases = cases[len(balanced):]
    extra = dict(states=2 * len(ridge_cases), policies=caps.early.summarize(ridge_cases, MODES),
                 paired={name: {ref: caps.equal.paired(ridge_cases, name, ref, MODES) for ref in refs}
                         for name, refs in comparisons.items()}, cases=ridge_cases)
    Path(RIDGE_INDEX).write_text(json.dumps(extra, indent=2), encoding="utf-8")
    caps.write_report(cases[:len(balanced)], MODES, comparisons, "anchored-slate", "anchored_points",
                      BALANCED_INDEX)


if __name__ == "__main__":
    main()
