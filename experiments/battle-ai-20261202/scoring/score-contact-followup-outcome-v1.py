"""Fit complete-outcome models and test their transfer to second RTS orders."""

import hashlib
import json
import sys
from dataclasses import dataclass
from importlib import import_module
from pathlib import Path
from statistics import mean

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
followup = import_module("score-contact-followup-v1")
paired = followup.audit.contact
forecast = paired.forecast
BASE, SCALE, WIDTH = paired.BASE, forecast.phase.FEATURE_SCALE, forecast.interactions.WIDTH
KINDS = (0, 1, 2, 4)
ASSETS = {
    "scorer": Path(__file__).resolve(),
    "followup": Path(followup.__file__).resolve(),
    "shortlist": Path(forecast.shortlist.__file__).resolve(),
    "prior": followup.PRIOR,
    "first_sight": followup.audit.ASSETS["ordinary"],
    "after_shot": followup.contact.LAB / "runs/rts-vox-contact-forecast-exchange-v1/nodes/node_0/forecast-exchange-index.json",
}


@dataclass(frozen=True)
class Order:
    features: list
    score80: float
    outcome: int


@dataclass(frozen=True)
class Battle:
    cohort: str
    family: str
    seed: int
    deployment: str
    opponent: str
    side: str
    orders: dict


def sources():
    path = ASSETS["after_shot"]
    late, traces, _ = forecast.read_states([path], False)
    rows = []
    for state in late:
        identity = forecast.cascade.state_key(state)
        measured = traces[identity]
        orders = {BASE: Order([], measured[BASE][1][-1], state.baseline)}
        for action, (features, gain, _) in state.options.items():
            orders[action] = Order(features, measured[action][1][-1], state.baseline + round(2 * gain))
        rows.append(Battle("after-shot", *identity, orders))
    path = ASSETS["first_sight"]
    index = json.loads(path.read_bytes())
    if index["checkpoints"] != paired.CHECKPOINTS or index["decision_stage"] != "first-sight":
        raise ValueError(f"Unexpected first-contact protocol in {path}")
    for case in index["cases"]:
        for side, labels in paired.read_table(path.parent / case["table"], case).items():
            orders = {action: Order(row.features, row.trajectory[1][-1], row.outcome) for action, row in labels.items()}
            rows.append(Battle("first-sight", *paired.case_key(case), side, orders))
    unique = {(row.family, row.seed, row.deployment, row.opponent, row.side) for row in rows}
    if len(unique) != len(rows) or len(rows) != len(late) + index["states"]:
        raise ValueError("Incomplete or overlapping training cohorts")
    return rows


def observed_feature(value):
    return round(max(-1, min(1, value / 128)) * SCALE)


def features(orders, action):
    kind, first, second = action
    if kind == 4:
        left, right = orders[1, 0, first].features, orders[1, 0, second].features
        route_inputs = forecast.shortlist.pair_features(left, right)
    else:
        route_inputs = [*orders[action].features, *([0] * WIDTH)]
    if len(route_inputs) != 2 * WIDTH:
        raise ValueError("Incorrect order feature width")
    static = [SCALE, *(SCALE * (kind == choice) for choice in KINDS), *route_inputs]
    margin = observed_feature(orders[action].score80 - orders[BASE].score80)
    preview = [margin, observed_feature(orders[BASE].score80),
               *(margin * (kind == choice) for choice in KINDS)]
    return static, [*static, *preview]


def fit(battles, folds):
    states, inputs, targets, weights = [], [], [], []
    for i, battle in enumerate(battles):
        base = battle.orders[BASE].outcome
        actions = sorted(set(battle.orders) - {BASE})
        for action in actions:
            states.append(i)
            inputs.append(features(battle.orders, action))
            targets.append((battle.orders[action].outcome - base) / 2)
            weights.append(1 / len(actions))
    if not states:
        raise ValueError("The training cohorts offered no second orders")
    indices = np.asarray(states)
    origins = np.asarray([battle.cohort for battle in battles])[indices]
    coverage = np.asarray(weights)
    mass = []
    for visible in folds.values():
        fold_mass = coverage * visible[indices]
        for source in sorted(set(origins)):
            regime = origins == source
            count = fold_mass[regime].sum()
            if count > 0:
                fold_mass[regime] *= 80 / count
        mass.append(fold_mass)
    batches = []
    for model in (0, 1):
        x = np.asarray([pair[model] for pair in inputs]) / SCALE
        penalty = np.diag([2] * (1 + len(KINDS)) + [8] * WIDTH + [16] * WIDTH
                          + [12] * (x.shape[1] - (1 + len(KINDS) + 2 * WIDTH)))
        batches.append((x, np.asarray(mass), np.asarray(targets), penalty))
    bank, timing = forecast.shortlist.fit(batches, True)
    return bank, dict(timing, alternatives=len(targets), differing_outcomes=int(np.count_nonzero(targets)))


def value(inputs, weights):
    return sum(a * b for a, b in zip(inputs, weights, strict=True))


