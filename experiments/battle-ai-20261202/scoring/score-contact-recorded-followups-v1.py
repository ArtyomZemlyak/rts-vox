"""Label second RTS orders after different first orders on the same recorded map."""

import hashlib
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
followup = import_module("score-contact-followup-v1")
paired, contact = followup.audit.contact, followup.contact
WORKER = contact.LAB / "scoring/train_battle_contact_recorded_v1.exe"
SOURCES = {"difficult": followup.audit.ASSETS["difficult"], "ordinary": followup.audit.ASSETS["ordinary"]}
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "scorer": Path(__file__).resolve(),
          "followup": Path(followup.__file__).resolve(), "reader": Path(contact.__file__).resolve(),
          "paired": Path(paired.__file__).resolve(), **SOURCES}
SIDES = ("Allied", "Enemy")
FIRST_TYPES = (0, 1, 2)


def choose(orders, preferred):
    ranked = sorted((action for action in orders if action[0] in FIRST_TYPES),
                    key=lambda action: (-orders[action].trajectory[2][-1], action))
    if not ranked:
        return contact.BASE, contact.BASE
    leader, others = ranked[0], ranked[1:]
    distinct = [action for action in others if action[0] != leader[0]]
    complement = min(distinct, key=lambda action: action[0] != preferred, default=None)
    if complement is None:
        complement = next(iter(others), contact.BASE)
    return leader, complement


def scope_arena(case):
    family, seed, deployment, _ = paired.case_key(case)
    prefix = "approach" if deployment == "approach" else "generated"
    return f"{prefix}_{family}_{seed}_00"


def replay(case, slot, orders, reference, first_ticks):
    family, seed, deployment, opponent = paired.case_key(case)
    name = f"recorded-followup-{family}-{seed}-{opponent}-{slot}"
    raw = Path(f"{name}.tsv")
    keys = ":".join(",".join(map(str, orders[side])) for side in SIDES)
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--expanded-menu",
               f"--followup-after-order={followup.DELAY}", f"--followup-first-orders={keys}"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, elapsed = contact.run_worker(command, name, threads=2)
    labels, identities = followup.read_labels(raw, scope_arena(case))
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, labels.values()))}"
    states = []
    for side in SIDES:
        first_tick, first, work, tick = identities[side]
        measured = labels[side]
        baseline = measured[contact.BASE]
        prior = reference[side][first]
        expected = prior.outcome, prior.trajectory[-1][-1]
        assert first_tick == first_ticks[side] and first == orders[side] and not any(work), (name, side, identities[side])
        assert (baseline["outcome"], baseline["score"]) == expected, (name, side, first, expected, baseline)
        states.append(dict(side=side, first_tick=first_tick, first_action=first, tick=tick,
                           continuation=baseline["outcome"], alternatives=len(measured) - 1,
                           improved=sum(row["outcome"] > baseline["outcome"] for row in measured.values()),
                           worsened=sum(row["outcome"] < baseline["outcome"] for row in measured.values()),
                           oracle=max(row["outcome"] for row in measured.values())))
    print(f"Completed {name} cpu_seconds={elapsed:.2f}", flush=True)
    return dict(slot=slot, table=raw.name, sha256=paired.digest(raw), cpu_seconds=elapsed, states=states)


def evaluate(job):
    cohort, path, case = job
    reference = paired.read_table(path.parent / case["table"], case)
    first_ticks = {row["side"]: row["tick"] for row in case["states"]}
    preferred = (contact.FAMILIES.index(case["family"]) + (case["deployment"] == "approach")) % len(FIRST_TYPES)
    requested = {side: choose(reference[side], (preferred + i) % len(FIRST_TYPES)) for i, side in enumerate(SIDES)}
    replays = [replay(case, slot, {side: requested[side][i] for side in SIDES}, reference, first_ticks)
               for i, slot in enumerate(("forecast", "varied")) if any(requested[side][i] != contact.BASE for side in SIDES)]
    return dict(cohort=cohort, **{key: case[key] for key in ("family", "seed", "deployment", "mixed", "opponent")},
                original_sha256=case["sha256"], replays=replays)


def load_cases(path):
    index = json.loads(path.read_bytes())
    if index["checkpoints"] != paired.CHECKPOINTS or index["decision_stage"] != "first-sight":
        raise ValueError(f"Unexpected first-contact protocol in {path}")
    if len(index["cases"]) * 2 != index["states"]:
        raise ValueError(f"Incomplete labels in {path}")
    return index["cases"]


def jobs():
    sources = {cohort: load_cases(path) for cohort, path in SOURCES.items()}
    selected = []
    for distance, deployment in enumerate(("close", "approach")):
        for i, family in enumerate(contact.FAMILIES):
            cohort = "ordinary" if (i + distance) % 2 else "difficult"
            candidates = [case for case in sources[cohort] if (case["family"], case["deployment"]) == (family, deployment)]
            seed = min(case["seed"] for case in candidates)
            matches = [case for case in candidates if case["seed"] == seed]
            if sorted(case["opponent"] for case in matches) != sorted(contact.OPPONENTS):
                raise ValueError("The study needs both opponents in each family and deployment")
            selected.extend((cohort, SOURCES[cohort], case) for case in matches)
    return selected


def summarize(cases):
    rows = [state for case in cases for replay in case["replays"] for state in replay["states"]
            if state["first_action"] != contact.BASE]
    live = [row for row in rows if row["tick"] >= 0]
    return dict(configurations=len(cases), map_starts=len({case["seed"] for case in cases}),
                applied_first_orders=len(rows), labelled_contexts=len(live),
                alternatives=sum(row["alternatives"] for row in live),
                gains=sum(row["improved"] for row in live), losses=sum(row["worsened"] for row in live),
                contexts_with_gain=sum(row["improved"] > 0 for row in live),
                first_kinds={name: sum(row["first_action"][0] == kind for row in rows)
                             for kind, name in enumerate(("target", "route", "joint"))},
                continuation_points=mean((row["continuation"] + 1) / 2 for row in live) if live else None,
                oracle_points=mean((row["oracle"] + 1) / 2 for row in live) if live else None)


def main():
    supplied = json.loads(Path(sys.argv[1]).read_bytes())
    digests = {key: hashlib.sha256(path.read_bytes()).hexdigest() for key, path in ASSETS.items()}
    if supplied != digests:
        raise ValueError("Recorded follow-up assets differ from the frozen request")
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(evaluate, jobs()))
    summary = summarize(cases)
    result = dict(assets=digests, delay=followup.DELAY, followup_horizon=followup.LATE_HORIZON,
                  summary=summary, cases=cases)
    Path("contact-recorded-followups-index.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(summary), flush=True)


if __name__ == "__main__":
    main()
