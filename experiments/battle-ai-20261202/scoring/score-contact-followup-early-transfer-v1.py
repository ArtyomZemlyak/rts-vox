"""Verify the frozen 40-tick shortlist on separate Ridge starts."""

import json
import os
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
early = import_module("score-contact-followup-early-width-v1")
transfer, actor, BASE, long = early.transfer, early.actor, early.BASE, early.long
phases, held, audit = transfer.phases, transfer.held, transfer.audit
SOURCE = transfer.SOURCE
ARCHIVE = held.LAB / "runs/rts-vox-followup-actor-transfer-v1/nodes/node_0" / transfer.OUTPUT
WEIGHTS = Path(__file__).resolve().parents[1] / "evidence/self-play/contact-followup-early-expanded-fit-summary.json"
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "frozen_weights": WEIGHTS,
          "actor_transfer_index": ARCHIVE, "actor_transfer_reader": transfer.ASSETS["scorer"],
          "early_selection": early.ASSETS["scorer"], "prior": early.ASSETS["prior"],
          **{key: transfer.ASSETS[key] for key in ("worker", "stock", "held_reader", "archive")}}
OUTPUT = "contact-followup-early-transfer-index.json"
MODES = ("fixed-160-2", "early-fixed", "early-margin", "early-actor-margin")


def models():
    stored = json.loads(WEIGHTS.read_bytes())
    assert tuple(stored["modes"]) == early.MODES and stored["budget"] == early.LIMIT
    return tuple(np.asarray(x, dtype=np.float64) for x in stored["weights"]["full"][2:])


def early_slates(root, routes, rows, candidates, weights):
    ranked = early.screen(root, routes, candidates)
    fixed = ranked[:2]
    if len(ranked) <= 2:
        return [fixed] * 3
    first, second = fixed
    aggregate, actors = early.early_features(root, routes, rows, ranked[1:])
    scores = [{}, {}]
    factor = actor.fit.model.forecast.phase.WEIGHT_SCALE
    terminal = early.extension.resolved(routes[second]["trace"][0]) == 1
    for action in ranked[2:]:
        if terminal and early.extension.resolved(routes[action]["trace"][0]) != 1:
            continue
        x = np.concatenate(([1], aggregate[action] - aggregate[second]))
        scores[0][action] = x @ weights[0] / factor
        scores[1][action] = np.concatenate((x, actors[action] - actors[second])) @ weights[1] / factor
    slates = [fixed]
    for values in scores:
        key = min(values, key=lambda a: (-values[a], a), default=None)
        slates.append([first, key] if key is not None and values[key] >= actor.SWAP_THRESHOLD else fixed)
    return slates


def plan(rows, prior, weights):
    observations = {a: actor.fit.decode(row) for a, row in rows.items()}
    root = observations.pop(BASE)
    fixed = tuple(sorted(a for a in observations if a[0] == 1)[:3])
    candidates = (*fixed, *early.expanded.propose(rows, fixed, prior).values())
    slates = early_slates(root, observations, rows, candidates, weights)
    return root, observations, candidates, slates


def archived(old, checked, stage):
    former = held.previous(old, stage)
    for name, digest in checked["tables"].items():
        if name.endswith(f"-{stage}.tsv"):
            added = long.read_verified(ARCHIVE.parent / name, digest)
            for side in phases.SIDES:
                for action in added[side].keys() & former[side].keys():
                    assert added[side][action] == former[side][action]
                former[side].update(added[side])
    return former


def evaluate(job, prior, weights):
    case, old, checked = job
    rows = long.read_verified(SOURCE.parent / case["table"], case["sha256"])
    first = {side: json.loads(rows[side][BASE]["first_action"]) for side in phases.SIDES}
    plans = {side: plan(rows[side], prior, weights) for side in phases.SIDES}
    needed = {side: {BASE}.union(*params[3]) for side, params in plans.items()}
    late, preview_files, new_previews, preview_cpu = transfer.run_missing(
        case, first, archived(old, checked, "preview"), needed, "early-preview",
        ("--followup-phases-only", "--followup-checkpoints=160,320"))
    choices = {}
    for side, (root, routes, candidates, slates) in plans.items():
        for action in needed[side]:
            history = transfer.check_late(rows[side][action], late[side][action])
            (root if action == BASE else routes[action])["trace"] = history
        choices[side] = [early.forecast(root, routes, candidates, slate) for slate in slates]
    required = {side: {a for a, _ in picks} for side, picks in choices.items()}
    labels, label_files, new_labels, label_cpu = transfer.run_missing(
        case, first, archived(old, checked, "label"), required, "early-label", ())
    states = []
    for side, picks in choices.items():
        for action in required[side]:
            held.old_transfer.expanded.verify_extension(late[side][action], labels[side][action])
        control = next(row for row in checked["states"] if row["side"] == side)
        choice, work = zip(*picks, strict=True)
        won = [int(labels[side][a]["win"]) for a in choice]
        states.append(dict(side=side, actions=[control["actions"][0], *choice], work=[control["work"][0], *work],
                           outcomes=[control["outcomes"][0], *won], candidates=plans[side][2],
                           finalists=[control["finalists"][0], *plans[side][3]]))
    print(f"Completed {case['seed']}-{case['opponent']} early previews={new_previews} labels={new_labels}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, tables={**preview_files, **label_files},
                new_previews=new_previews, new_labels=new_labels, preview_cpu=preview_cpu, label_cpu=label_cpu)


def summarize(results):
    audit.normalize(results, MODES)
    states = [state for case in results for state in case["states"]]
    comparisons = {f"{arm}/{baseline}": audit.compare(results, arm, baseline, MODES)
                   for arm, baseline in ((MODES[1], MODES[0]), (MODES[2], MODES[0]), (MODES[3], MODES[0]),
                                         (MODES[2], MODES[1]), (MODES[3], MODES[1]))}
    audit.adjust_holm(comparisons)
    return dict(games=len(states), points={name: mean((row["outcomes"][i] + 1) / 2 for row in states)
                                          for i, name in enumerate(MODES)},
                forecast_ticks={name: sum(sum(row["work"][i][:3]) for row in states) for i, name in enumerate(MODES)},
                distance={k: {name: audit.compare(rows, name, MODES[0], MODES)["points"][name] for name in MODES}
                          for k, rows in audit.grouped(results, ("deployment",)).items()},
                comparisons=comparisons)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen early transfer inputs differ from the request")
    current = json.loads(SOURCE.read_bytes())["cases"]
    previous = held.cases()
    checked = json.loads(ARCHIVE.read_bytes())["cases"]
    keys = [long.paired.case_key(c) for c in current]
    assert keys == [long.paired.case_key(c) for c in previous] == [long.paired.case_key(c) for c in checked]
    prior = list(map(int, early.expanded.PRIOR.read_text(encoding="ascii").strip().split(",")))
    bank = models()
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(lambda job: evaluate(job, prior, bank), zip(current, previous, checked, strict=True)))
    summary = summarize(cases)
    work = {key: sum(c[key] for c in cases) for key in ("new_previews", "new_labels", "preview_cpu", "label_cpu")}
    result = dict(assets=frozen, modes=MODES, cases=cases, summary=summary, work=work)
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["points"]["early-margin"], "points": summary["points"], **work}), flush=True)


if __name__ == "__main__":
    main()
