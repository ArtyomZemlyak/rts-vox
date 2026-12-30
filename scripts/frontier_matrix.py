"""Summarise frontier-run logs. Stock acceptance by default, --inspect for exploratory runs."""
from __future__ import annotations

import argparse
import csv
from hashlib import sha256
from itertools import permutations
import json
from pathlib import Path
import re

SEATS = ("Terrans", "Cybers", "Aliens", "Mycelium")
PAIRS = list(permutations(SEATS, 2))
ROLES = ("player", "rival")
STOCK = dict(hz=20, stop=12400, checkpoint=180, every=120, seconds=600,
             machine_quota=410000000, colony_quota=960000)
SAMPLE_KEYS = ("ore_iu", "fabricated_iu", "store_iu", "hubs", "fabricators",
               "active_miners", "active_fabricators", "hub_sites")
END = re.compile(r" outcome=(?:None|Some\(\((Victory|Defeat|Draw), (Headquarters|Extraction|Time)\)\)) ")
KV = re.compile(r"(?:^| )(\w+)=([^ ]+)")


def require(condition, msg):
    if not condition:
        raise ValueError(msg)


def number(value):
    require(re.fullmatch(r"[0-9]+", value), f"invalid integer {value!r}")
    return int(value)


def event(line):
    fields = KV.findall(line)
    require(len(fields) == len(dict(fields)), "duplicate field")
    return dict(fields)


def result(win, lose):
    return "Draw" if win == lose else "Victory" if win else "Defeat"


def sample(row, data, previous, notes):
    tick = number(data["tick"])
    point = dict(tick=tick, phase=data["phase"])
    require(point["phase"] in ("Fighting", "Victory", "Defeat", "Draw"), "unknown phase")
    if previous:
        require(tick > previous["tick"] and previous["phase"] == "Fighting", "progress order")
    require(data["ledger_delta_iu"] == "0", f"ledger_delta_iu={data['ledger_delta_iu']}")
    for key in ("hubs", "ledger_delta_iu", "held_iu", "sunk_iu", "colony_mined_iu", "colony_delivered_iu", "connected"):
        point[key] = number(data[key])
    colony = any(row[s] == "Mycelium" for s in ROLES)
    require(data["colony"] == str(colony).lower(), "colony seat")
    mined, delivered = point["colony_mined_iu"], point["colony_delivered_iu"]
    require(delivered <= mined and (colony or not (mined or delivered or point["connected"])), "colony totals")
    require(not previous or mined >= previous["colony_mined_iu"], "mined decreased")
    for side in ROLES:
        prefix = side + "_"
        seat = row[side]
        values = {k: number(data[prefix + k]) for k in SAMPLE_KEYS}
        point.update({prefix + k: v for k, v in values.items()})
        point["live_" + side] = number(data["live_" + side])
        built, required = map(number, data[prefix + "hub_build_iu"].split("/"))
        point[prefix + "hub_build_iu"] = f"{built}/{required}"
        require((0 <= built < required if values["hub_sites"] else built == required == 0),
                side + " inconsistent construction")
        hubs = values["hubs"]
        require(hubs <= point["live_" + side], side + " hubs exceed roster")
        require(values["fabricators"] == (hubs if seat == "Aliens" else 0), side + " fabricator role")
        require(values["active_miners"] + values["active_fabricators"] <= hubs, side + " activity exceeds hubs")
        if (values["active_miners"] if seat == "Aliens" else values["active_fabricators"]):
            notes.add(side + ":station_history_differs_from_current_role")
        require(seat == "Aliens" or values["fabricated_iu"] == 0, side + " unexpected synthesis")
        ore, goal = values["ore_iu"], row[prefix + "goal_iu"]
        if seat == "Mycelium":
            require(ore == delivered, side + " delivery mismatch")
        tenths = min(ore, goal) * 1000 // goal
        pct = f"{tenths // 10}.{tenths % 10}"
        require(data[prefix + "ore_pct"] == pct, side + " ore percentage includes non-ore or rounds incorrectly")
        point[prefix + "ore_pct"] = pct
        for key in ("ore_iu", "fabricated_iu"):
            require(not previous or values[key] >= previous[prefix + key], side + " cumulative value decreased")
        for key in ("hubs", "fabricators", "active_miners", "active_fabricators", "hub_sites", "ore_iu", "fabricated_iu"):
            metric = prefix + key
            if key not in ("ore_iu", "fabricated_iu"):
                row["peak_" + metric] = max(row.get("peak_" + metric, 0), values[key])
            if values[key]:
                row.setdefault("first_sample_" + metric, tick)
        require(point["phase"] != "Fighting" or ore < goal, side + " quota reached while fighting")
    require(point["hubs"] == point["player_hubs"] + point["rival_hubs"], "total hubs")
    return point


