"""Learn when one or two simulated RTS opponent responses are useful."""

import json
import os
import sys
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
response = import_module("score-meta-opening-response-preview-v1")
value, sparse, labels = response.value, response.sparse, response.labels
transfer, absolute = response.transfer, sparse.absolute
SOURCE = sparse.fresh.LAB / "runs/rts-vox-meta-response-preview-v1/nodes/node_0" / response.OUTPUT
ASSETS = {**response.ASSETS, "scorer": Path(__file__).resolve(), "response_reader": response.ASSETS["scorer"],
          "response_previews": SOURCE}
OUTPUT = "meta-opening-response-router-index.json"
MODES = ("v18-preview", "salvo-preview", "both-mean", "confirm-switch", "learned-one", "learned-two")
HARM_COST = 1.5
CHANGE_MARGIN = 0.025


def build():
    seen = {(j["seed"], j["mixed"]): j for j in json.loads(labels.SOURCE.read_bytes())["jobs"]}
    results = json.loads(SOURCE.read_bytes())["jobs"]
    labels_index = json.loads(value.SOURCE.read_bytes())["jobs"]
    scopes = {(j["seed"], j["mixed"]): {(r["arena"], r["side"]): r for r in j["states"]} for j in labels_index}
    examples = []
    for job in results:
        seed, mixed = job["seed"], job["mixed"]
        replay = SOURCE.parent / job["table"]
        assert transfer.digest(replay) == job["sha256"]
        archive = seen[seed, mixed]
        preview = labels.recorded(archive, "preview")
        descriptors = labels.recorded(archive, "features")
        opponent_states = {
            opp: {(c["arena"], r["side"]): r for c in job["cases"] if c["opponent"] == opp for r in c["states"]}
            for opp in sparse.OPPONENTS}
        for key, first in opponent_states["v18"].items():
            arena, side = key
            actual = {opp: rows[key] for opp, rows in opponent_states.items()}
            assert all(row["actions"] == first["actions"] and row["work"] == first["work"] for row in actual.values())
            fixed = scopes[seed, mixed][key]["candidates"][0]
            actions = (value.BASELINE, *fixed)
            trace = {a: json.loads(preview[arena, side, a]["phase_trace"]) for a in actions}
            contextual = np.asarray(json.loads(preview[arena, side, value.BASELINE]["features"])) / 127
            geometry = np.asarray([json.loads(descriptors[arena, side, a]["candidate_features"]) for a in fixed])
            geometry = np.clip(geometry / value.fresh.horizon.pairwise.CANDIDATE_SCALES, 0, 1)
            kinds = np.eye(len(sparse.corpus.ACTIONS))[fixed].sum(axis=0)
            early = np.concatenate(([1], contextual, kinds, geometry.mean(axis=0), np.abs(geometry[0] - geometry[1])))
            later = np.concatenate((early, np.eye(len(sparse.corpus.ACTIONS))[first["actions"][0]],
                                    *(value.frame_vector(trace[a][i], sparse.CHECKPOINTS[i])
                                      for a in actions for i in value.INDICES)))
            points = np.asarray([r["outcomes"] for r in actual.values()])
            y = (points[:, [1, 3]] - points[:, [0]]) / 2
            deployment, family, _ = transfer.ARENA.fullmatch(arena).groups()
            examples.append(dict(seed=seed, mixed=mixed, arena=arena, side=side, family=family,
                                 deployment="approach" if deployment == "approach" else "close",
                                 observations=(early, later), relative=y,
                                 outcomes={opp: r["outcomes"] for opp, r in actual.items()}, work=first["work"],
                                 actions=first["actions"]))
    assert len(examples) == 240
    return examples


