"""Transfer the frozen 480-tick confirmation rule to other RTS follow-up starts."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
confirm = import_module("score-contact-followup-delayed-confirm-v1")
menu, long, phases, audit, BASE = confirm.menu, confirm.long, confirm.phases, confirm.audit, confirm.BASE
PILOT = long.LAB / "runs/rts-vox-followup-delayed-confirm-v1/nodes/node_0" / confirm.OUTPUT
ASSETS = {**confirm.ASSETS, "scorer": Path(__file__).resolve(), "confirm_reader": confirm.ASSETS["scorer"],
          "pilot": PILOT}
OUTPUT = "contact-followup-delayed-confirm-transfer-index.json"
MODES = ("fixed-320", "fixed-480", "fixed-640", "near-480", "near-640")


def sources():
    pilot = {r["seed"] for r in json.loads(PILOT.read_bytes())["cases"]}
    rest = [r for r in json.loads(menu.SOURCE.read_bytes())["cases"] if r["seed"] not in pilot]
    older = json.loads(menu.delayed.TRAIN.read_bytes())["cases"]
    fresh = {r["seed"] for r in rest}
    old = {r["seed"] for r in older}
    assert len(pilot) == len(fresh) == 10 and len(old) == 20
    assert old.isdisjoint(pilot | fresh) and len(rest) == 20 and len(older) == 40
    return [("rest", menu.SOURCE, c) for c in rest] + [("earlier", menu.delayed.TRAIN, c) for c in older]


def run(job):
    collection, archive, case = job
    table, = case["tables"]
    truth = long.read_verified(archive.parent / table, case["tables"][table])
    decisions = confirm.selected(case, truth, truth)
    path = Path(f"delayed-confirm-{collection}-{case['seed']}-{case['opponent']}.tsv")
    rows, elapsed = confirm.replay(case, path, decisions, truth)
    states = [confirm.compare(side, rows[side], truth[side], decisions[side]) for side in phases.SIDES]
    for state, known in zip(states, case["states"], strict=True):
        assert state["side"] == known["side"]
        assert state["actions"][0] == tuple(known["actions"][2]) and state["outcomes"][0] == known["outcomes"][2]
    print(f"Completed {path.stem} rows={sum(map(len, rows.values()))} CPU={elapsed:.2f}", flush=True)
    return dict(**{k: case[k] for k in phases.KEYS}, states=states, table=path.name, cohort=collection,
                sha256=long.paired.digest(path), cpu_seconds=elapsed, rows=sum(map(len, rows.values())))


def summarize(result):
    norm = list(result)
    states = [r for case in norm for r in case["states"]]
    points = {k: mean((r["outcomes"][i] + 1) / 2 for r in states) for i, k in enumerate(MODES)}
    work = {k: sum(sum(r["work"][i][:3]) for r in states) for i, k in enumerate(MODES)}
    comparisons = {mode: audit.compare(norm, mode, MODES[0], MODES) for mode in MODES[1:]}
    audit.adjust_holm(comparisons)
    family = {k: {mode: mean((r["outcomes"][i] + 1) / 2 for c in cases for r in c["states"])
                  for i, mode in enumerate(MODES)} for k, cases in audit.grouped(norm, ("family",)).items()}
    return dict(games=len(states), points=points, work=work, comparisons=comparisons, family=family,
                extended=sum(bool(r["near"]) for r in states))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen delayed confirmation transfer inputs differ from the request")
    with ThreadPoolExecutor(max_workers=2) as pool:
        measured = list(pool.map(run, sources()))
    audit.normalize(measured, MODES)
    scopes = {name: summarize([case for case in measured if case["cohort"] == name])
              for name in ("rest", "earlier")}
    scopes["combined"] = summarize(measured)
    record = dict(assets=frozen, modes=MODES, scopes=scopes, cases=measured)
    Path(OUTPUT).write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    scores = scopes["combined"]["points"]
    print(json.dumps({"objective": scores["near-480"] - scores["fixed-320"],
                      "point_groups": {k: v["points"] for k, v in scopes.items()}}))


if __name__ == "__main__":
    main()
