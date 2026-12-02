"""Score frozen A/B contact models against complete outcome labels from unseen maps."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
phase = import_module("score-contact-phase-split-v1")
contact = phase.contact
LABELS = contact.LAB / "runs/rts-vox-contact-context-labels-v1/nodes/node_0/context-labels-index.json"
FITS = contact.LAB / "close-opening"
WEIGHTS = {"legacy": phase.WEIGHTS["shared"],
           "legacy-pairwise": FITS / "contact-legacy-pairwise-fit-v1/shared.txt",
           "context": FITS / "contact-context-fit-v1/shared.txt",
           "context-split": FITS / "contact-context-fit-v1/split.txt",
           "context-pairwise": FITS / "contact-context-pairwise-fit-v1/shared.txt"}
ASSETS = {"scorer": Path(__file__).resolve(), "stock": contact.MODEL, "labels": LABELS,
          "phase": phase.ASSETS["scorer"], "reader": contact.ASSETS["scorer"],
          "trainer": contact.SCRIPTS / "train_contact_phase.py", "pairwise": contact.SCRIPTS / "train_contact_pairwise.py",
          "legacy_training": contact.ASSETS["trainer"], "moves": contact.ASSETS["moves"], **WEIGHTS}
MODES = ("control", *WEIGHTS, "consensus")
CONSENSUS = ("legacy", "context", "context-pairwise")


def rate(features, action, weights):
    width = contact.FEATURE_COUNT if len(weights) == contact.FEATURE_COUNT else len(features)
    offset = 0 if len(weights) == width else width * action[0]
    return sum(value * coef for value, coef in zip(features[:width], weights[offset:offset + width], strict=True))


def choose(options, score):
    best = min(((-score(features, action), action) for action, (features, _, _) in options.items()), default=None)
    return best[1] if best and -best[0] >= contact.FEATURE_SCALE * 1000 else contact.BASE


def evaluate(states, models):
    rows = []
    for state in states:
        actions = [contact.BASE]
        for weights in models.values():
            actions.append(choose(state.options, lambda features, action: rate(features, action, weights)))
        actions.append(choose(state.options, lambda features, action: min(
            rate(features, action, models[name]) for name in CONSENSUS)))
        outcomes = [state.baseline if action == contact.BASE else
                    state.baseline + round(state.options[action][1] * 2) for action in actions]
        rows.append(dict(family=state.family, seed=state.seed, deployment=state.deployment, opponent=state.opponent,
                         side=state.side, actions=actions, outcomes=outcomes))
    return rows


def summarize(rows):
    return {name: phase.summarize(rows, index) for index, name in enumerate(MODES)}


def main():
    from train_contact_phase import load_states

    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    states = load_states([LABELS])
    assert len(states) == 80 and all(state.cohort == "c" for state in states)
    assert all(20262781 <= state.seed <= 20262800 for state in states)
    models = {name: [int(value) for value in path.read_text(encoding="ascii").split(",")]
              for name, path in WEIGHTS.items()}
    assert [len(weights) for weights in models.values()] == [49, 49, 72, 216, 72]
    rows = evaluate(states, models)
    policies = summarize(rows)
    strata = {name: summarize([row for row in rows if row[key] == name])
              for key, labels in (("family", contact.FAMILIES), ("opponent", contact.OPPONENTS)) for name in labels}
    report = dict(states=len(rows), context_points=policies["context"]["points"], policies=policies,
                  baseline=policies["control"]["points"],
                  ceiling=mean((max([state.baseline, *[state.baseline + 2 * option[1] for option in state.options.values()]]) + 1) / 2
                               for state in states))
    Path("context-transfer-index.json").write_text(json.dumps(dict(**report, strata=strata, rows=rows), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