def train(rows, folds):
    seen = np.asarray(list(folds.values()))
    relative = np.asarray([r["relative"] for r in rows])
    benefit, harm = np.maximum(0, relative).mean(axis=1), np.maximum(0, -relative).mean(axis=1)
    tasks = []
    for i in range(2):
        x = np.asarray([r["observations"][i] for r in rows])
        penalty = np.eye(x.shape[1]) * 6
        penalty[0, 0] = 2
        tasks.extend(((x, seen, benefit[:, i], penalty), (x, seen, harm[:, i], penalty)))
    bank, timing = absolute.actor.fit.model.forecast.shortlist.fit(tasks, True)
    return dict(zip(folds, zip(*bank, strict=True), strict=True)), dict(
        timing, opportunity=(relative.mean(axis=1) > 0).sum(axis=0).tolist(),
        regression=(relative.mean(axis=1) < 0).sum(axis=0).tolist())


def use_secondary(inputs, weights):
    benefit, harm = np.maximum(0, np.asarray(weights) @ inputs / absolute.VALUE_SCALE)
    return bool(benefit - HARM_COST * harm >= CHANGE_MARGIN)


def report(rows, bank, fold):
    cases, total = {}, dict.fromkeys(MODES, 0)
    additional = {"learned-one": 0, "learned-two": 0}
    for row in rows:
        heads = bank[fold(row)]
        early = use_secondary(row["observations"][0], heads[:2])
        late = use_secondary(row["observations"][1], heads[2:])
        additional["learned-one"] += early
        additional["learned-two"] += late
        order = [0, 1, 3, 4, int(early), 3 if late else 0]
        work = [row["work"][i] for i in order]
        for mode, ticks in zip(MODES, work, strict=True):
            total[mode] += ticks
        seed, mixed, arena, family, side = (row[k] for k in ("seed", "mixed", "arena", "family", "side"))
        cluster = sparse.SEEDS.index(seed) * len(transfer.FAMILIES) + transfer.FAMILIES.index(family)
        for opponent, y in row["outcomes"].items():
            case = cases.setdefault((mixed, arena, opponent), dict(
                seed=cluster, generation_seed=seed, mixed=mixed, arena=arena, roster=absolute.ROSTERS[mixed],
                family=family, deployment=row["deployment"], opponent=opponent, states=[]))
            case["states"].append(dict(side=side, outcomes=[y[i] for i in order],
                                       actions=[row["actions"][i] for i in order]))
    case_list = list(cases.values())
    stats = {}
    for opponent in sparse.OPPONENTS:
        group = [c for c in case_list if c["opponent"] == opponent]
        tests = {f"{arm}/{reference}": absolute.audit.paired(group, arm, reference, MODES)
                 for arm, reference in (("learned-one", "v18-preview"), ("learned-one", "salvo-preview"),
                                        ("learned-two", "v18-preview"), ("learned-two", "confirm-switch"))}
        absolute.audit.adjust_holm(tests)
        stats[opponent] = dict(points=absolute.points(group, MODES), tests=tests,
                               family={key: absolute.points(sub, MODES) for key, sub in
                                       absolute.audit.grouped(group, ("family",)).items()})
    return dict(scores=stats, work=total, used_secondary=additional)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen response routing inputs differ from the request")
    rows = build()
    splits = {key: sorted({r[key] for r in rows}) for key in ("seed", "family", "mixed")}
    folds = {"full": [True] * len(rows), **{f"{key}/{value}": [r[key] != value for r in rows]
             for key, groups in splits.items() for value in groups}}
    bank, timing = train(rows, folds)
    results = {key: report(rows, bank, lambda row: f"{key}/{row[key]}") for key in splits}
    payload = dict(assets=frozen, modes=MODES, reports=results, timing=timing, weights=bank["full"])
    Path(OUTPUT).write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    summary = results["seed"]
    change = np.mean([r["points"]["learned-one"] - r["points"]["v18-preview"] for r in summary["scores"].values()])
    print(json.dumps({"objective": float(change), "point_groups": {k: v["points"] for k, v in summary["scores"].items()},
                      "work": summary["work"], "timing": timing}))


if __name__ == "__main__":
    main()
