#!/usr/bin/env python3
"""Train and check an external policy that switches tactics in RTS Vox skirmishes."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import csv
from dataclasses import dataclass
from itertools import product
import json
import math
from pathlib import Path
import random

import numpy as np
import torch
from torch import nn

import battle_tactics_warmup as warmup
import ml_lab_events as lab
from battle_opening_env import BattleTacticsEnv, PROBE_STAGE, SIDES, STAGE, VERIFY_STAGE as VERIFY
from battle_tactics_policy import (
    DEPLOYMENTS, HIDDEN, POLICY_VERSION, PortablePolicy, arena_cases, export_policy, verification_seed,
)
from train_battle_meta_rl import sha256

class ActorCritic(nn.Module):
    def __init__(self, features, actions):
        super().__init__()
        self.encoder = nn.Sequential(nn.Linear(features, HIDDEN), nn.Tanh(),
                                     nn.Linear(HIDDEN, HIDDEN), nn.Tanh())
        self.actor = nn.Linear(HIDDEN, actions)
        self.critic = nn.Sequential(nn.Linear(features, HIDDEN), nn.Tanh(),
                                    nn.Linear(HIDDEN, HIDDEN), nn.Tanh(),
                                    nn.Linear(HIDDEN, 1))
        with torch.no_grad():
            self.actor.weight.zero_()
            self.actor.bias.zero_()
            self.actor.bias[0] = 0.25

    def forward(self, states):
        return self.actor(self.encoder(states)), self.critic(states).squeeze(-1)


@dataclass(frozen=True)
class Trial:
    case: tuple
    side: str
    opponent: str = "Rules"
    candidate: str = "candidate"
    pair: int | None = None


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
        elif index == 0 and trial.pair is not None:
            options.update(candidate_side=trial.side, verification=(trial.pair, trial.candidate))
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
            probability_bps = round(10_000 * math.exp(details[index][1])) if explore and index == 0 else None
            return index, envs[index].step(commands[index], sampled_probability_bps=probability_bps)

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


def probe_rollout(env, case, stop, pulse=None, *, broadcast=False):
    options = dict(case=case)
    if broadcast:
        options.update(candidate_side="blue", warmup_probe=0 if pulse is None else pulse[2])
    elif env.run_dir is not None:
        options["warmup_probe"] = False
    observed, infos = env.reset(seed=case[0], options=options)
    states = {}
    window = 0
    while True:
        if stop.exists():
            raise KeyboardInterrupt
        if window in warmup.PROBE_WINDOWS:
            states[window] = (infos["blue"]["tick"], np.stack([observed[side] for side in SIDES]))
        choices = dict.fromkeys(SIDES, 0)
        if pulse is not None and window == pulse[0]:
            choices[pulse[1]] = pulse[2]
        observed, _, done, truncated, infos = env.step(choices)
        if any(truncated.values()):
            raise RuntimeError("The simulator truncated a tactical probe")
        if done["blue"]:
            return states, infos
        window += 1


def paired_examples(env, case, stop, *, broadcast=False):
    # One fully played Rules control provides both perspectives at both windows.
    states, control = probe_rollout(env, case, stop, broadcast=broadcast)
    samples, comparisons = [], []
    for window, (tick, observations) in states.items():
        for index, side in enumerate(SIDES):
            before = control[side]
            ranked = [0.0]
            for action in range(1, env.action_space(side).n):
                branch, results = probe_rollout(env, case, stop, (window, side, action),
                                                broadcast=broadcast and (window, side, action) == (0, "blue", 1))
                same_tick, same_obs = branch[window]
                if same_tick != tick or not np.array_equal(same_obs, observations):
                    raise RuntimeError("The alternate action did not start at the control observation")
                after = results[side]
                score_delta = after["score"] - before["score"]
                # The match result takes precedence over the secondary battle score.
                secondary = np.clip(score_delta / 200, -1.0, 1.0) if abs(score_delta) >= 25 else 0
                ranked.append(2 * (after["outcome"] - before["outcome"]) + 0.25 * secondary)
                comparisons.append(dict(case=case, side=side, window=window, tick=tick, action=action,
                                        control_outcome=before["outcome"], alternate_outcome=after["outcome"],
                                        control_score=before["score"], alternate_score=after["score"],
                                        control_hash=before["end_hash"], alternate_hash=after["end_hash"]))
            regrets = np.asarray(ranked, dtype=np.float32)
            if np.ptp(regrets) > 0:
                samples.append((observations[index], regrets.max() - regrets))
    return samples, comparisons


def expected_regret(policy, states, costs):
    logits, _ = policy(states)
    return (logits.softmax(dim=1) * costs).sum(dim=1).mean()


def collect_warmup(executor, envs, cases, settings, directory):
    label = "Сравниваем тактики из одной и той же ситуации"
    lab.stage(PROBE_STAGE, label, len(cases), directory=directory, preview="live", continuous_live=True)
    samples, comparisons = [], []
    stop = directory / "stop.request"

    def probe(job):
        env, case = job
        return paired_examples(env, case, stop, broadcast=case == cases[0])

    finished = 0
    improved = worsened = 0
    for cohort in chunks(cases, len(envs)):
        for batch, rows in executor.map(probe, zip(envs[:len(cohort)], cohort, strict=True)):
            samples.extend(batch)
            comparisons.extend(rows)
            finished += 1
            improved += sum(row["alternate_outcome"] > row["control_outcome"] for row in rows)
            worsened += sum(row["alternate_outcome"] < row["control_outcome"] for row in rows)
            lab.metrics(PROBE_STAGE, finished, directory=directory, tactic_comparisons=len(comparisons),
                        decision_samples=len(samples), improved_outcomes=improved, worsened_outcomes=worsened)

    observations, costs = zip(*samples, strict=True) if samples else ((), ())
    return (
        np.asarray(observations, dtype=np.float32).reshape(-1, settings["features"]),
        np.asarray(costs, dtype=np.float32).reshape(-1, settings["actions"]),
        comparisons,
    )


def warmstart_tactics(policy, data, arenas, directory):
    observations, regrets, comparisons = data
    initial_regret = final_regret = None
    lab.stage("battle_warmup", "Подбор начальных весов по результатам пробных боёв", 1, directory=directory)
    if len(observations):
        device = next(policy.parameters()).device
        states = torch.as_tensor(observations, device=device)
        costs = torch.as_tensor(regrets, device=device)
        stop = directory / "stop.request"
        with torch.no_grad():
            initial_regret = expected_regret(policy, states, costs).item()
        lab.metrics("battle_warmup", 0, directory=directory, loss=initial_regret)
        actor_params = [*policy.encoder.parameters(), *policy.actor.parameters()]
        optimizer = torch.optim.Adam(actor_params, lr=3e-4)
        for _ in range(12):
            if stop.exists():
                raise KeyboardInterrupt
            for batch in torch.randperm(len(states), device=device).split(64):
                logits, _ = policy(states[batch])
                probs = logits.softmax(dim=1)
                log_probs = logits.log_softmax(dim=1)
                entropy = -(probs * log_probs).sum(dim=1).mean()
                loss = (probs * costs[batch]).sum(dim=1).mean() - 0.02 * entropy
                optimizer.zero_grad(set_to_none=True)
                loss.backward()
                nn.utils.clip_grad_norm_(actor_params, 0.5, error_if_nonfinite=True)
                optimizer.step()
        with torch.no_grad():
            final_regret = expected_regret(policy, states, costs).item()
        lab.metrics("battle_warmup", 1, directory=directory, loss=final_regret)
    else:
        lab.metrics("battle_warmup", 1, directory=directory, decision_samples=0)

    summary = dict(arenas=arenas, informative_decisions=len(observations), comparisons=len(comparisons),
                   improved=sum(row["alternate_outcome"] > row["control_outcome"] for row in comparisons),
                   worsened=sum(row["alternate_outcome"] < row["control_outcome"] for row in comparisons),
                   expected_regret_before=initial_regret, expected_regret_after=final_regret)
    path = directory / "paired-warmup.json"
    path.write_text(json.dumps(dict(**summary, rows=comparisons), allow_nan=False) + "\n", encoding="utf-8")
    artifact(path, "Пробные бои · сравнение тактик", "battle_warmup", 1, directory)
    print(json.dumps({"paired_warmup": summary}), flush=True)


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
    lab.replace_with_retry(temporary, path)


def load_checkpoint(path, model, settings):
    saved = torch.load(path, map_location="cpu", weights_only=True)
    if saved.get("settings") != settings:
        raise ValueError("The checkpoint's worker, observation layout, packs or decision interval differ")
    model.load_state_dict(saved["model"])
    return saved


def verify(executor, envs, policy, cases, directory):
    pairs = list(product(cases, SIDES))
    lab.stage(VERIFY, "Модель и обычные правила на одних и тех же новых аренах",
              len(pairs), directory=directory, preview="live", continuous_live=True)
    lab.emit("generation", stage=VERIFY, step=0, count=len(pairs), objective="score", directory=directory)
    lab.emit("match_plan", stage=VERIFY, step=0, count=2 * len(pairs), directory=directory)
    rows = []
    roles = ("rules", "candidate")
    points = dict.fromkeys(roles, 0)
    cohorts = chunks(list(enumerate(pairs, 1)), len(envs))
    for batch_number, cohort in enumerate(cohorts):
        # The observed worker plays both halves of the same pair; other workers still score in parallel.
        direction = -1 if batch_number % 2 else 1
        matches = []
        for role in roles:
            trials = [Trial(case, side, candidate=role, pair=pair) for pair, (case, side) in cohort[::direction]]
            results, _ = play(executor, envs, trials, policy, stop=directory / "stop.request")
            matches.append(list(zip(trials, results, strict=True))[::direction])
        for pair in zip(*matches, strict=True):
            for trial, result in pair:
                side = "Allied" if trial.side == "blue" else "Enemy"
                row = dict(id=trial.candidate, arena=result["arena"], side=side, opponent="Rules",
                           outcome=result["outcome"], score=result["score"])
                lab.emit("match", stage=VERIFY, step=0, split="HOLDOUT_UNSEEN", directory=directory, **row)
                rows.append(dict(**row, seed=trial.case[0], end_hash=result["end_hash"]))
                points[trial.candidate] += result["outcome"] + 1
            completed = len(rows) // 2
            lab.metrics(VERIFY, completed, directory=directory,
                        holdout_win_rate=points["candidate"] / (2 * completed),
                        baseline_win_rate=points["rules"] / (2 * completed))
    path = directory / "paired-verification.csv"
    with path.open("w", newline="", encoding="utf-8") as file:
        table = csv.DictWriter(file, fieldnames=rows[0].keys())
        table.writeheader()
        table.writerows(rows)
    summaries = {}
    for candidate in roles:
        results = [row for row in rows if row["id"] == candidate]
        summaries[candidate] = dict(
            matches=len(results), wins=sum(row["outcome"] > 0 for row in results),
            draws=sum(row["outcome"] == 0 for row in results),
            score=sum(row["score"] for row in results) / len(results),
        )
    baseline, model = summaries["rules"], summaries["candidate"]
    lab.metrics(VERIFY, len(pairs), directory=directory, baseline=baseline["score"], final_score=model["score"])
    artifact(path, "Парное сравнение с правилами", VERIFY, len(pairs), directory)
    return summaries


def artifact(path, label, stage, step, directory):
    lab.emit("artifact", directory=directory, path=path.relative_to(directory).as_posix(),
             label=label, stage=stage, step=step, kind="report")


def run(args):
    torch.set_num_threads(1)
    torch.manual_seed(args.seed)
    rng = random.Random(args.seed)
    directory = args.run_dir.resolve()
    looplab = None
    if args.looplab_fit:
        from ml_lab_looplab import fit_metadata, prepare_fit_directory

        workspace = Path.cwd().resolve()
        looplab = fit_metadata(workspace)
        if run_check := (directory != workspace / "ml-run" or "attempt" not in looplab
                         or not args.train_only or args.managed or args.evaluate is not None):
            raise ValueError("--looplab-fit requires an active node attempt, --train-only and --run-dir ml-run")
        prepare_fit_directory(directory, looplab)
    if args.managed and (lab.run_directory() != directory or not (directory / "run.json").is_file()
                         or args.evaluate is not None):
        raise ValueError("The managed tactical run must be initialized by ml-lab.py")
    common = dict(decision_ticks=args.decision_ticks, observation="roster", mixed_armies=True)
    reporter = BattleTacticsEnv(args.worker, args.packs, run_dir=directory,
                               record_every=args.watch_every, announce_stage=False, continuous_live=True,
                               managed=args.managed, **common)
    if looplab is not None:
        (directory / "looplab.json").write_text(json.dumps(looplab, indent=2) + "\n", encoding="utf-8")
    envs = [reporter]
    status, message = "complete", "Самоигра и проверка завершены"
    if args.evaluate is not None:
        message = "Проверка политики завершена"
    try:
        first = next(arena_cases(reporter.families, args.seed, 0, 1))
        reporter.reset(seed=args.seed, options={"case": first})
        lab.stage("prepare", "Подготовка модели и учебных арен", directory=directory)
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
        verify_seed = None if args.train_only or args.prepare_warmup else verification_seed(
            trained_seed, train_seed_count, args.verify_seed, args.verify_cases, layouts_per_seed
        )

        manifest_path = directory / "run.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        manifest["packages"]["torch"] = torch.__version__
        manifest["parameters"].update(algorithm="PPO", device=args.device, rounds=args.rounds,
                                      battles_per_round=args.battles_per_round, workers=args.workers,
                                      verify_seed=verify_seed, verify_cases=args.verify_cases)
        if args.paired_warmup_cases:
            manifest["parameters"]["paired_warmup_cases"] = args.paired_warmup_cases
            if args.paired_warmup_data:
                manifest["parameters"]["paired_warmup_sha256"] = sha256(args.paired_warmup_data)
        staging = manifest_path.with_suffix(".tmp")
        staging.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        lab.replace_with_retry(staging, manifest_path)
        frozen_packs = [directory / item["snapshot"] for item in manifest["parameters"]["tactics"]]
        if settings["packs_sha256"] != [sha256(pack) for pack in frozen_packs]:
            raise ValueError("The tactical packs changed before the workers could be initialized")
        for _ in range(args.workers - 1):
            envs.append(BattleTacticsEnv(args.worker, frozen_packs, **common))
        with ThreadPoolExecutor(max_workers=args.workers) as executor:
            if args.evaluate is None:
                if args.paired_warmup_cases:
                    cases = list(arena_cases(reporter.families, args.seed, 0, args.paired_warmup_cases))
                    identity = warmup.identity(settings, args.seed, cases)
                    if args.paired_warmup_data:
                        lab.stage("prepare", "Загружаем готовые сравнения тактик", len(cases), directory=directory)
                        data = warmup.load(args.paired_warmup_data, identity)
                        lab.metrics("prepare", len(cases), directory=directory)
                    else:
                        data = collect_warmup(executor, envs, cases, settings, directory)
                    if args.prepare_warmup:
                        warmup.save(args.prepare_warmup, identity, *data)
                        status, message = "complete", "Пробные бои записаны для обучения"
                        print(json.dumps({"warmup_data": str(args.prepare_warmup), "arenas": len(cases),
                                          "informative_decisions": len(data[0]), "comparisons": len(data[2])}),
                              flush=True)
                        return
                    warmstart_tactics(policy, data, len(cases), directory)
                    warmup_checkpoint = directory / "policy-warmup.pt"
                    save_checkpoint(warmup_checkpoint, policy, settings, 0, trained_seed, train_seed_count)
                    artifact(warmup_checkpoint, "Политика после пробных боёв", "battle_warmup", 1, directory)
                lab.stage(STAGE, "Политика учится менять тактику по ходу боя", args.rounds,
                          directory=directory, preview="live", continuous_live=True)
                frozen = ActorCritic(settings["features"], settings["actions"]).to(args.device)
                frozen.load_state_dict(policy.state_dict())
                optimizer = torch.optim.Adam(policy.parameters(), lr=3e-4)
                for round_number in range(1, args.rounds + 1):
                    start = (round_number - 1) * args.battles_per_round
                    cases = arena_cases(reporter.families, args.seed, start, args.battles_per_round)
                    sides = [SIDES[(slot + round_number) % 2] for slot in range(args.battles_per_round)]
                    rng.shuffle(sides)
                    opponents = ["Rules" if (slot + round_number) % 2 else "frozen"
                                 for slot in range(args.battles_per_round)]
                    rng.shuffle(opponents)
                    trials = [Trial(case, side, opponent)
                              for case, side, opponent in zip(cases, sides, opponents, strict=True)]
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

            cases = list(arena_cases(reporter.families, verify_seed, 0, args.verify_cases))
            print(json.dumps({"verification": verify(executor, envs, policy, cases, directory)}), flush=True)
    except KeyboardInterrupt:
        status, message = "cancelled", "Самоигра остановлена"
        raise
    except BaseException as error:
        status, message = "failed", str(error) or type(error).__name__
        raise
    finally:
        close_error = None
        for env in reversed(envs):
            try:
                env.close(status=status, message=message)
            except BaseException as error:
                if close_error is None:
                    close_error = error
        if close_error is not None and status == "complete":
            raise close_error


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--run-dir", type=Path, required=True)
    parser.add_argument("--seed", type=int, default=20261206)
    parser.add_argument("--verify-seed", type=int)
    parser.add_argument("--verify-cases", type=int, default=12)
    parser.add_argument("--rounds", type=int, default=8)
    parser.add_argument("--battles-per-round", type=int, default=12)
    parser.add_argument("--paired-warmup-cases", type=int, default=0,
                        help="Warm up the actor on this many matched layouts from the training split")
    parser.add_argument("--prepare-warmup", type=Path, help="Record matching warm-up data and exit without fitting")
    parser.add_argument("--paired-warmup-data", type=Path, help="Use prepared warm-up data from the same training layouts")
    parser.add_argument("--workers", type=int, choices=range(1, 5), default=2)
    parser.add_argument("--decision-ticks", type=int, default=80)
    parser.add_argument("--watch-every", type=int, default=6, help="Keep every Nth broadcast in the replay archive")
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--evaluate", type=Path, help="Check a frozen policy on new arenas")
    parser.add_argument("--train-only", action="store_true", help="Export the policy for a separate scorer")
    parser.add_argument("--managed", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--looplab-fit", action="store_true", help="Publish a seeded training run for a LoopLab node attempt")
    parser.add_argument("packs", type=Path, nargs="+")
    args = parser.parse_args()
    if not 0 <= args.seed < 2**63 or (args.verify_seed is not None and not 0 <= args.verify_seed < 2**63):
        parser.error("Seeds must be nonnegative and smaller than 2^63")
    if min(args.verify_cases, args.rounds, args.battles_per_round) < 1:
        parser.error("Verification cases, rounds and battles per round must be positive")
    if args.train_only and args.evaluate is not None:
        parser.error("--train-only and --evaluate are mutually exclusive")
    if not 0 <= args.paired_warmup_cases <= args.rounds * args.battles_per_round:
        parser.error("Paired warm-up must fit within the training layouts")
    if args.paired_warmup_cases and args.evaluate is not None:
        parser.error("--paired-warmup-cases is only for training a new policy")
    if (args.prepare_warmup or args.paired_warmup_data) and not args.paired_warmup_cases:
        parser.error("Prepared warm-up data requires --paired-warmup-cases")
    if args.prepare_warmup and (args.train_only or args.paired_warmup_data):
        parser.error("--prepare-warmup generates data without training or loading a dataset")
    if args.prepare_warmup and args.prepare_warmup.exists():
        parser.error("The warm-up output already exists")
    if args.device == "cuda" and not torch.cuda.is_available():
        parser.error("CUDA is unavailable in this PyTorch installation")
    try:
        run(args)
    except KeyboardInterrupt:
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
