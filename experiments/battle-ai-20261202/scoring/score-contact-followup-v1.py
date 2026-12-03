"""Label the second RTS order on the trajectory produced by a real first order."""

import csv
import hashlib
import json
import math
import sys
from decimal import Decimal
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
slots = import_module("score-contact-forecast-paired-slot-v1")
audit = import_module("score-contact-decision-gaps-v1")
contact, budget = slots.contact, slots.budget
WORKER = contact.LAB / "scoring/train_battle_contact_followup_v1.exe"
PRIOR = slots.PRIOR
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "prior": PRIOR,
          "scorer": Path(__file__).resolve(), "budget": Path(budget.__file__).resolve(),
          "reader": Path(contact.__file__).resolve(), "shared": Path(audit.contact.__file__)}
MODES = ("early-three", "early-two", "followup-fixed", "followup-learned", "followup-pair")
DELAY = 40
HORIZON = 160
LATE_HORIZON = HORIZON // 2
WORK_LIMIT = 4 * HORIZON


def scopes():
    for distance, deployment in enumerate(("close", "approach")):
        for i, family in enumerate(contact.FAMILIES):
            seed = 20263681 + distance * len(contact.FAMILIES) + i
            for opponent in contact.OPPONENTS:
                yield family, seed, deployment, (i + distance) % 2 == 0, opponent


def read_labels(raw, expected_arena, *, recorded_policy=False):
    states = {"Allied": {}, "Enemy": {}}
    checks = {}
    with raw.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            side = row["side"]
            action = tuple(json.loads(row["action"]))
            first = tuple(json.loads(row["first_action"]))
            first_tick, tick = int(row["first_tick"]), int(row["tick"])
            work = tuple(json.loads(row["first_work"]))
            static, context = (json.loads(row[name]) for name in ("features", "context"))
            preview_ticks = int(row["preview_ticks"])
            preview_score = Decimal(row["preview_score"])
            outcome, score = int(row["win"]), float(row["score"])
            assert row["arena"] == expected_arena and side in states
            assert len(action) == len(first) == 3 and action not in states[side]
            assert (action == contact.BASE or action[0] in (0, 1, 2, 4)) and all(type(x) is int and x >= 0 for x in action)
            assert (first == contact.BASE or first[0] in (0, 1, 2)
                    or (recorded_policy and first[0] == 4 and first[1] < first[2]))
            assert all(type(x) is int and x >= 0 for x in first)
            assert len(work) == 5 and all(type(x) is int and x >= 0 for x in work)
            assert work[1] == work[3] == 0 and work[4] <= 2 and sum(work[:3]) <= 3 * HORIZON
            assert recorded_policy or first != contact.BASE or tick == -1
            assert tick >= first_tick + DELAY if tick >= 0 else action == contact.BASE
            assert 0 <= preview_ticks <= LATE_HORIZON and (tick >= 0 or preview_ticks == 0)
            assert outcome in (-1, 0, 1) and math.isfinite(score) and preview_score.is_finite()
            assert len(static) == audit.contact.forecast.phase.FEATURE_COUNT
            assert len(static) + len(context) == audit.contact.forecast.phase.CONTEXT_FEATURE_COUNT
            assert all(type(x) is int and abs(x) <= contact.FEATURE_SCALE for x in (*static, *context))
            identity = (first_tick, first, work, tick)
            assert checks.setdefault(side, identity) == identity
            states[side][action] = dict(outcome=outcome, score=score, preview_score=preview_score,
                                       preview_ticks=preview_ticks, features=audit.contact.forecast.interactions.expand(static + context))
    for side, labels in states.items():
        assert contact.BASE in labels
        for kind, first, second in labels:
            if kind == 4:
                assert first < second and (1, 0, first) in labels and (1, 0, second) in labels, side
    return states, checks


def choose_late(labels, weights):
    base = labels[contact.BASE]
    ordinary = {action: (row["features"],) for action, row in labels.items() if action[0] in (0, 1, 2)}
    cascade = audit.contact.forecast.cascade
    fixed = next(iter(cascade.fixed_rank(ordinary, 1)), None)
    learned = next(iter(cascade.ml_rank(ordinary, weights, 1)), None)
    pair = min((action for action in labels if action[0] == 4), key=lambda action: (sum(action[1:]), action), default=None)
    result = []
    for candidate in (fixed, learned, pair):
        if candidate is None:
            result.append((contact.BASE, base["outcome"], (0, 0, 0)))
            continue
        row = labels[candidate]
        accepted = row["preview_score"] - base["preview_score"] >= audit.contact.forecast.trajectory.HEURISTIC_MARGIN
        result.append((candidate if accepted else contact.BASE, (row if accepted else base)["outcome"],
                       (base["preview_ticks"], row["preview_ticks"], 1)))
    return result