def choices(orders, prior, static, gate):
    candidates = sorted(set(orders) - {BASE})
    ordinary = {action: (orders[action].features,) for action in candidates if action[0] != 4}
    fixed = next(iter(forecast.cascade.fixed_rank(ordinary, 1)), BASE)
    default = next(iter(forecast.cascade.ml_rank(ordinary, prior, 1)), BASE)
    pair = min((action for action in candidates if action[0] == 4),
               key=lambda action: (sum(action[1:]), action), default=BASE)
    vectors = {action: features(orders, action) for action in candidates}
    scores = {action: value(data[0], static) for action, data in vectors.items()}
    direct = min((action for action in scores if scores[action] > 0), key=lambda action: (-scores[action], action), default=BASE)

    def rule(action):
        margin = orders[action].score80 - orders[BASE].score80
        return action if round(margin, 6) >= forecast.trajectory.HEURISTIC_MARGIN else BASE

    def fitted(action):
        return action if action != BASE and value(vectors[action][1], gate) > 0 else BASE

    return {
        "continue": (BASE, BASE),
        "fixed-80": (fixed, rule(fixed)),
        "prior-80": (default, rule(default)),
        "pair-80": (pair, rule(pair)),
        "prior-learned-gate": (default, fitted(default)),
        "direct": (BASE, direct),
        "direct-80": (direct, rule(direct)),
        "direct-learned-gate": (direct, fitted(direct)),
    }


def evaluate(battle, prior, static, gate):
    orders = battle.orders
    policies = choices(orders, prior, static, gate)
    return dict(family=battle.family, seed=battle.seed, deployment=battle.deployment, opponent=battle.opponent,
                side=battle.side, source=battle.cohort, baseline=orders[BASE].outcome,
                oracle=max(row.outcome for row in orders.values()),
                policies={name: dict(checked=offer, action=action, outcome=orders[action].outcome)
                          for name, (offer, action) in policies.items()})


def summarize(results):
    return dict(games=len(results), seeds=len({row["seed"] for row in results}),
                oracle=mean((row["oracle"] + 1) / 2 for row in results),
                policies={name: dict(points=mean((row["policies"][name]["outcome"] + 1) / 2 for row in results),
                                     gains=sum(row["policies"][name]["outcome"] > row["baseline"] for row in results),
                                     losses=sum(row["policies"][name]["outcome"] < row["baseline"] for row in results),
                                     forecasts=sum(row["policies"][name]["checked"] != BASE for row in results))
                          for name in results[0]["policies"]})


def load_followup(path):
    index = json.loads(path.read_bytes())
    if any(index[key] != value for key, value in (("delay", followup.DELAY), ("horizon", followup.HORIZON),
                                                   ("followup_horizon", followup.LATE_HORIZON))):
        raise ValueError("The follow-up index uses a different protocol")
    battles = []
    for case in index["cases"]:
        table = path.parent / case["table"]
        if paired.digest(table) != case["sha256"]:
            raise ValueError(f"Follow-up labels differ from the index in {table}")
        prefix = "approach" if case["deployment"] == "approach" else "generated"
        sides, _ = followup.read_labels(table, f"{prefix}_{case['family']}_{case['seed']}_00")
        for side, labels in sides.items():
            orders = {action: Order(row["features"], float(row["preview_score"]), row["outcome"]) for action, row in labels.items()}
            battles.append(Battle("after-accepted-order", *paired.case_key(case), side, orders))
    if len(battles) != index["states"] or len(index["cases"]) != len(list(followup.scopes())):
        raise ValueError("Follow-up evaluation requires the complete external run")
    return battles


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    inputs = dict(ASSETS)
    if request["operation"] == "transfer":
        inputs.update({key: Path(request[key]) for key in ("fit", "followup_index")})
    digests = {key: hashlib.sha256(path.read_bytes()).hexdigest() for key, path in inputs.items()}
    if digests != request["digests"]:
        raise ValueError("The frozen model inputs have changed")
    if request["operation"] == "fit":
        battles = sources()
        groups = np.array([row.seed % 4 for row in battles])
        folds = forecast.trajectory.fitting_folds(battles)
        folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
        (static, gate), timing = fit(battles, folds)
        results = {}
        for (split, visible), a, b in zip(folds.items(), static, gate, strict=True):
            name, _, held_out = split.partition("/")
            if held_out:
                results.setdefault(name, []).extend(evaluate(row, prior, a, b) for row, seen in zip(battles, visible, strict=True) if not seen)
        summary = {split: summarize(rows) for split, rows in results.items()}
        result = dict(assets=digests, training_seeds=sorted({row.seed for row in battles}),
                      static=static[0], gate=gate[0], timing=timing, summary=summary, predictions=results)
        points = summary["seed-group"]["policies"]["direct-learned-gate"]["points"]
        output = "contact-followup-outcome-fit.json"
    elif request["operation"] == "transfer":
        bank = json.loads(inputs["fit"].read_bytes())
        battles = load_followup(inputs["followup_index"])
        if bank["assets"] != {key: digests[key] for key in ASSETS}:
            raise ValueError("Model training used different historical inputs")
        if set(bank["training_seeds"]) & {row.seed for row in battles}:
            raise ValueError("Follow-up transfer overlaps training seeds")
        results = [evaluate(row, prior, bank["static"], bank["gate"]) for row in battles]
        summary = summarize(results)
        result = dict(assets=digests, summary=summary, predictions=results)
        points = summary["policies"]["direct-learned-gate"]["points"]
        output = "contact-followup-outcome-transfer.json"
    else:
        raise ValueError("Unknown follow-up model operation")
    Path(output).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"learned_gate_points": points, "summary": summary}), flush=True)


if __name__ == "__main__":
    main()
