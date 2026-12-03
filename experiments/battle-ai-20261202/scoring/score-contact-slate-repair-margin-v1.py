"""Verify a stricter switch margin using already executed original and repaired slates."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-slate-repair-transfer-v1")
fit, labels, paired, audit = transfer.fit, transfer.labels, transfer.paired, transfer.audit
LAB = labels.LAB
SOURCE = LAB / "runs/rts-vox-slate-repair-xfer-v1/nodes/node_0" / transfer.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "fitted": transfer.FITTED, "hold": fit.TEST,
          "transfer": Path(transfer.__file__).resolve(), "fit": Path(fit.__file__).resolve(),
          "label_scorer": Path(labels.__file__).resolve(), "prior": labels.native.PRIOR,
          "worker": labels.WORKER, "stock": labels.contact.MODEL}
OUTPUT = "contact-slate-repair-margin-index.json"
MODES = ("fixed-three", "ridge-slate", "net-repair", "strict-repair")
STRICT_MARGIN = 500


def verify_native_table(case):
    p = SOURCE.parent / case["table"]
    if paired.digest(p) != case["sha256"]:
        raise ValueError(f"Native repair forecast table changed for {case['seed']}")


def altered_net_value(row, prior, bank, ordinary):
    original, repaired = (set(map(tuple, choices)) for choices in row["slates"][3:5])
    (add,), (drop,) = tuple(repaired - original), tuple(original - repaired)
    fixed = tuple(labels.forecast.cascade.fixed_rank(ordinary, 3))
    # Other replacements need no outcome labels for this observation-only feature calculation.
    action, point = tuple(row["actions"][4]), (row["outcomes"][4] + 1) / 2
    options = fit.example(fixed, tuple(sorted(original)), (
        (a, d, action, point) for a, d, _ in labels.replacements(fixed, sorted(original))
    ), ordinary, prior, tuple(row["actions"][3]), (row["outcomes"][3] + 1) / 2)
    features, _, _ = options["records"][add, drop]
    return int(features @ bank[0])


def evaluate(case, prior, bank):
    verify_native_table(case)
    scope = tuple(case[field] for field in labels.telemetry.FIELDS)
    needs_scout = any(row["outcomes"][3] != row["outcomes"][4] for row in case["states"])
    elapsed, digest, table = 0.0, None, None
    states = []
    if needs_scout:
        family, seed, _, _, opponent = scope
        scout = Path(f"repair-margin-{family}-{seed}-{opponent}.tsv")
        observed, ticks, elapsed = labels.run(scout, scope, ("--expanded-menu", "--preview-checkpoints=1"))
        digest, table = paired.digest(scout), scout.name
    for row in case["states"]:
        fixed, leader, net = (row["outcomes"][i] for i in (1, 3, 4))
        value = None
        if leader != net:
            side = row["side"]
            assert row["tick"] == ticks[side]
            options = {a: (data[0],) for a, data in observed[side].items() if a[0] in range(3)}
            value = altered_net_value(row, prior, bank, options)
            assert value >= fit.MARGIN_UNITS * fit.SCALE, (case["seed"], side, value)
        strict = leader if value is not None and value < STRICT_MARGIN * fit.SCALE else net
        states.append(dict(side=row["side"], outcomes=[fixed, leader, net, strict],
                           net_expected_delta=None if value is None else value / (fit.SCALE * fit.WEIGHT_SCALE)))
    if needs_scout:
        print(f"Completed margin scout {case['seed']}-{case['opponent']} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(case, states=states, margin_table=table, margin_sha256=digest, margin_cpu_seconds=elapsed)


def summarize(cases):
    states = [state for case in cases for state in case["states"]]
    return dict(games=len(states), points={name: mean((row["outcomes"][i] + 1) / 2 for row in states)
                                          for i, name in enumerate(MODES)},
                against_ridge=audit.paired(cases, "strict-repair", "ridge-slate", MODES),
                against_net=audit.paired(cases, "strict-repair", "net-repair", MODES))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late margin assets differ from the request")
    prior = list(map(int, labels.native.PRIOR.read_text(encoding="ascii").strip().split(",")))
    bank = json.loads(transfer.FITTED.read_bytes())["weights"]
    cases = json.loads(SOURCE.read_bytes())["cases"]
    assert len(cases) == 56
    with ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(lambda case: evaluate(case, prior, bank), cases))
    broad = [c for c in results if c["seed"] < 20264461]
    extra = [c for c in results if c["seed"] >= 20264461]
    overall, ridge_extra = summarize(broad), summarize(extra)
    strata = {name: summarize([c for c in broad if c["family"] == name]) for name in labels.contact.FAMILIES}
    output = dict(assets=frozen, margin=STRICT_MARGIN / fit.WEIGHT_SCALE, overall=overall, ridge_extra=ridge_extra,
                  family=strata, scout_cpu_seconds=sum(c["margin_cpu_seconds"] for c in results), cases=results)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["strict-repair"], "overall": overall, "ridge_extra": ridge_extra}), flush=True)


if __name__ == "__main__":
    main()