def finish(row, line, goals, limit, strict, notes):
    e = event(line)
    match = END.search(line)
    require(match and e["fail"] == "0" and re.fullmatch("[0-9a-f]{16}", e["hash"]), "invalid END")
    phase, reason = match.groups()
    tick = row["tick"]
    require(number(e["tick"]) == tick and e["phase"] == row["phase"] == (phase or "Fighting"), "final state")
    require(tick <= row["stop"] and tick <= limit, "late terminal")
    restored, replay = number(e["restored"]), number(e["replay_ticks"])
    require(restored == min(row["checkpoint"], tick) and replay == tick - restored, "replay interval")
    orders = number(e["orders"])
    require(not strict or orders == 0, "manual orders in auto run")
    a, b = (row[s + "_ore_iu"] for s in ROLES)
    qa, qb = (row[s + "_goal_iu"] for s in ROLES)
    if goals:
        require(set(goals) == set(ROLES), "missing objective audit side")
        lost = [goals[s] == 0 for s in ROLES]
        require(any(lost) == (reason == "Headquarters"), "objective audit differs from END")
        if any(lost):
            require(result(lost[1], lost[0]) == phase, "wrong HQ winner")
            for side in ROLES:
                if goals[side] == 0:
                    require(row.get(side + "_loss_tick") == tick, "HQ loss tick")
    if reason == "Headquarters":
        if not goals:
            notes.add("headquarters_by_END_only")
    elif a >= qa or b >= qb:
        require(reason == "Extraction" and phase == result(a >= qa, b >= qb), "quota outcome")
    elif tick == limit:
        require(reason == "Time" and phase == result(a * qb > b * qa, a * qb < b * qa), "time fractions")
    else:
        require(not reason and tick == row["stop"], "unearned ending")
    status = "stopped" if not reason else "completed" if replay else "terminal_restore_only"
    row.update(status=status, reason=reason, winner={"Victory": row["player"], "Defeat": row["rival"]}.get(phase),
               restored=restored, replay_ticks=replay, replay_verified=replay > 0,
               orders=orders, hash=e["hash"], objectives_audited=bool(goals))