def evaluate(scope, weights, *, verify_replay=False):
    family, seed, deployment, mixed, opponent = scope
    name = f"followup-{family}-{seed}-{opponent}"
    raw = Path(f"{name}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--expanded-menu", f"--forecast-ticks={HORIZON}",
               "--forecast-limit=2", f"--weights={PRIOR}", f"--followup-after-order={DELAY}"]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, label_cpu = contact.run_worker(command, name, threads=2)
    prefix = "approach" if deployment == "approach" else "generated"
    labels, identities = read_labels(raw, f"{prefix}_{family}_{seed}_00")
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, labels.values()))}"
    options = dict(worker=WORKER, statistics=True, threads=2, after_shot=False, horizon=HORIZON)
    early_three, control_cpu = budget.forecast(scope, "followup-early-three",
                                               ("--forecast-limit=3", f"--weights={PRIOR}"), **options)
    if verify_replay:
        early_two, _ = budget.forecast(scope, "followup-early-two",
                                       ("--forecast-limit=2", f"--weights={PRIOR}"), **options)
        comparison = Path(f"forecast-followup-early-two-{family}-{seed}-{opponent}.tsv")
        with comparison.open(newline="", encoding="utf-8") as file:
            scores = {row["side"]: float(row["score"]) for row in csv.DictReader(file, delimiter="\t")}
    states = []
    for side, orders in labels.items():
        first_tick, first, first_work, second_tick = identities[side]
        base = orders[contact.BASE]
        control = early_three[side]
        assert control["tick"] == first_tick and control["work"][4] <= 3
        if verify_replay:
            first_only = early_two[side]
            assert (first_tick, first, tuple(first_work), base["outcome"]) == (
                first_only["tick"], first_only["action"], tuple(first_only["work"]), first_only["outcome"])
            assert base["score"] == scores[side], (scope, side, base["score"], scores[side])
        late = choose_late(orders, weights)
        work = [control["work"], first_work]
        work.extend((first_work[0] + until, 0, first_work[2] + ticks, 0, first_work[4] + crossed)
                    for _, _, (until, ticks, crossed) in late)
        assert all(sum(counts[:3]) <= WORK_LIMIT and counts[4] <= 3 for counts in work)
        states.append(dict(side=side, tick=first_tick, followup_tick=second_tick, actions=[control["action"], first, *[action for action, _, _ in late]],
                           outcomes=[control["outcome"], base["outcome"], *[win for _, win, _ in late]], work=work,
                           labels=len(orders) - 1, oracle=max(row["outcome"] for row in orders.values())))
    case = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=states,
                table=raw.name, sha256=hashlib.sha256(raw.read_bytes()).hexdigest(),
                cpu_seconds={"labels": label_cpu, "early-three": control_cpu})
    print(f"Completed {name} cpu_seconds={label_cpu + control_cpu:.2f}", flush=True)
    return case


def summarize(cases):
    rows = [row for case in cases for row in case["states"]]
    return dict(states=len(rows), first_orders=sum(row["actions"][1] != contact.BASE for row in rows),
                followup_deadlines=sum(row["followup_tick"] >= 0 for row in rows), labels=sum(row["labels"] for row in rows),
                oracle=mean((row["oracle"] + 1) / 2 for row in rows),
                oracle_gains=sum(row["oracle"] > row["outcomes"][1] for row in rows),
                policies={name: dict(points=mean((row["outcomes"][i] + 1) / 2 for row in rows),
                                     work_ticks=sum(sum(row["work"][i][:3]) for row in rows))
                          for i, name in enumerate(MODES)})


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    assert {key: hashlib.sha256(path.read_bytes()).hexdigest() for key, path in ASSETS.items()} == frozen
    weights = tuple(map(int, PRIOR.read_text(encoding="ascii").strip().split(",")))
    cases = [evaluate(scope, weights) for scope in scopes()]
    summary = summarize(cases)
    result = dict(assets=frozen, **summary, cases=cases, horizon=HORIZON, followup_horizon=LATE_HORIZON,
                  delay=DELAY, work_limit=WORK_LIMIT)
    Path("contact-followup-index.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"followup_points": summary["policies"]["followup-learned"]["points"], **summary}), flush=True)


if __name__ == "__main__":
    main()
