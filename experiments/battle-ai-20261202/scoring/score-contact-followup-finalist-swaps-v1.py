"""Label the complete one-swap decision at the two-finalist follow-up budget."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
previous = import_module("score-contact-followup-two-finalists-v1")
phases, long, LAB, BASE = previous.phases, previous.long, previous.LAB, previous.BASE
extension, progressive = previous.extension, previous.progressive
SOURCE = previous.SOURCE
REFERENCE = LAB / "runs/rts-vox-followup-two-finalists-v1/nodes/node_0" / previous.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "reference": REFERENCE,
          "reader": Path(previous.__file__).resolve(), "selection": Path(progressive.__file__).resolve(),
          "extension": Path(extension.__file__).resolve(), "worker": long.WORKER, "stock": phases.ASSETS["stock"]}
OUTPUT = "contact-followup-finalist-swaps-index.json"
INDEX = 2


def positions(row):
    root, routes = row["root"], row["routes"]
    baseline, work, final = progressive.decide(row, INDEX, 2, (), False)
    if len(final) != 2:
        return baseline, work, final, []
    outside = [a for a, route in routes.items() if a not in final and progressive.eligible(root, route, INDEX)]
    assert len(outside) <= 1
    alternatives = []
    for add in outside:
        for keep, drop in (tuple(final), tuple(reversed(final))):
            cmd = progressive.pick(root, routes, (keep, add))
            delta_ticks = routes[add]["trace"][3][0] - routes[add]["trace"][INDEX][0]
            delta_ticks -= routes[drop]["trace"][3][0] - routes[drop]["trace"][INDEX][0]
            alternatives.append(dict(keep=keep, drop=drop, add=add, action=cmd, delta_ticks=delta_ticks,
                                     retains_leader=keep == final[0]))
    return baseline, work, final, alternatives


def load_existing(case, reference):
    old = previous.files(case)
    for path, digest in reference["new_tables"].items():
        file = REFERENCE.parent / path
        tables = long.read_verified(file, digest)
        for side in phases.SIDES:
            for action, row in tables[side].items():
                assert action not in old["label"][side] or old["label"][side][action] == row
            old["label"][side].update(tables[side])
    return old


def evaluate(job):
    case, reference = job
    old = load_existing(case, reference)
    options = {}
    missing = {}
    for side in phases.SIDES:
        shortlist = old["preview"][side]
        assert set(shortlist) == long.select(old["scout"])[side]
        previous.verify_observations(side, shortlist, old["label"][side])
        options[side] = positions(extension.interpret(shortlist))
        base, _, _, alternatives = options[side]
        required = {base, *(p["action"] for p in alternatives)}
        missing[side] = required - set(old["label"][side])
    cpu, new_table = 0.0, {}
    if any(missing.values()):
        first = {side: json.loads(old["label"][side][BASE]["first_action"]) for side in phases.SIDES}
        path = Path(f"finalist-swaps-{case['family']}-{case['seed']}-{case['opponent']}.tsv")
        observed, cpu = phases.run(case, path, first, (phases.order_flag(missing),), True, worker=long.WORKER)
        for side in phases.SIDES:
            assert set(observed[side]) == missing[side] | {BASE}
            assert observed[side][BASE] == old["label"][side][BASE]
            previous.verify_observations(side, old["preview"][side], observed[side])
            old["label"][side].update(observed[side])
        new_table[path.name] = long.paired.digest(path)
    states = []
    work_index = previous.MODES.index("fixed-160-2")
    for state in reference["states"]:
        side = state["side"]
        baseline, work, final, alternatives = options[side]
        points = {k: int(v["win"]) for k, v in old["label"][side].items()}
        assert baseline == tuple(state["actions"][work_index]) and points[baseline] == state["outcomes"][work_index]
        first = state["work"][previous.MODES.index("continue")]
        assert [x + y for x, y in zip(work, first, strict=True)] == state["work"][work_index]
        for change in alternatives:
            change["outcome"] = points[change["action"]]
        preview, = (k for k in case["tables"] if k.endswith("-preview.tsv"))
        states.append(dict(side=side, baseline=baseline, points=points[baseline], finalists=final,
                           alternatives=alternatives, work=state["work"][work_index],
                           preview_sha256=case["tables"][preview], preview=preview))
    return dict(**{name: case[name] for name in phases.KEYS}, states=states, new_table=new_table,
                cpu_seconds=cpu, new_branches=sum(map(len, missing.values())))


def summarize(cases):
    states = [row for c in cases for row in c["states"]]
    alternatives = [(r["points"], a) for r in states for a in r["alternatives"]]
    return dict(games=len(states), baseline=mean((r["points"] + 1) / 2 for r in states),
                opportunities=sum(p < a["outcome"] for p, a in alternatives),
                harmful=sum(p > a["outcome"] for p, a in alternatives),
                same=sum(p == a["outcome"] for p, a in alternatives),
                anchor_opportunities=sum(p < a["outcome"] and a["retains_leader"] for p, a in alternatives),
                anchor_oracle=mean((1 + max([r["points"], *(a["outcome"] for a in r["alternatives"]
                                                           if a["retains_leader"])])) / 2 for r in states),
                oracle=mean((1 + max([r["points"], *(a["outcome"] for a in r["alternatives"])])) / 2 for r in states))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen swap-label assets differ from the request")
    source = json.loads(SOURCE.read_bytes())
    reference = json.loads(REFERENCE.read_bytes())
    assert tuple(reference["modes"]) == previous.MODES
    old = {long.paired.case_key(c): c for c in reference["cases"]}
    jobs = [(c, old.pop(long.paired.case_key(c))) for c in source["cases"]]
    assert len(jobs) == 40 and not old
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(evaluate, jobs))
    summary = summarize(cases)
    output = dict(assets=frozen, summary=summary, cases=cases, new_branches=sum(c["new_branches"] for c in cases),
                  cpu_seconds=sum(c["cpu_seconds"] for c in cases))
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": summary["oracle"], **summary, "new_branches": output["new_branches"]}), flush=True)


if __name__ == "__main__":
    main()
