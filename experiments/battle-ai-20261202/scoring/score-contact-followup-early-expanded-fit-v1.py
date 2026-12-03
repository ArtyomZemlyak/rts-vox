"""Fit the 40-tick shortlist with matched order types on the broad corpus."""

import json
import os
import sys
from functools import lru_cache
from importlib import import_module
from pathlib import Path

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

sys.path.insert(0, str(Path(__file__).resolve().parent))
corpus = import_module("score-contact-followup-early-corpus-v1")
early, long, BASE = corpus.early, corpus.long, corpus.BASE
SOURCE = corpus.LAB / "runs/rts-vox-followup-early-corpus-v1/nodes/node_0" / corpus.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "added_actor_corpus": SOURCE,
          "collector": corpus.ASSETS["scorer"], "menu_archive": corpus.SOURCE,
          **{("early_evaluator" if k == "scorer" else k): v for k, v in early.ASSETS.items()}}
OUTPUT = "contact-followup-early-expanded-fit-index.json"


@lru_cache(maxsize=1)
def additional(record_name, new_sha, old_path, old_sha, label_path, label_sha):
    observed = long.read_verified(SOURCE.parent / record_name, new_sha)
    forecast = long.read_verified(corpus.SOURCE.parent / old_path, old_sha)
    outcomes = long.read_verified(Path(label_path), label_sha)
    return observed, forecast, outcomes


def load():
    measured = {case["fixed_actor_table"]: case for case in json.loads(SOURCE.read_bytes())["cases"]}
    archived = {case["table"]: case for case in json.loads(corpus.SOURCE.read_bytes())["cases"]}
    prior = list(map(int, early.expanded.PRIOR.read_text(encoding="ascii").strip().split(",")))
    for row, (case, side, raw) in zip(early.actor.read_states(), early.snapshots(), strict=True):
        assert row["side"] == side and all(row[k] == case[k] for k in corpus.phases.KEYS)
        if case["dataset"] == "broad":
            record = measured[case["table"]]
            assert record["fixed_actor_sha256"] == case["sha256"]
            if record["table"] is not None:
                ref = archived[record["archive_table"]]
                phase, phase_sha = next(iter(ref["new_table"].items()))
                observed, forecast, labels = additional(record["table"], record["sha256"], phase, phase_sha,
                                                        ref["original"], ref["original_sha256"])
                additions = set(observed[side]) - {BASE}
                assert additions.isdisjoint(row["routes"])
                fixed = tuple(sorted(a for a in row["routes"] if a[0] == 1)[:3])
                proposed = early.expanded.propose(labels[side], fixed, prior)
                assert additions == set(proposed.values())
                # The unplayed parents of paired routes still need static features.
                raw = {**labels[side], **raw}
                for action in additions:
                    old = forecast[side][action]
                    obs = observed[side][action]
                    assert all(obs[key] == old[key] for key in corpus.phases.IDENTITY)
                    row["routes"][action] = early.actor.fit.decode(old)
                    row["points"][action] = int(labels[side][action]["win"])
                    raw[action] = obs
        yield dict(row, **early.prepare(row, raw, prior))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen wide early training inputs differ from the request")
    rows = list(load())
    assert len(rows) == 192
    banks, timing = early.train(rows)
    broad = [row for row in rows if row["cohort"] == "current"]
    ridge = [row for row in rows if row["dataset"] == "ridge"]
    assert len(broad) == 80 and len(ridge) == 32
    reports = {"broad_seed": early.assess(broad, banks, lambda r: f"broad/{r['seed'] % 4}"),
               "ridge_seed": early.assess(ridge, banks, lambda r: f"ridge/{r['seed']}"),
               "ridge_transfer": early.assess(ridge, banks, lambda _: "broad")}
    result = dict(assets=frozen, modes=early.MODES, reports=reports, timing=timing, budget=early.LIMIT,
                  weights={"full": banks["full"], "broad": banks["broad"]})
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": reports["ridge_transfer"]["points"]["early-actor-margin"],
                      "points": {k: v["points"] for k, v in reports.items()}, "timing": timing}))


if __name__ == "__main__":
    main()
