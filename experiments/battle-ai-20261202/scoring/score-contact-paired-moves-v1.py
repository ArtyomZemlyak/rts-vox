"""Measure the extra outcome coverage of moving two RTS units in one decision."""

import csv
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
contact = import_module("score-adaptive-contact-v1")
WORKER = contact.LAB / "scoring/train_battle_contact_pair_moves_v1.exe"
ROUTER = contact.LAB / "runs/rts-vox-contact-opening-router-v2/nodes/node_0/forecast-opening-router-index.json"
LATE = contact.LAB / "runs/rts-vox-contact-late-fit-v1/nodes/node_0/forecast-late-fit-index.json"
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "reader": Path(contact.__file__).resolve(),
          "scorer": Path(__file__).resolve(), "open-source": ROUTER, "shield-source": LATE}
FRESH = (("open", 20263541, False), ("shield", 20263542, True))


def scopes():
    known = [(case["family"], case["seed"], case["mixed"])
             for path, family in ((ROUTER, "open"), (LATE, "shield"))
             for case in json.loads(path.read_bytes())["cases"]
             if case["family"] == family and case["deployment"] == "close" and case["opponent"] == "rules"]
    assert len(set(known)) == len(known) == 4
    return known + list(FRESH)


def summarize_side(rows):
    base = rows[contact.BASE]
    ordinary = {key: int(row["win"]) for key, row in rows.items() if key[0] != 4}
    coordinated = {key: int(row["win"]) for key, row in rows.items() if key[0] == 4}
    for _, first, second in coordinated:
        assert first < second and (1, 0, first) in ordinary and (1, 0, second) in ordinary
    assert {int(row["tick"]) for row in rows.values()} == {int(base["tick"])}
    assert all(win in (-1, 0, 1) for win in (*ordinary.values(), *coordinated.values()))
    old = max(ordinary.values())
    new = max([old, *coordinated.values()])
    return dict(tick=int(base["tick"]), baseline=int(base["win"]), ordinary=old, combined=new, pairs=len(coordinated),
                improvements=[dict(action=key, win=win,
                                   individual=[ordinary[1, 0, key[1]], ordinary[1, 0, key[2]]])
                              for key, win in coordinated.items() if win > old])


def evaluate(family, seed, mixed, *, deployment="close", opponent="rules"):
    path = Path(f"paired-move-{family}-{seed}-{opponent}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1", deployment,
               "--family", family, "--label-paired-moves", "--contact-context", "--preview-checkpoints=40,80,160,320,4294967295"]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, path.stem, threads=2)
    sides = {"Allied": {}, "Enemy": {}}
    prefix = "approach" if deployment == "approach" else "generated"
    with path.open(newline="", encoding="utf-8") as source:
        for row in csv.DictReader(source, delimiter="\t"):
            key = tuple(json.loads(row["action"]))
            side = sides[row["side"]]
            assert row["arena"] == f"{prefix}_{family}_{seed}_00" and key not in side
            side[key] = row
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {sum(map(len, sides.values()))}"
    result = dict(family=family, seed=seed, mixed=mixed, deployment=deployment, opponent=opponent, cpu_seconds=cpu,
                  table=path.name, sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
                  states=[dict(side=side, **summarize_side(rows)) for side, rows in sides.items()])
    Path(f"{path.stem}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {path.stem} with {sum(row['pairs'] for row in result['states'])} accepted pairs", flush=True)
    return result


def summarize(cases):
    states = [row for case in cases for row in case["states"]]
    points = {name: mean((row[name] + 1) / 2 for row in states) for name in ("baseline", "ordinary", "combined")}
    return dict(states=len(states), points=points, pairs=sum(row["pairs"] for row in states),
                improved_states=sum(row["combined"] > row["ordinary"] for row in states),
                oracle_gain=points["combined"] - points["ordinary"])


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    cases = [dict(evaluate(*scope), fresh=scope in FRESH) for scope in scopes()]
    report = summarize(cases)
    Path("paired-moves-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
