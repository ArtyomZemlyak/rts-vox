#!/usr/bin/env python3
"""Train and check an external policy that switches tactics in RTS Vox skirmishes."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import csv
from dataclasses import dataclass
from itertools import product
import json
from pathlib import Path
import random

import numpy as np
import torch
from torch import nn

import ml_lab_events as lab
from battle_opening_env import BattleTacticsEnv, SIDES, STAGE
from battle_tactics_policy import (
    DEPLOYMENTS, HIDDEN, POLICY_VERSION, PortablePolicy, arena_cases, export_policy, verification_seed,
)
from train_battle_meta_rl import sha256

VERIFY = "seeded_verify"


class ActorCritic(nn.Module):
    def __init__(self, features, actions):
        super().__init__()
        self.encoder = nn.Sequential(nn.Linear(features, HIDDEN), nn.Tanh(),
                                     nn.Linear(HIDDEN, HIDDEN), nn.Tanh())
        self.actor = nn.Linear(HIDDEN, actions)
        self.critic = nn.Linear(HIDDEN, 1)
        with torch.no_grad():
            self.actor.weight.zero_()
            self.actor.bias.zero_()
            self.actor.bias[0] = 0.25

    def forward(self, states):
        encoded = self.encoder(states)
        return self.actor(encoded), self.critic(encoded).squeeze(-1)


@dataclass(frozen=True)
class Trial:
    case: tuple
    side: str
    opponent: str = "Rules"
    candidate: str = "candidate"


def chunks(items, size):
    for offset in range(0, len(items), size):
        yield items[offset:offset + size]


@torch.no_grad()
def choose(model, observations, *, explore):
    if isinstance(model, PortablePolicy):
        return [(action, 0.0, 0.0) for action in model.actions(observations)]
    device = next(model.parameters()).device
    states = torch.as_tensor(np.asarray(observations), device=device)
    logits, values = model(states)
    log_probs = logits.log_softmax(dim=1)
    actions = torch.multinomial(log_probs.exp(), 1).squeeze(1) if explore else logits.argmax(dim=1)
    selected = log_probs.gather(1, actions[:, None]).squeeze(1)
    return list(zip(actions.tolist(), selected.tolist(), values.tolist(), strict=True))


def play(executor, envs, trials, policy, *, frozen=None, round_number=None, seed=None, stop=None):
    explore = round_number is not None
    traces = [[] for _ in trials]
    results = [None] * len(trials)

    def reset(index):
        trial = trials[index]
        options = dict(case=trial.case)
        if explore:
            options.update(candidate_side=trial.side, round=round_number,
                           opponent="Прошлая политика" if trial.opponent == "frozen" else "Обычные правила")
        return index, envs[index].reset(seed=seed, options=options)[0]

    states = dict(executor.map(reset, range(len(trials))))
    while states:
        if stop is not None and stop.exists():
            raise KeyboardInterrupt
        indices = list(states)
        commands = {index: dict.fromkeys(SIDES, 0) for index in indices}
        learners = [index for index in indices if trials[index].candidate == "candidate"]
        details = {}
        if learners:
            batch = choose(policy, [states[index][trials[index].side] for index in learners], explore=explore)
            for index, (action, log_prob, value) in zip(learners, batch, strict=True):
                commands[index][trials[index].side] = action
                details[index] = action, log_prob, value
        opponents = [index for index in indices if trials[index].opponent == "frozen"]
        if opponents:
            sides = ["red" if trials[index].side == "blue" else "blue" for index in opponents]
            batch = choose(frozen, [states[index][side] for index, side in zip(opponents, sides, strict=True)],
                           explore=True)
            for index, side, (action, _, _) in zip(opponents, sides, batch, strict=True):
                commands[index][side] = action

        def step(index):
            return index, envs[index].step(commands[index])

        for index, (observation, reward, terminated, truncated, info) in executor.map(step, indices):
            side = trials[index].side
            if truncated[side]:
                raise RuntimeError("The simulator truncated a tactical match")
            if explore:
                traces[index].append((states[index][side], *details[index], reward[side]))
            if terminated[side]:
                results[index] = info[side]
                del states[index]
            else:
                states[index] = observation
    return results, traces


def fit(policy, optimizer, traces):
    samples = []
    for trace in traces:
        future_value, advantage = 0.0, 0.0
        for state, action, prob, value, reward in reversed(trace):
            delta = reward + 0.99 * future_value - value
            advantage = delta + 0.99 * 0.95 * advantage
            samples.append((state, action, prob, advantage, value + advantage))
            future_value = value
    states, actions, old_probs, advantages, targets = zip(*samples, strict=True)
    device = next(policy.parameters()).device
    states = torch.as_tensor(np.asarray(states), device=device)
    actions = torch.tensor(actions, dtype=torch.long, device=device)
    old_probs, advantages, targets = [torch.tensor(values, dtype=torch.float32, device=device)
                                      for values in (old_probs, advantages, targets)]
    advantages = (advantages - advantages.mean()) / advantages.std(unbiased=False).clamp_min(1e-6)
    loss_sum = torch.zeros((), device=device)
    batches = 0
    for _ in range(4):
        for batch in torch.randperm(len(samples), device=device).split(64):
            logits, values = policy(states[batch])
            log_probs = logits.log_softmax(dim=1)
            log_action = log_probs.gather(1, actions[batch, None]).squeeze(1)
            ratio = (log_action - old_probs[batch]).exp()
            policy_gain = torch.minimum(ratio * advantages[batch], ratio.clamp(0.8, 1.2) * advantages[batch])
            entropy = -(log_probs.exp() * log_probs).sum(dim=1).mean()
            loss = -policy_gain.mean() + 0.5 * (values - targets[batch]).square().mean() - 0.01 * entropy
            optimizer.zero_grad(set_to_none=True)
            loss.backward()
            nn.utils.clip_grad_norm_(policy.parameters(), 0.5, error_if_nonfinite=True)
            optimizer.step()
            loss_sum += loss.detach()
            batches += 1
    return (loss_sum / batches).item(), len(samples)


def policy_settings(env, worker, packs):
    return {
        "version": POLICY_VERSION, "features": env.observation_space("blue").shape[0],
        "actions": int(env.action_space("blue").n), "layout": env.observation_layout,
        "decision_ticks": env.decision_ticks, "worker_sha256": sha256(worker),
        "packs_sha256": [sha256(pack) for pack in packs],
    }


def save_checkpoint(path, model, settings, round_number, train_seed, train_seed_count):
    temporary = path.with_suffix(".tmp")
    torch.save(dict(settings=settings, round=round_number, train_seed=train_seed,
                    train_seed_count=train_seed_count, model=model.state_dict()), temporary)
    temporary.replace(path)


def load_checkpoint(path, model, settings):
    saved = torch.load(path, map_location="cpu", weights_only=True)
    if saved.get("settings") != settings:
        raise ValueError("The checkpoint's worker, observation layout, packs or decision interval differ")
    model.load_state_dict(saved["model"])
    return saved


def verify(executor, envs, policy, cases, directory):
    trials = [Trial(case, side, candidate=candidate)
              for case, side, candidate in product(cases, SIDES, ("rules", "candidate"))]
    lab.stage(VERIFY, "Обычные правила и обученная политика на одних новых аренах",
              len(trials), directory=directory)
    lab.emit("generation", stage=VERIFY, step=0, count=len(trials), objective="score", directory=directory)
    lab.emit("match_plan", stage=VERIFY, step=0, count=len(trials), directory=directory)
    rows = []
    for cohort in chunks(trials, len(envs)):
        results, _ = play(executor, envs, cohort, policy, stop=directory / "stop.request")
        for trial, result in zip(cohort, results, strict=True):
            side = "Allied" if trial.side == "blue" else "Enemy"
            row = dict(id=trial.candidate, arena=result["arena"], side=side, opponent="Rules",
                       outcome=result["outcome"], score=result["score"])
            lab.emit("match", stage=VERIFY, step=0, split="HOLDOUT_UNSEEN", directory=directory, **row)
            rows.append(dict(**row, seed=trial.case[0], end_hash=result["end_hash"]))
    path = directory / "paired-verification.csv"
    with path.open("w", newline="", encoding="utf-8") as file:
        table = csv.DictWriter(file, fieldnames=rows[0].keys())
        table.writeheader()
        table.writerows(rows)
    summaries = {}
    for candidate in ("rules", "candidate"):
        results = [row for row in rows if row["id"] == candidate]
        summaries[candidate] = dict(
            matches=len(results), wins=sum(row["outcome"] > 0 for row in results),
            draws=sum(row["outcome"] == 0 for row in results),
            score=sum(row["score"] for row in results) / len(results),
        )
    baseline, model = summaries["rules"], summaries["candidate"]
    lab.metrics(VERIFY, len(rows), directory=directory, baseline=baseline["score"], final_score=model["score"],
                holdout_win_rate=(model["wins"] + model["draws"] / 2) / model["matches"])
    artifact(path, "Парное сравнение с правилами", VERIFY, len(rows), directory)
    return summaries


def artifact(path, label, stage, step, directory):
    lab.emit("artifact", directory=directory, path=path.relative_to(directory).as_posix(),
             label=label, stage=stage, step=step, kind="report")


def run(args):
    torch.set_num_threads(1)
    torch.manual_seed(args.seed)
    rng = random.Random(args.seed)
    directory = args.run_dir.resolve()
    common = dict(decision_ticks=args.decision_ticks, observation="roster", mixed_armies=True)
    reporter = BattleTacticsEnv(args.worker, args.packs, run_dir=directory,
                                record_every=args.watch_every, **common)
    envs = [reporter]
    status, message = "complete", "Самоигра и проверка завершены"
    try:
        first = next(arena_cases(reporter.families, args.seed, 0, 1))
        reporter.reset(seed=args.seed, options={"case": first})
        settings = policy_settings(reporter, args.worker, args.packs)
        policy = ActorCritic(settings["features"], settings["actions"]).to(args.device)
        layouts_per_seed = len(reporter.families) * len(DEPLOYMENTS)
        train_seed_count = (args.rounds * args.battles_per_round + layouts_per_seed - 1) // layouts_per_seed
        trained_seed = args.seed
        if args.evaluate is not None:
            if args.evaluate.suffix.lower() == ".json":
                policy = PortablePolicy(args.evaluate, settings)
                trained_seed, train_seed_count = policy.train_seed, policy.train_seed_count
            else:
                saved = load_checkpoint(args.evaluate, policy, settings)
                trained_seed, train_seed_count = saved["train_seed"], saved["train_seed_count"]
        verify_seed = None if args.train_only else verification_seed(
            trained_seed, train_seed_count, args.verify_seed, args.verify_cases, layouts_per_seed
        )

        manifest_path = directory / "run.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        manifest["packages"]["torch"] = torch.__version__
        manifest["parameters"].update(algorithm="PPO", device=args.device, rounds=args.rounds,
                                      battles_per_round=args.battles_per_round, workers=args.workers,
                                      verify_seed=verify_seed, verify_cases=args.verify_cases)
        staging = manifest_path.with_suffix(".tmp")
        staging.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        staging.replace(manifest_path)
        frozen_packs = [directory / item["snapshot"] for item in manifest["parameters"]["tactics"]]
        if settings["packs_sha256"] != [sha256(pack) for pack in frozen_packs]:
            raise ValueError("The tactical packs changed before the workers could be initialized")
        for _ in range(args.workers - 1):
            envs.append(BattleTacticsEnv(args.worker, frozen_packs, **common))
        with ThreadPoolExecutor(max_workers=args.workers) as executor:
            if args.evaluate is None:
                lab.stage(STAGE, "Политика учится менять тактику по ходу боя", args.rounds, directory=directory)
                frozen = ActorCritic(settings["features"], settings["actions"]).to(args.device)
                frozen.load_state_dict(policy.state_dict())
                optimizer = torch.optim.Adam(policy.parameters(), lr=3e-4)
                for round_number in range(1, args.rounds + 1):
                    start = (round_number - 1) * args.battles_per_round
                    cases = arena_cases(reporter.families, args.seed, start, args.battles_per_round)
                    sides = [SIDES[(slot + round_number) % 2] for slot in range(args.battles_per_round)]
                    rng.shuffle(sides)
                    trials = [Trial(case, side, "Rules" if (slot + round_number) % 2 else "frozen")
                              for slot, (case, side) in enumerate(zip(cases, sides, strict=True))]
                    lab.emit("match_plan", stage=STAGE, step=round_number, count=len(trials), directory=directory)
                    results, traces = [], []
                    for cohort in chunks(trials, len(envs)):
                        batch, steps = play(executor, envs, cohort, policy, frozen=frozen,
                                            round_number=round_number, stop=directory / "stop.request")
                        for offset, (trial, result) in enumerate(zip(cohort, batch, strict=True)):
                            if offset == 0:
                                # The observed battle already came from the environment.
                                continue
                            side = "Allied" if trial.side == "blue" else "Enemy"
                            opponent = "Прошлая политика" if trial.opponent == "frozen" else "Обычные правила"
                            lab.emit("match", stage=STAGE, step=round_number, directory=directory,
                                     id=f"round-{round_number}-battle-{len(results) + offset + 1}",
                                     arena=result["arena"], side=side, opponent=opponent,
                                     outcome=result["outcome"], score=result["score"])
                        results.extend(batch)
                        traces.extend(steps)
                    frozen.load_state_dict(policy.state_dict())
                    loss, decisions = fit(policy, optimizer, traces)
                    mean_reward = sum(result["outcome"] for result in results) / len(results)
                    lab.metrics(STAGE, round_number, directory=directory, battle_reward=mean_reward,
                                battle_score=sum(result["score"] for result in results) / len(results),
                                win_rate=(mean_reward + 1) / 2)
                    print(json.dumps(dict(round=round_number, battles=len(results), decisions=decisions,
                                          mean_reward=mean_reward, loss=loss)), flush=True)
                    path = directory / f"policy-{round_number:04d}.pt"
                    save_checkpoint(path, policy, settings, round_number, trained_seed, train_seed_count)
                    artifact(path, f"Политика · раунд {round_number}", STAGE, round_number, directory)
                load_checkpoint(path, policy, settings)
                exported = directory / "policy.json"
                export_policy(exported, policy, settings, trained_seed, train_seed_count)
                artifact(exported, "Переносимая боевая политика", STAGE, args.rounds, directory)
                if args.train_only:
                    status, message = "complete", "Политика сохранена для внешней проверки"
                    return
                policy = PortablePolicy(exported, settings)

            verifiers = envs[1:]
            if not verifiers:
                evaluator = BattleTacticsEnv(args.worker, frozen_packs, **common)
                envs.append(evaluator)
                verifiers = [evaluator]
            cases = list(arena_cases(reporter.families, verify_seed, 0, args.verify_cases))
            print(json.dumps({"verification": verify(executor, verifiers, policy, cases, directory)}), flush=True)
    except KeyboardInterrupt:
        status, message = "cancelled", "Самоигра остановлена"
        raise
    except BaseException as error:
        status, message = "failed", str(error) or type(error).__name__
        raise
    finally:
        for env in reversed(envs):
            env.close(status=status, message=message)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--run-dir", type=Path, required=True)
    parser.add_argument("--seed", type=int, default=20261206)
    parser.add_argument("--verify-seed", type=int)
    parser.add_argument("--verify-cases", type=int, default=12)
    parser.add_argument("--rounds", type=int, default=8)
    parser.add_argument("--battles-per-round", type=int, default=12)
    parser.add_argument("--workers", type=int, choices=range(1, 5), default=2)
    parser.add_argument("--decision-ticks", type=int, default=80)
    parser.add_argument("--watch-every", type=int, default=6)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--evaluate", type=Path, help="Check a frozen policy on new arenas")
    parser.add_argument("--train-only", action="store_true", help="Export the policy for a separate scorer")
    parser.add_argument("packs", type=Path, nargs="+")
    args = parser.parse_args()
    if not 0 <= args.seed < 2**63 or (args.verify_seed is not None and not 0 <= args.verify_seed < 2**63):
        parser.error("Seeds must be nonnegative and smaller than 2^63")
    if min(args.verify_cases, args.rounds, args.battles_per_round) < 1:
        parser.error("Verification cases, rounds and battles per round must be positive")
    if args.train_only and args.evaluate is not None:
        parser.error("--train-only and --evaluate are mutually exclusive")
    if args.device == "cuda" and not torch.cuda.is_available():
        parser.error("CUDA is unavailable in this PyTorch installation")
    try:
        run(args)
    except KeyboardInterrupt:
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