def audit(lines, name="<memory>", strict=True):
    row = dict(log=name, status="incomplete", replay_verified=False, errors=[], notes=[], samples=[])
    notes, goals, crawlers, diggers = set(), {}, set(), set()
    pace, end, exit_code = None, None, None
    samples = row["samples"]
    lineno = 0
    try:
        for lineno, raw in enumerate(lines, 1):
            line = raw.strip()
            if not line.startswith("FRONTIER_"):
                if m := re.search(r"\bexit (-?\d+)\s+wall_s\b", line):
                    exit_code = int(m[1])
                    require(exit_code == 0, f"exit {exit_code}")
                continue
            tag = line.split(" ", 1)[0][9:]
            require(end is None, "more records after END")
            if tag == "FAIL":
                raise ValueError(line[:240])
            if tag == "PACE":
                require(pace is None and "player" not in row and not strict, "unexpected pace override")
                pace = event(line)
                continue
            if tag == "BEGIN":
                require("player" not in row, "multiple matches in one file")
                d = event(line)
                row.update({k: d[k] for k in ("player", "rival", "mode", "field")})
                require((row["player"], row["rival"]) in PAIRS, "invalid seats")
                row["pair"] = row["player"] + "/" + row["rival"]
                require(row["mode"] in ("Player", "Auto", "Idle", "Captured", "Suppress"), "unknown mode")
                for key in ("stop", "checkpoint", "hz", "player_goal_iu", "rival_goal_iu"):
                    row[key] = number(d[key])
                require(row["checkpoint"] < row["stop"] and row["hz"] > 0, "invalid clock")
                colony = "Mycelium" in (row["player"], row["rival"])
                allowed = ["living-veins", "authored-colony"] if colony else ["proving-ground-v2"]
                require(row["field"] in allowed, "field and seats disagree")
                if strict:
                    require(row["mode"] == "Auto" and row["field"] == allowed[0], "expected stock auto field")
                    require(all(row[k] == STOCK[k] for k in ("stop", "checkpoint", "hz")), "stock run parameters")
                for s in ROLES:
                    goal = row[s + "_goal_iu"]
                    key = "colony_quota" if row[s] == "Mycelium" else "machine_quota"
                    require(goal > 0 and (not strict or goal == STOCK[key]), s + " quota identity")
                    require(not pace or goal == number(pace[key]), s + " PACE mismatch")
                continue
            require("player" in row, "record before BEGIN")
            if tag == "PROGRESS":
                point = sample(row, event(line), samples[-1] if samples else None, notes)
                samples.append(point)
                row.update(point)
            elif tag == "GOALS":
                d = event(line)
                side = {"true": "player", "false": "rival"}[d["allied"]]
                require(d["faction"] == row[side], "objective faction")
                require(d["kind"] == ("Base" if row[side] == "Mycelium" else "Commander"), "wrong objective")
                live = number(d["live"])
                require(d["lost_last"] == str(goals.get(side, 0) > 0 and live == 0).lower(), "objective loss flag")
                goals[side] = live
                row[side + "_goals_live"] = live
                if d["lost_last"] == "true":
                    row[side + "_loss_tick"] = number(d["tick"])
            elif tag == "END":
                end = line
            elif tag in ("ORDER", "INPUT"):
                require(not strict, "manual input in stock auto run")
                if tag == "ORDER" and " order=Dig(" in line:
                    diggers.add(number(event(line)["actor"]))
            elif tag in ("CRAWLER_SPAWN", "CRAWLER_QUEUE", "CRAWLER"):
                d = event(line)
                tick = number(d["tick"])
                require(row["player"] == "Aliens", "crawler telemetry for a different player")
                if tag == "CRAWLER_QUEUE":
                    row["last_player_crawler_paid_sample_iu"] = d["paid_iu"]
                    row["last_player_crawler_work_sample"] = d["work"]
                    row["last_player_crawler_queue_tick"] = tick
                else:
                    crawlers.add(number(d["actor"]))
                    if tag == "CRAWLER_SPAWN":
                        row.setdefault("first_player_crawler_spawn", tick)
                    elif d["cutting"] == "true":
                        row.setdefault("first_sample_player_crawler_cutting", tick)
        require("player" in row and samples, "missing BEGIN or progress")
        require(end, "no END receipt")
        if strict:
            expected = set(range(0, row["tick"] + 1, STOCK["every"])) | {row["tick"], min(row["tick"], row["checkpoint"])}
            require([p["tick"] for p in samples] == sorted(expected), "missing or extra progress ticks")
        limit = number(pace["seconds"]) if pace else STOCK["seconds"]
        if not strict and not pace and row["field"] == "authored-colony":
            notes.add("custom_deadline_not_in_BEGIN")
            limit = row["tick"] if ", Time))" in end else max(limit * row["hz"], row["tick"] + 1)
        else:
            limit *= row["hz"]
        finish(row, end, goals, limit, strict, notes)
        if crawlers:
            row["player_crawler_actors_seen"] = sorted(crawlers)
            row["player_crawler_dig_actors"] = sorted(diggers & crawlers)
        if exit_code is None:
            notes.add("no_wrapper_exit")
        if row["tick"] <= row["checkpoint"] and row.get("reason"):
            notes.add("ended_at_or_before_checkpoint")
        if row["status"] == "stopped":
            notes.add("no_terminal_outcome")
        for s in ROLES:
            if not row[s + "_ore_iu"]:
                notes.add(s + ":no_ore")
            if row[s] == "Aliens" and not row[s + "_fabricated_iu"]:
                notes.add(s + ":no_synthesis")
            if row[s] != "Mycelium" and not row["peak_" + s + "_hubs"]:
                notes.add(s + ":no_hub_sample")
            if row[s] == "Mycelium" and row["colony_mined_iu"] and not row["colony_delivered_iu"]:
                notes.add(s + ":mined_without_delivery")
    except (KeyError, ValueError, OSError) as exc:
        row["errors"].append(f"line {lineno}: {exc}")
        status = "incomplete" if str(exc) in ("missing BEGIN or progress", "no END receipt") else "invalid"
        if "battle unfinished" in str(exc):
            status = "stopped_without_receipt"
        row.update(status=status, replay_verified=False)
    row.update(notes=sorted(notes), samples_checked=len(samples), exit_code=exit_code)
    return row


