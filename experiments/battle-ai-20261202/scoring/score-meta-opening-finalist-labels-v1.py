"""Complete matched WDL labels for already forecast RTS opening finalists."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sparse = import_module("score-meta-opening-sparse-transfer-v1")
SOURCE = sparse.fresh.LAB / "runs/rts-vox-meta-sparse-transfer-v1/nodes/node_0" / sparse.OUTPUT
ASSETS = {**sparse.ASSETS, "scorer": Path(__file__).resolve(), "sparse_reader": sparse.ASSETS["scorer"],
          "recorded": SOURCE}
OUTPUT = "meta-opening-finalist-labels-index.json"
BASELINE = sparse.absolute.BASELINE


def recorded(job, kind):
    table = job["tables"][kind]
    path = SOURCE.parent / table["table"]
    assert sparse.transfer.digest(path) == table["sha256"]
    return sparse.load_rows(path)


def complete(job, controls, family=None):
    seed, mixed = job["seed"], job["mixed"]
    prefix = f"{seed}-{sparse.absolute.ROSTERS[mixed]}"
    preview = recorded(job, "preview")
    if family:
        preview = {k: r for k, r in preview.items() if sparse.transfer.ARENA.fullmatch(k[0])[2] == family}
    pairs = {(c["arena"], s["side"]): s["candidates"] for c in job["cases"] if c["opponent"] == "v18"
             for s in c["states"] if family is None or c["family"] == family}
    menu = {key: (BASELINE, *sorted({a for pair in both for a in pair})) for key, both in pairs.items()}
    assert preview.keys() == {(*key, a) for key, actions in menu.items() for a in actions}
    expected = preview.keys()
    diagnostics, labels_by_opponent = {}, {}
    for opponent in sparse.OPPONENTS:
        archive = {k: r for k, r in recorded(job, opponent).items() if k in expected}
        prior = {k: int(r["win"]) for k, r in archive.items()}
        assert all(r["features"] == preview[k]["features"] for k, r in archive.items())
        labels = prior.copy()
        if opponent == "v18":
            decisions = {key: dict(actions=actions) for key, actions in menu.items()}
            known = sparse.resolved_outcomes(preview, decisions)
            assert all(prior[k] == outcome for k, outcome in known.items() if k in prior)
            labels.update(known)
        missing = expected - labels.keys()
        measured = None
        if missing:
            request = {key: tuple(a for a in actions if (*key, a) in missing) or (BASELINE,)
                       for key, actions in menu.items()}
            plan = sparse.plan(Path(f"finalist-fill-{prefix}-{opponent}.tsv"), request)
            rows, measured = sparse.execute(seed, mixed, controls, f"finalist-fill-{opponent}",
                                             ("--meta-action-table", f"--meta-order-plan={plan}"),
                                             opponent, family)
            assert rows.keys() == {(*key, a) for key, actions in request.items() for a in actions}
            new = {k: int(r["win"]) for k, r in rows.items()}
            assert all(r["features"] == preview[k]["features"] for k, r in rows.items())
            assert all(int(new[k]) == labels[k] for k in new.keys() & labels.keys())
            labels.update(new)
            measured["plan"] = plan.name
            measured["plan_sha256"] = sparse.transfer.digest(plan)
        assert labels.keys() == expected and set(labels.values()) <= {-1, 0, 1}
        diagnostics[opponent] = dict(prior=len(prior), reused_preview=len(expected) - len(missing) - len(prior),
                                    new=len(missing), measurement=measured)
        labels_by_opponent[opponent] = labels
    states = []
    for (arena, side), actions in menu.items():
        states.append(dict(arena=arena, side=side, actions=actions, candidates=pairs[arena, side],
                           outcomes={opp: [labels[arena, side, a] for a in actions]
                                     for opp, labels in labels_by_opponent.items()}))
    print(json.dumps(dict(seed=seed, mixed=mixed, states=len(states),
                          new={k: v["new"] for k, v in diagnostics.items()})), flush=True)
    return dict(seed=seed, mixed=mixed, states=states, diagnostics=diagnostics)


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: sparse.transfer.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen finalist label inputs differ from the request")
    jobs = json.loads(SOURCE.read_bytes())["jobs"]
    controls = sparse.create_controls()
    with ThreadPoolExecutor(max_workers=3) as pool:
        measured = list(pool.map(lambda job: complete(job, controls), jobs))
    total = sum(len(s["actions"]) for job in measured for s in job["states"])
    assert sum(len(job["states"]) for job in measured) == 240
    diagnostics = {opp: {k: sum(j["diagnostics"][opp][k] for j in measured)
                         for k in ("prior", "reused_preview", "new")} for opp in sparse.OPPONENTS}
    assert all(sum(counts.values()) == total for counts in diagnostics.values())
    output = dict(assets=frozen, diagnostics=diagnostics, total_per_opponent=total, jobs=measured)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": total, "diagnostics": diagnostics}))


if __name__ == "__main__":
    main()
