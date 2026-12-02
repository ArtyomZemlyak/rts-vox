"""Compare equal two-branch RTS forecasts with and without learned ranking."""

import csv
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
compare = import_module("score-contact-context-live-v1")
contact, phase = compare.contact, compare.phase
WORKER = contact.LAB / "scoring/train_battle_contact_cascade_v1.exe"
LEGACY = phase.WEIGHTS["shared"]
STATIC = contact.LAB / "close-opening/contact-abc-cascade-v1/static.txt"
FORECASTS = {"all-160": ("--forecast-limit=all",), "fixed-two": ("--forecast-limit=2",),
             "static-two": ("--forecast-limit=2", f"--weights={STATIC}")}
MODES = ("control", "legacy", *FORECASTS)
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": contact.MODEL, "legacy": LEGACY,
          "static": STATIC, "compare": Path(compare.__file__).resolve(), "reader": contact.ASSETS["scorer"],
          "phase": phase.ASSETS["scorer"], "export": compare.export.ASSETS["scorer"]}


def scopes():
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = 20262911 + 5 * approach + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (index + approach) % 2 == 0, opponent


def forecast(scope, mode, flags, *, worker=WORKER, statistics=False, horizon=160, threads=1, after_shot=True,
             batch_weights=()):
    family, seed, deployment, mixed, opponent = scope
    name = f"{mode}-{family}-{seed}-{opponent}"
    raw = Path(f"forecast-{name}.tsv")
    command = [str(worker), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--expanded-menu", f"--forecast-ticks={horizon}", *flags]
    if batch_weights:
        assert len(batch_weights) >= 2 and not any(flag.startswith("--weights=") for flag in flags)
        command.extend(("--forecast-batch", *(f"--weights={weights}" for weights in batch_weights)))
    if after_shot:
        command.append("--after-first-shot")
    if statistics:
        command.append("--forecast-stats")
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, name, threads=threads)
    count = len(batch_weights) or 1
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {2 * count}"
    prefix = "approach" if deployment == "approach" else "generated"
    policies = [{} for _ in range(count)]
    with raw.open(newline="", encoding="utf-8") as source:
        for row in csv.DictReader(source, delimiter="\t"):
            policy = int(row["policy"]) if batch_weights else 0
            assert 0 <= policy < count
            rows = policies[policy]
            action = tuple(json.loads(row["action"]))
            assert row["arena"] == f"{prefix}_{family}_{seed}_00" and row["side"] not in rows
            assert len(action) == 3 and row["menu"] in {"standard", "expanded"}
            rows[row["side"]] = dict(tick=int(row["tick"]), action=action, outcome=int(row["win"]), menu=row["menu"])
            if statistics:
                work = json.loads(row["forecast_work"])
                assert len(work) == 5 and all(type(value) is int and value >= 0 for value in work)
                rows[row["side"]]["work"] = work
                extended = int(row.get("forecast_extended", 0))
                assert 0 <= extended <= work[4]
                rows[row["side"]]["extended"] = extended
                if "forecast_paired_slot" in row:
                    slot = tuple(json.loads(row["forecast_paired_slot"]))
                    assert slot == contact.BASE or (len(slot) == 3 and slot[0] == 4 and slot[1] < slot[2])
                    assert action[0] != 4 or action == slot
                    rows[row["side"]]["paired_slot"] = slot
    assert all(set(rows) == {"Allied", "Enemy"} for rows in policies)
    return (policies if batch_weights else policies[0]), cpu


def evaluate(scope, zero):
    reference = compare.evaluate(*scope, zero, worker=WORKER, weights={"legacy": LEGACY})
    cpu = {"control+legacy": reference.pop("cpu_seconds")}
    for row in reference["states"]:
        row["menus"] = ["standard", "standard"]
    for mode, flags in FORECASTS.items():
        arms, cpu[mode] = forecast(scope, mode, flags)
        for row in reference["states"]:
            candidate = arms[row["side"]]
            assert row["tick"] == candidate["tick"] and candidate["outcome"] in (-1, 0, 1)
            if candidate["action"] == contact.BASE:
                assert candidate["outcome"] == row["outcomes"][0]
            row["actions"].append(candidate["action"])
            row["outcomes"].append(candidate["outcome"])
            row["menus"].append(candidate["menu"])
    case = dict(reference, cpu_seconds=cpu)
    path = Path(f"budget-{scope[0]}-{scope[1]}-{scope[4]}.json")
    path.write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {path.stem} cpu_seconds={sum(cpu.values()):.2f}", flush=True)
    return case


def summarize(cases):
    rows = [row for case in cases for row in case["states"]]
    return {name: {**phase.summarize(rows, index), "extra": sum(row["menus"][index] == "expanded" for row in rows)}
            for index, name in enumerate(MODES)}


def comparisons(cases):
    result = {}
    for name in ("control", "legacy", "all-160", "fixed-two"):
        reference = MODES.index(name)
        candidate = MODES.index("static-two")
        pairs = [{**case, "states": [{"outcomes": [row["outcomes"][reference], row["outcomes"][candidate]]}
                                      for row in case["states"]]} for case in cases]
        result[name] = phase.paired_by_seed(pairs, 1)
    return result


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt")
    zero.write_text(",".join(["0"] * (contact.FEATURE_COUNT + compare.export.EXTRA)), encoding="ascii")
    cases = [evaluate(scope, zero) for scope in scopes()]
    policies = summarize(cases)
    strata = {name: summarize([case for case in cases if case[key] == name])
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    cpu = {name: sum(case["cpu_seconds"][name] for case in cases) for name in cases[0]["cpu_seconds"]}
    report = dict(states=2 * len(cases), policies=policies, static_two_points=policies["static-two"]["points"], cpu_seconds=cpu)
    Path("forecast-budget-index.json").write_text(json.dumps(dict(**report, strata=strata, paired_vs_static_two=comparisons(cases),
                                                               cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
