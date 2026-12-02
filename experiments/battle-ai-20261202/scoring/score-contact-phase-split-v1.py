"""Compare late-contact models in matched native RTS Vox battles."""

import csv
import hashlib
import json
import math
import sys
from collections import Counter
from importlib import import_module
from itertools import product
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
contact = import_module("score-adaptive-contact-v1")
WORKER = contact.LAB / "scoring/train_battle_contact_batch_v1.exe"
FIT = contact.LAB / "close-opening/contact-phase-split-v1"
MODES = ("control", "earlier-weights", "shared", "split", "split-regret")
WEIGHTS = {"earlier-weights": contact.LAB / "close-opening/adaptive-contact-live-v1.txt",
           **{mode: FIT / f"{mode}.txt" for mode in MODES[2:]}}
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(),
          "reader": contact.ASSETS["scorer"], "trainer": contact.SCRIPTS / "train_contact_phase.py",
          "training": FIT / "fit-index.json", **WEIGHTS}
START = 20262621


def scopes():
    for approach, deployment in enumerate(("close", "approach")):
        for index, family in enumerate(contact.FAMILIES):
            seed = START + 5 * approach + index
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (index + approach) % 2 != 0, opponent


def evaluate(family, seed, deployment, mixed, opponent, baseline):
    tag = f"{family}-{seed}-{opponent}"
    path = Path(f"phase-live-{tag}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1",
               deployment, "--family", family, "--after-first-shot",
               *[f"--weights={weight}" for weight in (baseline, *WEIGHTS.values())]]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, tag)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {2 * len(MODES)}"
    prefix = "approach" if deployment == "approach" else "generated"
    groups = {"Allied": {}, "Enemy": {}}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            assert row["arena"] == f"{prefix}_{family}_{seed}_00"
            side = groups[row["side"]]
            policy = int(row["policy"])
            assert policy not in side and 0 <= policy < len(MODES)
            action = tuple(json.loads(row["action"]))
            win, score, tick = int(row["win"]), float(row["score"]), int(row["tick"])
            assert win in (-1, 0, 1) and math.isfinite(score)
            assert len(action) == 3 and (action == contact.BASE or action[0] in range(len(contact.ACTIONS)))
            assert tick > 0 or (tick == -1 and action == contact.BASE)
            side[policy] = action, win, score, tick
    rows = []
    for side, policies in groups.items():
        assert set(policies) == set(range(len(MODES))) and policies[0][0] == contact.BASE
        choices = {}
        for action, win, score, tick in policies.values():
            assert (win, score, tick) == choices.setdefault(action, (win, score, tick))
            assert tick == policies[0][-1]
        rows.append(dict(side=side, tick=policies[0][-1],
                         actions=[policies[i][0] for i in range(len(MODES))],
                         outcomes=[policies[i][1] for i in range(len(MODES))]))
    result = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent,
                  cpu_seconds=cpu, table=path.name, states=rows)
    Path(f"result-{tag}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {tag} {2 * len(MODES)} outcomes cpu_seconds={cpu:.2f}", flush=True)
    return result


def summarize(rows, policy):
    outcomes = [state["outcomes"][policy] for state in rows]
    reference = [state["outcomes"][0] for state in rows]
    actions = [state["actions"][policy] for state in rows]
    kinds = (*contact.ACTIONS, "baseline", "paired-route")
    return dict(points=mean((win + 1) / 2 for win in outcomes),
                gains=sum(value > base for value, base in zip(outcomes, reference, strict=True)),
                losses=sum(value < base for value, base in zip(outcomes, reference, strict=True)),
                actions=dict(Counter(kinds[action[0]] for action in actions if action != contact.BASE)))


def paired_by_seed(cases, policy):
    windows = {}
    for case in cases:
        changes = windows.setdefault(case["seed"], [])
        changes.extend((row["outcomes"][policy] - row["outcomes"][0]) / 2 for row in case["states"])
    deltas = [mean(values) for _, values in sorted(windows.items())]
    actual = sum(deltas)
    signs = product((-1, 1), repeat=len(deltas))
    tail = sum(sum(a * b for a, b in zip(deltas, flip, strict=True)) >= actual for flip in signs)
    return dict(delta_points=mean(deltas), seeds=len(deltas), exact_one_sided_p=tail / 2 ** len(deltas))


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    baseline = Path("zero.txt")
    baseline.write_text(",".join(["0"] * contact.FEATURE_COUNT), encoding="ascii")
    cases = [evaluate(*case, baseline) for case in scopes()]
    states = [state for case in cases for state in case["states"]]
    strata = {opponent: [state for c in cases if c["opponent"] == opponent for state in c["states"]]
              for opponent in contact.OPPONENTS}
    strata.update({family: [state for c in cases if c["family"] == family for state in c["states"]]
                   for family in contact.FAMILIES})
    summaries = {mode: summarize(states, index) for index, mode in enumerate(MODES)}
    report = dict(states=len(states), selected_simulations=sum(len(set(s["actions"])) for s in states),
                  split_points=summaries["split"]["points"], policies=summaries,
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases))
    strata_results = {name: {mode: summarize(rows, index) for index, mode in enumerate(MODES)}
                      for name, rows in strata.items()}
    paired = {mode: paired_by_seed(cases, index) for index, mode in enumerate(MODES) if index}
    Path("phase-split-index.json").write_text(
        json.dumps(dict(**report, strata=strata_results, paired=paired, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
