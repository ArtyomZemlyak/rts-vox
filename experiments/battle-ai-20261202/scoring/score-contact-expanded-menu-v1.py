"""Measure the extra first-contact orders that can change an RTS Vox match."""

import csv
import hashlib
import json
import sys
from collections import Counter
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
contact = import_module("score-adaptive-contact-v1")
WORKER = contact.LAB / "scoring/train_battle_contact_expanded_menu_v1.exe"
C_ROOT = contact.LAB / "runs/rts-vox-contact-context-labels-v1/nodes/node_0"
D_ROOT = contact.LAB / "runs/rts-vox-contact-interaction-live-v1/nodes/node_0"
ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": contact.MODEL,
          "reader": contact.ASSETS["scorer"], "trainer": contact.ASSETS["trainer"], "moves": contact.ASSETS["moves"],
          "context-c": C_ROOT / "context-labels-index.json", "live-d": D_ROOT / "interaction-live-index.json"}
FAMILIES = ("ridge", "shield", "spider")
DIAGNOSTIC_CASES = (
    ("ridge", 20262848, "approach", False, "v18"),
    ("shield", 20262794, "close", True, "v18"),
    ("spider", 20262795, "close", False, "v18"),
    ("ridge", 20262848, "approach", False, "rules"),
    ("shield", 20262799, "approach", False, "rules"),
    ("spider", 20262800, "approach", True, "v18"),
    ("shield", 20262844, "close", False, "v18"),
)


def fresh_cases():
    for roster in range(2):
        for approach, deployment in enumerate(("close", "approach")):
            for index, family in enumerate(FAMILIES):
                seed = 20262861 + 6 * roster + 3 * approach + index
                for opponent in contact.OPPONENTS:
                    yield family, seed, deployment, (roster + approach + index) % 2 == 0, opponent


def load_old_cases():
    return {(case["family"], case["seed"], case["deployment"], case["mixed"], case["opponent"]): case
            for source in (ASSETS["context-c"], ASSETS["live-d"])
            for case in json.loads(source.read_bytes())["cases"]}


def verify_standard_actions(reference, states):
    if "sha256" in reference:
        table = C_ROOT / reference["table"]
        assert hashlib.sha256(table.read_bytes()).hexdigest() == reference["sha256"]
        with table.open(newline="", encoding="utf-8") as source:
            expected = {(row["side"], tuple(json.loads(row["action"]))): (
                int(row["tick"]), int(row["win"]), row["score"], json.loads(row["features"]))
                for row in csv.DictReader(source, delimiter="\t")}
        actual = {(side, action): (tick, win, score, features)
                  for side, actions in states.items()
                  for action, (menu, tick, win, score, features) in actions.items() if menu == "standard"}
        assert actual == expected, (reference["seed"], reference["opponent"], set(actual) ^ set(expected))
        return len(actual)
    for row in reference["states"]:
        for action, outcome in zip(row["actions"], row["outcomes"], strict=True):
            menu, tick, win, _, _ = states[row["side"]][tuple(action)]
            assert (menu, tick, win) == ("standard", row["tick"], outcome), (reference["seed"], row["side"], action)
    return sum(len(row["actions"]) for row in reference["states"])


def evaluate(scope, reference):
    family, seed, deployment, mixed, opponent = scope
    name = f"{family}-{seed}-{opponent}"
    raw = Path(f"expanded-{name}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(raw), str(seed), "1",
               deployment, "--family", family, "--after-first-shot", "--contact-context", "--expanded-menu"]
    if mixed:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, name)
    prefix = "approach" if deployment == "approach" else "generated"
    groups = {"Allied": {}, "Enemy": {}}
    with raw.open(newline="", encoding="utf-8") as source:
        for row in csv.DictReader(source, delimiter="\t"):
            assert row["arena"] == f"{prefix}_{family}_{seed}_00"
            action = tuple(json.loads(row["action"]))
            side = groups[row["side"]]
            assert action not in side and len(action) == 3
            assert row["menu"] in ("standard", "expanded")
            features = json.loads(row["features"]) + json.loads(row["context"])
            side[action] = row["menu"], int(row["tick"]), int(row["win"]), row["score"], features
    count = sum(map(len, groups.values()))
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {count}"
    check_count = verify_standard_actions(reference, groups) if reference else 0
    rows = []
    for side, actions in groups.items():
        menu, tick, baseline, _, _ = actions[contact.BASE]
        assert menu == "standard" and {value[1] for value in actions.values()} == {tick}
        all_rows = [dict(action=action, menu=value[0], win=value[2]) for action, value in actions.items()]
        standard = max(row["win"] for row in all_rows if row["menu"] == "standard")
        expanded = max(row["win"] for row in all_rows)
        rows.append(dict(side=side, tick=tick, baseline=baseline, standard=standard, expanded=expanded, actions=all_rows))
    case = dict(family=family, seed=seed, deployment=deployment, mixed=mixed, opponent=opponent, states=rows,
                cpu_seconds=cpu, table=raw.name, sha256=hashlib.sha256(raw.read_bytes()).hexdigest(),
                checked_standard_rows=check_count)
    Path(f"result-{name}.json").write_text(json.dumps(case, indent=2), encoding="utf-8")
    print(f"Completed {name} rows={count} verified={check_count} cpu_seconds={cpu:.2f}", flush=True)
    return case


def summarize(cases):
    rows = [row for case in cases for row in case["states"]]
    all_extra = [action for row in rows for action in row["actions"] if action["menu"] == "expanded"]
    points = {f"{name}_points": mean((row[name] + 1) / 2 for row in rows) for name in ("baseline", "standard", "expanded")}
    gains = Counter(contact.ACTIONS[action["action"][0]] for row in rows for action in row["actions"]
                    if action["menu"] == "expanded" and action["win"] > row["standard"])
    return dict(states=len(rows), **points, extra_orders=len(all_extra),
                extra_orders_beating_standard=dict(gains), states_improved=sum(row["expanded"] > row["standard"] for row in rows),
                checked_standard_rows=sum(case["checked_standard_rows"] for case in cases),
                cpu_seconds=sum(case["cpu_seconds"] for case in cases))


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    mode = request["scope"]
    assert mode in ("diagnostic", "fresh")
    old = load_old_cases() if mode == "diagnostic" else {}
    scopes = DIAGNOSTIC_CASES if mode == "diagnostic" else tuple(fresh_cases())
    cases = [evaluate(scope, old[scope] if old else None) for scope in scopes]
    report = summarize(cases)
    by_family = {family: summarize([case for case in cases if case["family"] == family]) for family in FAMILIES}
    Path("expanded-menu-index.json").write_text(json.dumps(dict(**report, scope=mode, by_family=by_family, cases=cases),
                                                            indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
