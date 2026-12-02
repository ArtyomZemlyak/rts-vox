#!/usr/bin/env python3
"""Fit a small nonlinear correction to the RTS Vox contact shortlist."""

import argparse
import hashlib
import json
from pathlib import Path
from statistics import median
from time import perf_counter

import numpy as np

import train_contact_expected_pair as expected


WIDTH = 12
PENALTY = .02
HIDDEN_PENALTY = .004


def fit_on_device(batch, initial, torch, device):
    features, available, rewards, mass = (torch.from_numpy(value).to(device) for value in batch)
    anchor = torch.as_tensor(initial, dtype=features.dtype, device=device) / expected.phase.WEIGHT_SCALE
    inputs = features.shape[-1]
    generator = np.random.default_rng(20261202)
    start = generator.normal(0, inputs ** -.5, size=(inputs, WIDTH))
    center = torch.from_numpy(start).to(device).expand(len(initial), -1, -1)
    hidden = center.clone().requires_grad_()
    bias = torch.zeros_like(hidden[:, 0]).requires_grad_()
    output = torch.zeros_like(bias).requires_grad_()
    optimizer = torch.optim.Adam([hidden, bias, output], lr=expected.LEARNING_RATE, foreach=False)
    fixed_score = torch.einsum("saf,rf->rsa", features, anchor)
    second_available = available[:, None, :] & ~torch.eye(available.shape[1], dtype=torch.bool, device=device)
    for _ in range(expected.STEPS):
        optimizer.zero_grad(set_to_none=True)
        activated = (torch.einsum("saf,rfh->rsah", features, hidden) + bias[:, None, None, :]).relu()
        logits = (fixed_score + (activated * output[:, None, None, :]).sum(dim=-1)) / expected.TEMPERATURE
        first = logits.masked_fill(~available, -torch.inf).softmax(dim=-1)
        second = logits[:, :, None, :].masked_fill(~second_available, -torch.inf).softmax(dim=-1)
        score = (first * (second * rewards).sum(dim=-1)).sum(dim=-1)
        penalty = PENALTY * (output.square().sum() + bias.square().sum())
        penalty += HIDDEN_PENALTY * (hidden - center).square().sum()
        (penalty - (mass * score).sum()).backward()
        optimizer.step()

    scale = expected.phase.WEIGHT_SCALE
    banks = [np.rint(value.detach().cpu().numpy() * scale)
             for value in (hidden, bias, output)]
    # Keep both integer matrix products within signed 64-bit range.
    if any(not np.isfinite(bank).all() or (np.abs(bank) > 100_000).any() for bank in banks):
        raise ValueError(f"{device} produced invalid model weights")
    return list(zip(np.asarray(initial, dtype=np.int64), *(bank.astype(np.int64) for bank in banks), strict=True))


def same_models(left, right):
    return all(np.array_equal(a, b) for x, y in zip(left, right, strict=True)
               for a, b in zip(x, y, strict=True))


def fit(batch, initial, benchmark_cuda):
    import torch

    torch.set_num_threads(2)
    devices = ["cpu"]
    if benchmark_cuda and torch.cuda.is_available():
        devices.append("cuda")
    models, timings = {}, {}
    for device in devices:
        models[device] = fit_on_device(batch, initial, torch, device)
        if benchmark_cuda:
            samples = []
            for _ in range(3):
                start = perf_counter()
                repeat = fit_on_device(batch, initial, torch, device)
                samples.append((perf_counter() - start) * 1000)
                if not same_models(models[device], repeat):
                    raise ValueError(f"{device} produced non-repeatable integer weights")
            timings[device] = median(samples)
    parity = same_models(models["cpu"], models["cuda"]) if "cuda" in models else None
    device = "cuda" if "cuda" in models and timings["cuda"] < timings["cpu"] else "cpu"
    return models[device], models.get("cpu") if device == "cuda" else models.get("cuda"), dict(
        device=device, coefficient_parity=parity, warmed_median_ms=timings)


def rank(options, model):
    if not options:
        return []
    actions = sorted(options)
    inputs = np.array([options[action][0] for action in actions], dtype=np.int64)
    anchor, hidden, bias, output = model
    activation = np.maximum(inputs @ hidden + bias * expected.phase.FEATURE_SCALE, 0)
    values = inputs @ anchor * expected.phase.WEIGHT_SCALE + activation @ output
    order = np.argsort(-values, kind="stable")[:expected.cascade.LIMIT]
    return [actions[index] for index in order]


