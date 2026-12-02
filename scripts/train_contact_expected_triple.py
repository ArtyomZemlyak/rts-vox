#!/usr/bin/env python3
"""Fit the RTS shortlist to the outcome selected from three forecast orders."""

import argparse
import hashlib
import json
from itertools import combinations
from pathlib import Path

import numpy as np

import train_contact_expected_pair as forecast


LIMIT = 3
MODELS = ("fixed-three", "prior-three", "expected-three")


def build_batch(states, traces, extended, folds):
    eligible = [index for index, state in enumerate(states) if len(state.options) > LIMIT]
    if not eligible:
        raise ValueError("Training needs states with more orders than the forecast budget")
    width = max(len(states[index].options) for index in eligible)
    subsets = list(combinations(range(width), LIMIT))
    features = np.zeros((len(eligible), width, forecast.interactions.WIDTH))
    available = np.zeros((len(eligible), len(subsets)), dtype=bool)
    rewards = np.zeros_like(available, dtype=float)
    families = np.array([states[index].family for index in eligible])
    for row, index in enumerate(eligible):
        state = states[index]
        orders = sorted(state.options)
        key = forecast.cascade.state_key(state)
        short, long = traces[key], extended.get(key)
        features[row, :len(orders)] = [state.options[action][0] for action in orders]
        for column, items in enumerate(subsets):
            if items[-1] >= len(orders):
                continue
            choice = forecast.select_action(tuple(orders[item] for item in items), short, long)
            rewards[row, column] = state.options[choice][1] if choice is not None else 0
            available[row, column] = True

    mass = np.zeros((len(folds), len(eligible)))
    for row, mask in enumerate(folds.values()):
        training = mask[eligible]
        for family in set(families[training]):
            members = training & (families == family)
            mass[row, members] = 1 / members.sum()
        mass[row] /= max(1, mass[row].sum())
    return features / forecast.phase.FEATURE_SCALE, np.array(subsets), available, rewards, mass


def fit_on_device(batch, initial, torch, device):
    inputs, subsets, available, rewards, mass = (torch.from_numpy(value).to(device) for value in batch)
    anchor = torch.as_tensor(initial, dtype=inputs.dtype, device=device) / forecast.phase.WEIGHT_SCALE
    weights = anchor.clone().requires_grad_()
    optimizer = torch.optim.Adam([weights], lr=forecast.LEARNING_RATE, foreach=False)
    for _ in range(forecast.STEPS):
        optimizer.zero_grad(set_to_none=True)
        logits = torch.einsum("saf,rf->rsa", inputs, weights) / forecast.TEMPERATURE
        subset_logits = logits[:, :, subsets].sum(dim=-1)
        distribution = subset_logits.masked_fill(~available, -torch.inf).softmax(dim=-1)
        reward = (distribution * rewards).sum(dim=-1)
        loss = -(mass * reward).sum() + forecast.PENALTY * (weights - anchor).square().sum()
        loss.backward()
        optimizer.step()
    result = weights.detach().cpu().numpy()
    if not np.isfinite(result).all():
        raise ValueError(f"Non-finite {device} coefficients")
    return np.rint(result * forecast.phase.WEIGHT_SCALE).astype(int).tolist()


def evaluate(states, traces, extended, folds, prior, bank):
    results = {name: {} for name in MODELS}
    for (fold, mask), fitted in zip(folds.items(), bank, strict=True):
        if fold == "full":
            continue
        split, label = fold.split("/", 1)
        for state, used in zip(states, mask, strict=True):
            if used:
                continue
            key = forecast.cascade.state_key(state)
            options = state.options
            lists = (forecast.cascade.fixed_rank(options, LIMIT), forecast.cascade.ml_rank(options, prior, LIMIT),
                     forecast.cascade.ml_rank(options, fitted, LIMIT))
            for name, shortlist in zip(MODELS, lists, strict=True):
                picked = forecast.select_action(shortlist, traces[key], extended.get(key))
                results[name].setdefault(split, []).append(dict(
                    held_out=label, family=state.family, seed=state.seed, deployment=state.deployment,
                    opponent=state.opponent, side=state.side, baseline=state.baseline, action=picked,
                    gain=0 if picked is None else options[picked][1], shortlist=shortlist,
                    menu_oracle=max([0, *(row[1] for row in options.values())]),
                    pair_oracle=max([0, *(options[action][1] for action in shortlist)])))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--prior", type=Path, required=True)
    parser.add_argument("--holdout", type=Path, action="append", default=[])
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    prior = list(map(int, args.prior.read_text(encoding="ascii").strip().split(",")))
    if len(prior) != forecast.interactions.WIDTH:
        raise ValueError("Expected the native shared shortlist weights")
    states, traces, extended = forecast.read_states(args.indices, True)
    folds = forecast.trajectory.fitting_folds(states)
    groups = np.array([state.seed % 4 for state in states])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    batch = build_batch(states, traces, extended, folds)
    bank, timing = forecast.fit(batch, [prior] * len(folds), args.benchmark_cuda, trainer=fit_on_device)
    results = evaluate(states, traces, extended, folds, prior, bank)
    for index in args.holdout:
        held, measured, long = forecast.read_states([index], True)
        if {state.seed for state in held} & {state.seed for state in states}:
            raise ValueError("Training and holdout map seeds overlap")
        cohort = "-".join(sorted({state.cohort for state in held}))
        label = f"diagnostic-{cohort}"
        if label in results[MODELS[0]]:
            raise ValueError(f"Repeated holdout {cohort}")
        masks = {f"{label}/holdout": np.zeros(len(held), dtype=bool)}
        for name, groups in evaluate(held, measured, long, masks, prior, bank[:1]).items():
            results[name].update(groups)

    coefficients = bank[0]
    if not any(coefficients) or max(map(abs, coefficients)) > 1_000_000:
        raise ValueError("Learned coefficients exceed native bounds")
    args.out.mkdir(parents=True, exist_ok=True)
    weights = args.out / "expected-three.txt"
    weights.write_text(",".join(map(str, coefficients)), encoding="ascii")
    report = dict(states=len(states), multi_order_states=len(batch[0]), timing=timing, coefficients=coefficients,
                  models=forecast.summarize(results), predictions=results,
                  digests={str(path): hashlib.sha256(path.read_bytes()).hexdigest()
                           for path in (args.prior, *args.indices, *args.holdout, weights)})
    (args.out / "fit-index.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({name: {split: row["points"] for split, row in groups.items()}
                      for name, groups in report["models"].items()}), flush=True)
    print(json.dumps(timing), flush=True)


if __name__ == "__main__":
    main()
