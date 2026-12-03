"""Verify late confirmation in complete native battles on disjoint map starts."""

import csv
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
fit = import_module("score-contact-long-confirm-fit-v1")
repair = import_module("score-contact-slate-repair-transfer-v1")
paired, audit, contact = repair.paired, repair.audit, repair.contact
LAB = contact.LAB
FITTED = LAB / "runs/rts-vox-long-confirm-fit-v1/nodes/node_0" / fit.OUTPUT
WORKER = LAB / "scoring/train_battle_contact_long_confirm_v1.exe"
ASSETS = {**repair.ASSETS, "scorer": Path(__file__).resolve(), "worker": WORKER,
          "confirmation_fit": FITTED, "confirmation_fit_scorer": Path(fit.__file__).resolve(),
          "repair_scorer": Path(repair.__file__).resolve()}
OUTPUT = "contact-long-confirm-transfer-index.json"
MODES = ("control", "fixed-three", "ordinary-three", "ridge-slate", "ridge-confirm", "ridge-learned",
         "net-repair", "net-confirm", "net-learned")
PAIRS = ((3, 4), (3, 5), (6, 7), (6, 8))


def scopes():
    families = contact.FAMILIES
    for roster in range(2):
        for distance, deployment in enumerate(("close", "approach")):
            for i, family in enumerate(families):
                seed = 20264501 + len(families) * (2 * roster + distance) + i
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, roster == 1, opponent
    for replica in range(2):
        for roster in range(2):
            for distance, deployment in enumerate(("close", "approach")):
                seed = 20264521 + 4 * replica + 2 * roster + distance
                for opponent in contact.OPPONENTS:
                    yield "ridge", seed, deployment, roster == 1, opponent


def settings():
    existing, options = repair.write_weights()
    _, net_file = next(w for w in options if w.startswith("--forecast-slate-repair=4,")).split(",", 1)
    forecast_flags = [f for f in options if not f.startswith("--forecast-slate-repair=")]
    forecast_flags.extend(f"--forecast-slate-repair={i},{net_file}" for i in (6, 7, 8))
    learned = json.loads(FITTED.read_bytes())["weights"]
    assert len(learned) == 2 and all(len(head) == 33 for head in learned)
    path = Path("long-confirm-weights.txt").resolve()
    path.write_text(",".join(str(w) for head in learned for w in head), encoding="ascii")
    forecast_flags.extend(("--forecast-long-confirm=4", f"--forecast-long-confirm=5,{path}",
                           "--forecast-long-confirm=7", f"--forecast-long-confirm=8,{path}"))
    return (*existing[:4], *[existing[3]] * 5), tuple(forecast_flags)


def evaluate(scope, paths, flags):
    family, seed, deployment, mixed, opponent = scope
    name = "long-confirm-native"
    batch, elapsed = repair.native.budget.forecast(scope, name, flags, worker=WORKER, statistics=True,
                                                   threads=2, after_shot=False, horizon=160, batch_weights=paths)
    raw = Path(f"forecast-{name}-{family}-{seed}-{opponent}.tsv")
    observations = {}
    with raw.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="	"):
            key = row["side"], int(row["policy"])
            options = tuple(tuple(a) for a in json.loads(row["forecast_slate"]))
            assert key not in observations and len(set(options)) == len(options) <= 3
            observations[key] = options, int(row["forecast_confirm_ticks"])
    states = []
    for side in repair.labels.SIDES:
        arms = [rows[side] for rows in batch]
        offered, confirm_ticks = zip(*(observations[side, i] for i in range(len(arms))), strict=True)
        assert all(arm["tick"] == arms[0]["tick"] and arm["work"][4] <= 3 for arm in arms)
        for original, candidate in PAIRS:
            old, new = arms[original], arms[candidate]
            assert offered[candidate] == offered[original]
            assert 0 <= confirm_ticks[candidate] <= 320 and not confirm_ticks[original]
            assert new["work"][1] == old["work"][1] and new["work"][3:] == old["work"][3:]
            assert new["extended"] == old["extended"]
            assert sum(new["work"][:3]) - sum(old["work"][:3]) == confirm_ticks[candidate]
            if not confirm_ticks[candidate]:
                assert old == new
            else:
                assert old["action"] != fit.BASE and new["action"] in (old["action"], fit.BASE) and old["extended"] > 0
        states.append(dict(side=side, tick=arms[0]["tick"], slates=offered, actions=[arm["action"] for arm in arms],
                           outcomes=[arm["outcome"] for arm in arms], work=[arm["work"] for arm in arms],
                           confirmation_ticks=confirm_ticks))
    print(f"Completed {raw.stem} shared_cpu_seconds={elapsed:.2f}", flush=True)
    return dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=states,
                cpu_seconds=elapsed, table=raw.name, sha256=paired.digest(raw))


def summarize(cases):
    rows = [row for case in cases for row in case["states"]]
    points = {name: mean((row["outcomes"][i] + 1) / 2 for row in rows) for i, name in enumerate(MODES)}
    details = {}
    for original, candidate in PAIRS:
        measure = audit.compare(cases, MODES[candidate], MODES[original], MODES)
        measure["confirmed"] = sum(row["confirmation_ticks"][candidate] > 0 for row in rows)
        measure["vetoed"] = sum(row["actions"][original] != row["actions"][candidate] for row in rows)
        measure["extra_confirmation_ticks"] = sum(row["confirmation_ticks"][candidate] for row in rows)
        details[MODES[candidate]] = measure
    audit.adjust_holm(details)
    fixed = {name: audit.compare(cases, name, "fixed-three", MODES) for name in details}
    audit.adjust_holm(fixed)
    return dict(games=len(rows), points=points, against_parent=details, against_fixed=fixed)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late confirmation transfer assets differ from the request")
    paths, flags = settings()
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda scope: evaluate(scope, paths, flags), scopes()))
    broad = [c for c in cases if c["seed"] < 20264521]
    extra = [c for c in cases if c["seed"] >= 20264521]
    assert len(broad) == 40 and len(extra) == 16
    overall = summarize(broad)
    strata = {field: {str(key): summarize([c for c in broad if c[field] == key])
                      for key in sorted({c[field] for c in broad})}
              for field in ("family", "deployment", "mixed", "opponent")}
    output = dict(assets=frozen, modes=MODES, overall=overall, strata=strata, ridge=summarize(extra),
                  shared_cpu_seconds=sum(c["cpu_seconds"] for c in cases), cases=cases)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["net-confirm"], **overall}), flush=True)


if __name__ == "__main__":
    main()
