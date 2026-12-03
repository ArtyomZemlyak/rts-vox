"""Replay a longer head-to-head forecast when two early RTS options nearly tie."""

import json
import os
import sys
from collections import defaultdict
from importlib import import_module
from pathlib import Path
from statistics import mean


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

sys.path.insert(0, str(Path(__file__).resolve().parent))
models = import_module("score-contact-telemetry-outcomes-v1")
corpus, forecast, paired = models.corpus, models.forecast, models.paired
ASSETS = {"scorer": Path(__file__).resolve(), "models": Path(models.__file__).resolve(),
          "corpus": Path(corpus.__file__).resolve(), "history": models.HISTORY, "fresh": models.FRESH}
OUTPUT = "contact-near-tie-index.json"
MODES = ("heuristic", "near-tie")
MARGIN = forecast.trajectory.HEURISTIC_MARGIN
BASE = paired.BASE


def evaluate(case, data, side):
    short = {action: row[2][:3] for action, row in data.items()}
    long = {action: row[2][3:4] for action, row in data.items()}
    points = {action: row[1] for action, row in data.items()}
    results = {}
    for slate, orders in case["slates"][side].items():
        offered = tuple(map(tuple, orders))
        chosen = forecast.select_action(offered, short, long) or BASE
        selected_early = forecast.trajectory.heuristic_choice(offered, short)
        next_choice, contender = chosen, None
        if selected_early is not None and len(offered) >= 2:
            runner = min((a for a in offered if a != selected_early), key=lambda a: (-short[a][-1][-1], a))
            early_difference = short[chosen][-1][-1] - short[runner][-1][-1]
            both_active = all(min(short[action][-1][3:5]) > 0 for action in (chosen, runner))
            promising = short[runner][-1][-1] - short[BASE][-1][-1] >= MARGIN
            if both_active and promising and early_difference < MARGIN:
                contender = runner
                if long[runner][-1][-1] - long[chosen][-1][-1] >= MARGIN:
                    next_choice = runner
        results[slate] = dict(points=(points[chosen], points[next_choice]), original=chosen, updated=next_choice,
                              rechecked=contender, planned_extra_ticks=320 if contender is not None else 0)
    return dict(seed=case["seed"], family=case["family"], deployment=case["deployment"], opponent=case["opponent"],
                mixed=case["mixed"], side=side, slates=results)


def summary(rows):
    result = {}
    for key in rows[0]["slates"]:
        samples = [row["slates"][key] for row in rows]
        blocks = defaultdict(list)
        for row, sample in zip(rows, samples, strict=True):
            blocks[row["seed"], row["opponent"]].append(dict(outcomes=[int(point * 2 - 1) for point in sample["points"]]))
        assert all(len(sides) == 2 for sides in blocks.values())
        cases = [dict(seed=seed, states=members) for (seed, _), members in blocks.items()]
        result[key] = dict(points=dict(zip(MODES, map(mean, zip(*(r["points"] for r in samples), strict=True)), strict=True)),
                           improved=sum(row["points"][1] > row["points"][0] for row in samples),
                           regressed=sum(row["points"][1] < row["points"][0] for row in samples),
                           rechecked=sum(row["rechecked"] is not None for row in samples),
                           changed=sum(row["updated"] != row["original"] for row in samples),
                           planned_extra_ticks=sum(row["planned_extra_ticks"] for row in samples),
                           matched=models.after.audit.paired(cases, "near-tie", "heuristic", MODES))
    return result


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen near-tie assets differ from the request")
    results = {}
    for name in ("history", "fresh"):
        manifest = json.loads(ASSETS[name].read_bytes())
        rows = []
        for case in manifest["cases"]:
            raw = ASSETS[name].parent / case["table"]
            assert paired.digest(raw) == case["sha256"]
            data, ticks = corpus.read(raw, tuple(case[field] for field in corpus.FIELDS), telemetry=True)
            assert ticks == case["ticks"]
            rows.extend(evaluate(case, observed, side) for side, observed in data.items())
        assert len(rows) == manifest["states"]
        results[name] = dict(states=len(rows), report=summary(rows), cases=rows)
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, results=results), indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"near_tie_points": results["fresh"]["report"]["ridge-slate"]["points"]["near-tie"],
                      "reports": {name: result["report"] for name, result in results.items()}}), flush=True)


if __name__ == "__main__":
    main()
