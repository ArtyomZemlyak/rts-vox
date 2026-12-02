"""Collect late contact labels from the live RTS Vox engine."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
contact = import_module("score-adaptive-contact-v1")
WORKER = contact.LAB / "scoring/train_battle_contact_first_shot_v3.exe"
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(),
          "reader": contact.ASSETS["scorer"], "trainer": contact.ASSETS["trainer"],
          "moves": contact.ASSETS["moves"]}
STARTS = {"a": 20262581, "b": 20262591}


def scopes(cohort):
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = STARTS[cohort] + 5 * approach + index
            mixed = (index + approach + int(cohort == "b")) % 2 == 0
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, mixed, opponent


def evaluate(family, seed, deployment, mixed, opponent):
    name = f"{family}-{seed}-{deployment}-{opponent}"
    table = Path(f"contact-{name}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(table), str(seed), "1",
               deployment, "--family", family, "--after-first-shot"]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, name)
    prefix = "approach" if deployment == "approach" else "generated"
    groups = contact.load_trials(table, f"{prefix}_{family}_{seed}_00")
    count = int(stdout.strip().removeprefix("ADAPTIVE_CONTACT 2 "))
    assert sum(map(len, groups.values())) == count
    rows = []
    for side, candidates in sorted(groups.items()):
        tick, baseline, _, _ = candidates[contact.BASE]
        assert tick > 0 or (tick == -1 and len(candidates) == 1)
        counts = [0, 0, 0]
        best = [baseline] * len(counts)
        for key, row in candidates.items():
            if key != contact.BASE:
                action = key[0]
                counts[action] += 1
                best[action] = max(best[action], row[1])
        rows.append(dict(side=side, tick=tick, baseline=baseline, best=best, counts=counts))
    summary = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent,
                   table=table.name, sha256=hashlib.sha256(table.read_bytes()).hexdigest(),
                   cpu_seconds=cpu, states=rows)
    Path(f"result-{name}.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(f"Completed {name} rows={count} cpu_seconds={cpu:.2f}", flush=True)
    return summary


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, asset in ASSETS.items():
        assert hashlib.sha256(asset.read_bytes()).hexdigest() == request[key], asset
    cohort = sys.argv[2]
    cases = [evaluate(*case) for case in scopes(cohort)]
    rows = [row for case in cases for row in case["states"]]
    report = dict(cohort=cohort, states=len(rows), eligible=sum(any(row["counts"]) for row in rows),
                  alternatives=sum(sum(row["counts"]) for row in rows),
                  base_points=mean((row["baseline"] + 1) / 2 for row in rows),
                  ceiling=mean((max(row["best"]) + 1) / 2 for row in rows),
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    Path("late-contact-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