def load(path, strict=True):
    try:
        raw = path.read_bytes()
        enc = "utf-16" if raw[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8-sig"
        row = audit(raw.decode(enc).splitlines(), path.name, strict)
        row["log_sha256"] = sha256(raw).hexdigest()
        return row
    except (OSError, UnicodeError) as exc:
        return dict(log=path.name, status="incomplete", replay_verified=False, samples=[],
                    errors=[str(exc)], notes=[])


def matrix(rows, strict=True, manifest=None):
    groups = {pair: [] for pair in PAIRS}
    unseated = []
    for r in rows:
        pair = (r.get("player"), r.get("rival"))
        groups.get(pair, unseated).append(r)
    rows = [r for g in [*groups.values(), unseated] for r in sorted(g, key=lambda x: x["log"])]
    missing = ["/".join(pair) for pair, g in groups.items() if not g]
    duplicates = ["/".join(pair) for pair, g in groups.items() if len(g) > 1]
    hashes = {}
    for r in rows:
        if r.get("hash") and not r["errors"]:
            hashes.setdefault(r["hash"], []).append(r["pair"])
    shared = {h: sorted(set(g)) for h, g in hashes.items() if len(set(g)) > 1}
    errors = sum(bool(r["errors"]) for r in rows)
    complete = sum(r["status"] == "completed" and r["replay_verified"] and not r["errors"] for r in rows)
    ok = strict and not (errors or unseated or missing or duplicates) and complete == 12
    return dict(schema="frontier-12-v1", strict=strict, stock_protocol=STOCK if strict else None,
                manifest=manifest, artifact_hashes_verified=False, passed=ok,
                completed_with_replay=complete, errors=errors, missing=missing,
                duplicates=duplicates, shared_state_hashes=shared, matches=rows)


def write(out, report):
    out.mkdir(parents=True, exist_ok=True)
    (out / "summary.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
    rows = report["matches"]
    front = ["player", "rival", "field", "mode", "tick", "status", "phase", "reason",
             "winner", "hash", "restored", "replay_ticks", "replay_verified", "log", "errors", "notes"]
    columns = front + sorted(set().union(*(r.keys() for r in rows)) - set(front) - {"samples"})
    with (out / "summary.csv").open("w", encoding="utf-8-sig", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=columns)
        writer.writeheader()
        for r in rows:
            writer.writerow({k: "|".join(map(str, v)) if isinstance(v, list) else v
                             for k, v in r.items() if k != "samples"})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="*", type=Path, help="logs or isolated directories containing *.log")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--inspect", action="store_true", help="exploratory, never a 12-pair pass")
    parser.add_argument("--manifest", type=Path, help="JSON with matches [{player,rival,log}] relative to manifest")
    args = parser.parse_args()
    strict = not args.inspect
    if bool(args.logs) == bool(args.manifest):
        parser.error("choose logs or --manifest")
    rows = []
    if args.manifest:
        supplied = json.loads(args.manifest.read_text(encoding="utf-8-sig"))
        if not isinstance(supplied, dict) or not isinstance(supplied.get("matches"), list):
            parser.error("manifest must contain matches[]")
        for entry in supplied["matches"]:
            if not isinstance(entry, dict) or not {"player", "rival", "log"}.issubset(entry):
                parser.error("missing player, rival or log in manifest entry")
            path = args.manifest.parent / entry["log"]
            row = load(path, strict)
            row["log"] = entry["log"]
            for key in ("player", "rival", "field", "hash", "log_sha256"):
                if key in ("player", "rival") or key in entry:
                    if str(entry[key]).casefold() != str(row.get(key, "")).casefold():
                        row["errors"].append("manifest mismatch: " + key)
                        row["status"] = "invalid"
            rows.append(row)
    else:
        for path in args.logs:
            for log in sorted(path.glob("*.log")) if path.is_dir() else [path]:
                rows.append(load(log, strict))
    if not rows:
        parser.error("no logs")
    report = matrix(rows, strict, args.manifest.name if args.manifest else None)
    write(args.out, report)
    for row in report["matches"]:
        print(row["log"], row["status"], row.get("tick"), row.get("phase"), row.get("reason"),
              *row["errors"], *row["notes"])
    print("passed", report["passed"], "verified", report["completed_with_replay"],
          "errors", report["errors"], "missing", len(report["missing"]), "duplicates", len(report["duplicates"]))
    if report["errors"]:
        return 2
    return int(strict and not report["passed"])


if __name__ == "__main__":
    raise SystemExit(main())
