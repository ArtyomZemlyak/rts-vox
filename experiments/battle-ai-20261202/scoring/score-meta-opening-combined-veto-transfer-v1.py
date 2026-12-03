"""Verify a frozen veto over the two already simulated RTS opening decisions."""

import json
import sys
from importlib import import_module
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
veto = import_module("score-meta-opening-combined-veto-v1")
prospective = import_module("score-meta-opening-combined-transfer-v1")
combined, sparse, transfer, fit = veto.combined, veto.sparse, veto.transfer, veto.fit
SOURCE = sparse.fresh.LAB / "runs/rts-vox-meta-combined-transfer-v1/nodes/node_0" / prospective.OUTPUT
MODEL = sparse.fresh.LAB / "runs/rts-vox-meta-combined-veto-v1/nodes/node_0" / veto.OUTPUT
ASSETS = {**veto.ASSETS, "scorer": Path(__file__).resolve(), "veto_reader": veto.ASSETS["scorer"],
          "transfer_reader": prospective.ASSETS["scorer"], "transfer_results": SOURCE, "frozen_veto": MODEL}
OUTPUT = "meta-opening-combined-veto-transfer-index.json"


def decisions(job, fixed, weights):
    features = job["tables"]["features"]
    path = SOURCE.parent / features["table"]
    assert transfer.digest(path) == features["sha256"]
    rows = sparse.load_rows(path)
    answers = {}
    for (arena, side), pair in fixed.items():
        key = arena, side
        geometry = {a: np.asarray(json.loads(rows[(*key, a)]["candidate_features"])) for a in range(combined.ACTION_COUNT)}
        replacement = next((tuple(sorted((b, a))) for a, parent in combined.COMBINED.items()
                            if geometry[a][0] and parent in pair for b in pair if b != parent), None)
        if replacement is None:
            answers[key] = False
            continue
        context = json.loads(rows[(*key, combined.BASELINE)]["features"])
        vectors, _ = fit.inputs(dict(context=context, fixed=pair, pairs=[pair, replacement]), geometry)
        answers[key] = veto.veto(vectors[1], weights)
    return answers


def evaluate(record, source, weights):
    assert tuple(record["modes"])[:2] == veto.MODES[:2]
    archive = {(job["seed"], job["mixed"]): {(s["arena"], s["side"]): tuple(s["candidates"][0]) for s in job["states"]}
               for job in source["jobs"]}
    cases = []
    for job in record["jobs"]:
        fixed = archive[job["seed"], job["mixed"]]
        chosen = decisions(job, fixed, weights)
        for case in job["cases"]:
            states = []
            for state in case["states"]:
                side = state["side"]
                override = chosen[case["arena"], side]
                order = (0, 1, 0 if override else 1)
                states.append(dict(side=side, veto=override, outcomes=[state["outcomes"][i] for i in order],
                                   work=[state["work"][i] for i in order]))
            cases.append(dict(case, states=states))
    assert len(cases) == 120 and sum(len(c["states"]) for c in cases) == 240
    return veto.summarize(cases)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen veto transfer inputs differ from the request")
    record = json.loads(SOURCE.read_bytes())
    archive = json.loads(combined.value.SOURCE.read_bytes())
    model = json.loads(MODEL.read_bytes())
    assert set(record["seeds"]).isdisjoint(combined.SEEDS)
    assert model["assets"]["combined_labels"] == transfer.digest(fit.SOURCE)
    summary = evaluate(record, archive, np.asarray(model["weights"]))
    Path(OUTPUT).write_text(json.dumps(dict(assets=frozen, summary=summary), indent=2) + "\n", encoding="utf-8")
    score = summary["overall"]["v18"]["points"]
    print(json.dumps({"objective": score["learned-veto"] - score["combine-fixed-route"], "summary": summary}))


if __name__ == "__main__":
    main()