def evaluate(states, traces, extended, folds, models):
    results = {}
    for (fold, mask), model in zip(folds.items(), models, strict=True):
        if fold == "full":
            continue
        split, label = fold.split("/", 1)
        for state, used_for_fit in zip(states, mask, strict=True):
            if used_for_fit:
                continue
            key = expected.cascade.state_key(state)
            orders = rank(state.options, model)
            choice = expected.select_action(orders, traces[key], extended.get(key))
            gain = 0 if choice is None else state.options[choice][1]
            all_gains = [part[1] for part in state.options.values()]
            results.setdefault(split, []).append(dict(
                held_out=label, family=state.family, seed=state.seed, deployment=state.deployment, opponent=state.opponent,
                side=state.side, baseline=state.baseline, gain=gain, action=choice, shortlist=orders,
                menu_oracle=max([0, *all_gains]), pair_oracle=max([0, *(state.options[o][1] for o in orders)])))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--holdout", type=Path, action="append", default=[])
    parser.add_argument("--selective", action="store_true")
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    states, traces, extended = expected.read_states(args.indices, args.selective)
    folds = expected.trajectory.fitting_folds(states)
    gated = expected.shortlist.gated_states(states, traces)
    batch = next(expected.interactions.regularized_batches(expected.pairwise.build_batches(gated, folds)))
    (anchor,), _ = expected.shortlist.fit([batch], False)
    batch = expected.build_batch(states, traces, extended, folds, False)
    models, other, timing = fit(batch, anchor, args.benchmark_cuda)
    comparisons = expected.evaluate(states, traces, extended, folds, anchor, anchor, False)
    del comparisons["expected-pair-two"]
    comparisons["nonlinear-two"] = evaluate(states, traces, extended, folds, models)
    other_predictions = evaluate(states, traces, extended, folds, other) if other else {}
    for index in args.holdout:
        held, held_traces, held_extended = expected.read_states([index], args.selective)
        if {state.seed for state in held} & {state.seed for state in states}:
            raise ValueError(f"Training and holdout map seeds overlap in {index}")
        split = "diagnostic-" + "-".join(sorted({state.cohort for state in held}))
        if split in comparisons["nonlinear-two"]:
            raise ValueError(f"Repeated diagnostic group {split}")
        mask = {f"{split}/holdout": np.zeros(len(held), dtype=bool)}
        fixed = expected.evaluate(held, held_traces, held_extended, mask, anchor[:1], anchor[:1], False)
        for name in expected.BASELINE_NAMES:
            comparisons[name].update(fixed[name])
        comparisons["nonlinear-two"].update(evaluate(held, held_traces, held_extended, mask, models[:1]))
        if other:
            other_predictions.update(evaluate(held, held_traces, held_extended, mask, other[:1]))

    timing["device_comparison"] = {
        split: dict(states=len(rows),
                    shortlist_changes=sum(set(row["shortlist"]) != set(ref["shortlist"])
                                           for row, ref in zip(rows, other_predictions[split], strict=True)),
                    outcome_changes=sum(row["gain"] != ref["gain"]
                                         for row, ref in zip(rows, other_predictions[split], strict=True)))
        for split, rows in comparisons["nonlinear-two"].items() if split in other_predictions}

    args.out.mkdir(parents=True, exist_ok=True)
    anchor, hidden, bias, output = models[0]
    weights = dict(anchor=anchor.tolist(), hidden=hidden.tolist(), bias=bias.tolist(), output=output.tolist())
    weight_path = args.out / "nonlinear-two.json"
    weight_path.write_text(json.dumps(weights, separators=(",", ":")), encoding="ascii")
    report = dict(states=len(states), selective_states=len(extended), hidden_width=WIDTH, timing=timing,
                  weights_sha256=hashlib.sha256(weight_path.read_bytes()).hexdigest(),
                  index_sha256={str(path): hashlib.sha256(path.read_bytes()).hexdigest()
                                for path in [*args.indices, *args.holdout]},
                  models=expected.summarize(comparisons))
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=comparisons), indent=2), encoding="utf-8")
    print(json.dumps({key: report[key] for key in ("states", "timing", "weights_sha256")}))
    print(json.dumps({name: {split: row["points"] for split, row in groups.items()}
                      for name, groups in report["models"].items()}), flush=True)


if __name__ == "__main__":
    main()
