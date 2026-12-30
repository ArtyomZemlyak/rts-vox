"""Audit previous-tick sensing and physical pickup in native mycelium-basins logs.

python scripts/mycelium_contact.py out/field/1 out/field/10 --tuning data/range-mycelium-growth.ron
Uses the tuning supplied by the caller. Sensor proximity alone cannot prove
line of sight or name the first sensor. Native v1 receipts bind each confirmed
edit to the actual carrier and packet at the end of that step. Older logs
can only be checked for a unique adjacent packet.
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import json
from math import sqrt
from pathlib import Path
import re

if __package__:
    from .mycelium_resilience import FRONT, TICKS, stream
else:
    from mycelium_resilience import FRONT, TICKS, stream


HEADINGS = {
    "nodes": "tick id x y z live connected parent strength",
    "strands": "tick id mask band",
    "sensed": "tick x y z material present",
    "cargo": "tick x y z material mass",
    "harvest": "tick basin x y z material mass",
    "receipts": "tick x y z material mass carrier packet",
    "branches": "tick fronts connected_tips forks nonroot_forks farthest_fork_dm covered unassigned_mass",
}
BASINS = ("basin x0 y0 z0 x1 y1 z1 material initial_cells first_tick "
          "mined_cells mined_mass remaining_cells")


def require(ok, why):
    if not ok:
        raise ValueError(why)


def read_settings(folder, tuning):
    """Read only the scalar fields of the native canonical RON files."""
    def text(file):
        return re.sub(r"//[^\n]*|/\*.*?\*/", "", file.read_text(encoding="utf-8-sig"), flags=re.S)

    def number(raw, name):
        values = re.findall(r"\b" + name + r"\s*:\s*([0-9][0-9_]*)\s*[,)]", raw)
        require(len(values) == 1 and int(values[0]) > 0, f"missing or invalid RON field {name}")
        return int(values[0])

    source = text(folder / "source.ron")
    match = re.search(r"\bcolony\s*:\s*Some\s*\(\s*\(", source)
    require(match, "missing canonical colony seed")
    # Canonical Seed has no strings, but contains a tuple for the root and
    # optionally another struct inside Some. Stop at the matching delimiter.
    depth = 1
    for i in range(match.end(), len(source)):
        depth += int(source[i] == "(") - int(source[i] == ")")
        if depth == 0:
            break
    require(depth == 0, "unterminated colony seed")
    seed = source[match.end():i + 1]
    growth = seed if re.search(r"\bgrowth\s*:\s*Some\s*\(", seed) else text(tuning)
    surveyed = re.findall(r"\bsurveyed\s*:\s*(\w+)", seed)
    require(surveyed in ([], ["true"], ["false"]), "invalid surveyed flag")
    smell, limit = number(growth, "smell"), number(growth, "range_limit")
    require(smell <= limit, "smell exceeds range_limit")
    return dict(smell=smell, range_limit=limit, reach=number(seed, "reach"),
                surveyed=surveyed == ["true"])


def radius(root, at, settings):
    dx, dz = abs(root[0] - at[0]), abs(root[2] - at[2])
    extension = max(dx, dz) + min(dx, dz) * 3 // 8
    return min(settings["smell"] + extension // 3, settings["range_limit"], settings["reach"])


def distance2(p, q):
    return sum((a - b)**2 for a, b in zip(p, q))


def neighbour(node, ore):
    return (abs(node[0] - ore[0]) + abs(node[2] - ore[2]) == 1
            and abs(node[1] - ore[1] - 1) <= 1)


def unveiled(p, cut):
    return (p[0] == cut[0] and p[2] == cut[2] and p[1] == cut[1] - 1
            or p[1] == cut[1] and neighbour(p, cut))


class Rows:
    def __init__(self, folder, name):
        self.it = stream(folder, name, HEADINGS[name])
        self.row = next(self.it, None)
        require(self.row is None or self.row[0] >= 0, f"negative tick in {name}.csv")

    def at(self, tick):
        while self.row and self.row[0] == tick:
            row = self.row
            self.row = next(self.it, None)
            yield row


class Tissue:
    """Slots and roles are separate delta streams. Never infer a tip from degree."""
    def __init__(self):
        self.slots, self.live, self.linked = {}, {}, {}
        self.roles, self.front = set(), set()
        self.cells = Counter()

    def update(self, tick, nodes, roles, totals, fronts):
        size, live, connected = totals
        seen = set()
        for _, i, x, y, z, alive, linked, _, _ in nodes:
            require(0 <= i < size and i not in seen and 0 <= linked <= alive <= 1,
                    f"bad node delta at {tick}")
            seen.add(i)
            if i in self.live:
                old = self.live[i]
                self.cells[old] -= 1
                if not self.cells[old]:
                    del self.cells[old]
            if alive:
                self.cells[x, y, z] += 1
            self.slots[i] = (x, y, z)
            for group, present in ((self.live, alive), (self.linked, linked)):
                if present:
                    group[i] = (x, y, z)
                else:
                    group.pop(i, None)
        seen.clear()
        for _, i, mask, band in roles:
            require(0 <= i < size and i not in seen and 0 <= mask < 16 and band >= 0,
                    f"bad strand delta at {tick}")
            seen.add(i)
            self.roles.add(i)
            (self.front.add if mask & FRONT else self.front.discard)(i)
        require(len(self.slots) == len(self.roles) == size and len(self.live) == live
                and len(self.linked) == connected and (not connected or 0 in self.linked)
                and sum(i in self.linked for i in self.front) == fronts,
                f"node, role or front census differs at {tick}")


class Deposits:
    def __init__(self, folder):
        self.boxes = {}
        self.columns = defaultdict(list)
        totals = Counter()
        for row in stream(folder, "basins", BASINS):
            i = row[0]
            require(len(row) == 13 and i == len(self.boxes)
                    and all(row[j] < row[j+3] for j in (1, 2, 3)), "invalid basin")
            self.boxes[i] = row
        for i, x, z, n in stream(folder, "columns", "basin x z cells"):
            box = self.boxes.get(i)
            ids = self.columns[x, z]
            require(box and i not in ids and box[1] <= x < box[4] and box[3] <= z < box[6]
                    and 0 < n <= box[5] - box[2], f"invalid column in basin {i}")
            ids.append(i)
            totals[i] += n
        for i, row in self.boxes.items():
            require(totals[i] == max(0, row[8]), f"incomplete columns in basin {i}")

    def identify(self, p, material):
        candidates = [i for i in self.columns.get((p[0], p[2]), ())
                      if self.boxes[i][7] == material and self.boxes[i][2] <= p[1] < self.boxes[i][5]]
        return candidates[0] if len(candidates) == 1 else None


def first_event(t, events, net, settings):
    """Consider all possible initial faces. Uncover runs after extraction."""
    result = dict(tick=t, faces=events, previous=t-1 if t else None, sensors=[],
                  nearest_tissue_dm=None, reason=None)
    if settings["surveyed"] or not t or 0 not in net.linked:
        result["reason"] = ("surveyed" if settings["surveyed"] else
                            "initial_state" if not t else "no_connected_root")
        return result
    root = net.linked[0]  # source.ron precedes client ground-level rebasing
    allowed = [e["xyz"] for e in events if e["event"] != "uncover_possible"]
    if not allowed:
        result["reason"] = "uncover_possible"
        return result
    positions = [p for p in allowed if distance2(root, p) <= settings["reach"]**2]
    if not positions:
        result["reason"] = "outside_root_reach"
        return result
    result["nearest_tissue_dm"] = round(sqrt(min(distance2(q, p)
            for p in positions for q in net.linked.values())), 3)
    for i in sorted(net.front | {0}):
        q = net.linked.get(i)
        if q is None:
            continue
        r = radius(root, q, settings)
        for p in positions:
            d2 = distance2(q, p)
            if d2 <= r*r:
                result["sensors"].append(dict(id=i, xyz=q, target=p, radius_dm=r,
                                              distance_dm=round(sqrt(d2), 3)))
    if not result["sensors"]:
        result["reason"] = ("harvest_without_previous_sensor" if events[0]["event"] == "harvest"
                            else "no_previous_sensor")
    return result


def confirm_receipt(dig, cargo, live, receipt):
    """One removal per tick, appended after transport. No cross-tick slot identity."""
    t, _, x, y, z, material, mass = dig
    require(len(receipt) == 8 and receipt[:6] == (t, x, y, z, material, mass),
            f"receipt differs from extraction at {t}")
    carrier, packet = receipt[-2:]
    require(carrier in live and neighbour(live[carrier], (x, y, z)),
            f"invalid receipt carrier at {t}")
    require(0 <= packet == len(cargo) - 1
            and cargo[packet] == (t, *live[carrier], material, mass),
            f"receipt differs from appended packet at {t}")
    return "credited_packet", live[carrier]


def pickup(dig, cargo, live_cells, lost):
    _, _, x, y, z, material, mass = dig
    p = x, y, z
    if material <= 0 or min(p) < 0:
        return "unlocated_extraction", None
    possible = [row for row in cargo if row[4:] == (material, mass) and neighbour(row[1:4], p)]
    if not possible:
        return "no_adjacent_packet", None
    if len(possible) != 1:
        return "ambiguous_packets", None
    q = possible[0][1:4]
    if q not in live_cells:
        return "no_live_carrier", None
    # resolve appends at the back after transport. The export has no
    # transaction id. A disappearing packet could have been the new one.
    if lost or cargo[-1] != possible[0]:
        return "packet_origin_uncertain", None
    return "unique_adjacent", q


def audit(folder, tuning, stop=None):
    settings = read_settings(folder, tuning)
    verified = (folder / "verified.txt").read_text(encoding="utf-8")
    match = re.search(r"\bticks=(\d+)\b", verified)
    end = int(match[1]) if match else -1
    limit = end if stop is None else stop
    require(0 <= limit <= end, "missing native endpoint or requested stop outside recording")
    deposits, net = Deposits(folder), Tissue()
    receipt_version = re.findall(r"\breceipts=(\S+)", verified)
    require(receipt_version in ([], ["v1"]), "unknown receipt format")
    require(bool(receipt_version) == (folder / "receipts.csv").is_file(),
            "receipt declaration and file must agree")
    streams = {name: Rows(folder, name) for name in HEADINGS
               if name != "receipts" or receipt_version}
    known, first, earliest = set(), {}, {}
    totals, counts, checks = Counter(), Counter(), Counter()
    issues = []
    mined = lost = unknown_mass = 0
    clock = stream(folder, "ticks", TICKS)
    for t in range(limit + 1):
        tick = next(clock, None)
        require(tick and len(tick) == len(TICKS.split()) and tick[0] == t, f"missing tick {t}")
        _, slots, alive, connected, sources, mass, transit, delivered, losses, *_ = tick
        branch, = streams["branches"].at(t)
        require(len(branch) == 8, f"bad branch census at {t}")
        digs = list(streams["harvest"].at(t))
        cargo = list(streams["cargo"].at(t))
        require(all(len(row) == 6 and row[4] > 0 and row[5] > 0 for row in cargo)
                and sum(row[5] for row in cargo) == transit
                and losses >= lost and delivered >= 0 and mass == transit + delivered + losses,
                f"cargo balance differs at {t}")
        require(len(digs) <= 1 and mass - mined == sum(row[-1] for row in digs),
                f"extraction balance differs at {t}")
        events = defaultdict(list)
        cut = None
        basin = None
        if digs:
            _, recorded, x, y, z, mat, amount = dig = digs[0]
            require(amount > 0 and recorded >= -1 and (recorded == -1 or mat > 0),
                    f"invalid extraction at {t}")
            cut = x, y, z
            if recorded >= 0:
                counts[recorded] += 1
                totals[recorded] += amount
                require(recorded in deposits.boxes, f"missing basin {recorded}")
                require(deposits.boxes[recorded][7] == mat,
                        f"extraction material differs at {t}")
                if deposits.identify(cut, mat) == recorded:
                    basin = recorded
                    events[basin].append(dict(event="harvest", xyz=cut))
            else:
                unknown_mass += amount
            if basin is None:
                issues.append(dict(tick=t, reason="unassigned_harvest", xyz=cut))
        for _, x, y, z, mat, present in streams["sensed"].at(t):
            face = (x, y, z), mat
            require(present in (0, 1) and bool(present) != (face in known), f"bad face delta at {t}")
            if present:
                known.add(face)
                i = deposits.identify(*face)
                if i is None:
                    issues.append(dict(tick=t, reason="unassigned_face", xyz=face[0]))
                elif i not in first:
                    kind = "uncover_possible" if cut and unveiled(face[0], cut) else "sensed"
                    events[i].append(dict(event=kind, xyz=face[0]))
            else:
                known.remove(face)
        require(len(known) == sources and branch[-2:] == (len(counts), unknown_mass),
                f"face or extraction census differs at {t}")
        for i, candidates in events.items():
            if i not in first:
                seen = first[i] = first_event(t, candidates, net, settings)
                if seen["reason"]:
                    issues.append(dict(tick=t, basin=i, reason=seen["reason"]))
        # Only now apply tick t. Newly grown tissue cannot witness its own discovery.
        net.update(t, streams["nodes"].at(t), streams["strands"].at(t), (slots, alive, connected), branch[1])
        if t == 0:
            require(0 in net.linked, "missing live initial root")
            root = net.linked[0]
        require(net.slots.get(0) == root, f"root moved at {t}")
        if receipt_version:
            receipts = list(streams["receipts"].at(t))
            require(len(receipts) == len(digs), f"receipt count differs at {t}")
        if digs:
            if receipt_version:
                status, carrier = confirm_receipt(dig, cargo, net.live, receipts[0])
            else:
                status, carrier = pickup(dig, cargo, net.cells, losses > lost)
            checks[status] += 1
            if carrier is None:
                issues.append(dict(tick=t, basin=basin, reason=status, xyz=cut))
            if basin is not None and basin not in earliest:
                earliest[basin] = dict(tick=t, xyz=cut, status=status, carrier=carrier)
        mined, lost = mass, losses
    if limit == end:
        require(next(clock, None) is None and all(cursor.row is None for cursor in streams.values()),
                "unexpected rows after verified end")
    report = []
    for i, box in deposits.boxes.items():
        if limit == end:
            observed = earliest.get(i, {}).get("tick", -1)
            require((box[10], box[11]) == (counts[i], totals[i])
                    and (box[8] < 0 or observed == box[9]), f"harvest summary differs for basin {i}")
        seen, dig = first.get(i), earliest.get(i)
        delay = dig["tick"] - seen["tick"] if seen and dig and seen["sensors"] else None
        if box[8] < 0:
            issues.append(dict(basin=i, reason="unmeasured_basin"))
        report.append(dict(basin=i, contact=seen, pickup=dig, delay_ticks=delay))
    if settings["surveyed"] and not first:
        issues.append(dict(reason="surveyed"))
    return dict(recording=str(folder), through_tick=limit, final_tick=end, root=root, settings=settings,
                basins=report, pickups=dict(checks), issues=issues)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recordings", type=Path, nargs="+")
    parser.add_argument("--tuning", type=Path, required=True, help="Growth RON used for this recording")
    parser.add_argument("--stop", type=int, help="audit only ticks 0..N inclusive")
    parser.add_argument("--json", action="store_true", help="include all candidate positions and radii")
    parser.add_argument("--strict", action="store_true", help="exit 1 on any unverified event")
    args = parser.parse_args()
    try:
        reports = [audit(folder, args.tuning, args.stop) for folder in args.recordings]
    except (OSError, ValueError, IndexError) as exc:
        parser.error(str(exc))
    if args.json:
        print(json.dumps(reports, ensure_ascii=False))
    else:
        for result in reports:
            print(f"{result['recording']}  t0..{result['through_tick']} / {result['final_tick']}")
            for b in result["basins"]:
                c, dig = b["contact"], b["pickup"]
                if c is None:
                    print(f"  {b['basin']} no recorded contact")
                    continue
                ids = sorted({s["id"] for s in c["sensors"]})
                print(f"  {b['basin']} {c['faces'][0]['event']} t{c['tick']} sensors(t-1)={ids} "
                      f"nearest_dm={c['nearest_tissue_dm']} extraction={dig and dig['tick']} "
                      f"delay={b['delay_ticks']}")
            print("  pickups", result["pickups"])
            for issue in result["issues"]:
                print("  unverified", issue)
    return int(args.strict and any(r["issues"] for r in reports))


if __name__ == "__main__":
    raise SystemExit(main())
