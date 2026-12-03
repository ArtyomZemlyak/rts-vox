"""Verify an early stop when the simulated game's terminal outcome settles the choice."""

import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-followup-horizon-transfer-v1")
horizons, model, audit, BASE = transfer.horizons, transfer.model, transfer.audit, transfer.BASE
TRAIN = transfer.fit.SOURCE
TRANSFER = horizons.LAB / "runs/rts-vox-followup-horizon-xfer-v1/nodes/node_0" / transfer.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "diagnostic": TRAIN, "transfer": TRANSFER,
          "transfer_scorer": Path(transfer.__file__).resolve(), "horizon_scorer": Path(horizons.__file__).resolve()}
OUTPUT = "contact-followup-horizon-stop-index.json"
MODES = ("fixed-three", "ridge-continue", "learned-80", "learned-160", "terminal-stop-160")


def finished(frame):
    return min(frame[4:6]) == 0


def known_choice(control, move):
    if finished(control) and control[1] == 1:
        return False
    if finished(move):
        if move[1] == 1:
            return True
        if move[1] == -1:
            return False
        if finished(control):
            return move[1] > control[1]
    return None


def decide(action, trace):
    if action == BASE:
        return BASE, (0, 0), "no-candidate"
    first_control, last_control = trace[BASE][:2]
    first_move, last_move = trace[action][:2]
    # A proven win on the continuation branch makes the candidate forecast unnecessary.
    if finished(first_control) and first_control[1] == 1:
        return BASE, (first_control[0], 0), "control-win-80"
    known = known_choice(first_control, first_move)
    if known is not None:
        return action if known else BASE, (first_control[0], first_move[0]), "terminal-80"
    known = known_choice(last_control, last_move)
    if known is not None:
        return action if known else BASE, (last_control[0], last_move[0]), "terminal-160"
    chosen, cost = horizons.select({action}, trace, 160)
    return chosen, cost, "ordinary-160"


def evaluate(path, *, training):
    data = json.loads(path.read_bytes())
    modes = horizons.MODES if training else tuple(data["modes"])
    retain = [modes.index(name) for name in MODES[:-1]]
    for case in data["cases"]:
        if training:
            name, digest = case["table"], case["sha256"]
        else:
            name, digest = next((name, digest) for name, digest in case["tables"].items() if name.endswith("-label.tsv"))
        raw = path.parent / name
        if model.paired.digest(raw) != digest:
            raise ValueError(f"Second-order terminal budget source hash differs for {raw}")
        table = horizons.load_table(raw)
        states = []
        for state in case["states"]:
            side = state["side"]
            trace = {a: json.loads(row["preview_trace"]) for a, row in table[side].items()}
            final = {a: int(row["win"]) for a, row in table[side].items()}
            for a, frames in trace.items():
                assert all(not finished(frame) or frame[1] == final[a] for frame in frames)
            action = tuple(state["nominees"][2])
            picked, cost, reason = decide(action, trace)
            work = [state["work"][i] for i in retain]
            observed = [state["outcomes"][i] for i in retain]
            reference = work[-1]
            controller = list(work[1])
            controller[0] += cost[0]
            controller[2] += cost[1]
            assert sum(controller[:3]) <= sum(reference[:3]) and final[picked] >= observed[-1]
            states.append(dict(side=side, outcomes=[*observed, final[picked]], work=[*work, controller],
                               reason=reason, nominated=action, chosen=picked))
        yield dict(case, states=states)


def summarize(cases):
    metrics = {name: audit.compare(cases, name, "ridge-continue", MODES) for name in MODES}
    rule = audit.compare(cases, MODES[-1], MODES[-2], MODES)
    states = [state for case in cases for state in case["states"]]
    root = sum(sum(state["work"][1][:3]) for state in states)
    original = rule["forecast_ticks"][MODES[-2]] - root
    stopped = rule["forecast_ticks"][MODES[-1]] - root
    return dict(points={name: mean((row["outcomes"][i] + 1) / 2 for row in states) for i, name in enumerate(MODES)},
                forecast_ticks=dict(original=original, stopped=stopped, saved=original - stopped),
                reasons={key: sum(row["reason"] == key for row in states) for key in sorted({r["reason"] for r in states})},
                comparison=rule, against_continuation=metrics)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: model.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen late-horizon terminal-stop assets differ from the request")
    cohorts = {name: list(evaluate(path, training=name == "diagnostic"))
               for name, path in (("diagnostic", TRAIN), ("transfer", TRANSFER))}
    assert {c["seed"] for c in cohorts["diagnostic"]}.isdisjoint(c["seed"] for c in cohorts["transfer"])
    reports = {}
    for name, cases in cohorts.items():
        report = reports[name] = summarize(cases)
        report["families"] = {key: summarize([c for c in cases if c["family"] == key])
                              for key in sorted({c["family"] for c in cases})}
        report["cases"] = cases
    output = dict(assets=frozen, reports=reports)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["transfer"]["points"][MODES[-1]],
                      "reports": {name: {k: v for k, v in report.items() if k in ("points", "forecast_ticks", "reasons")}
                                  for name, report in reports.items()}}), flush=True)


if __name__ == "__main__":
    main()
