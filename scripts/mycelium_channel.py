"""Trace the actual new parent chain at first collection, including bends.

Run after mycelium-basins. The chain starts at the carrier named by a native
receipt, and stops at the first tissue connected before local discovery. After pickup,
a change of parent, disconnection or reuse ends observation of this chain.
Traffic is measured on the cells. Unlabelled packets can share the same path.
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
from hashlib import sha256
import json
from math import dist
from pathlib import Path

if __package__:
    from .mycelium_contact import Rows, audit, require
    from .mycelium_resilience import SCOUT
else:
    from mycelium_contact import Rows, audit, require
    from mycelium_resilience import SCOUT


@dataclass
class Segment:
    xyz: tuple[int, int, int]
    born: int
    parent: int
    used: int | None = None
    strong: int = 0


class Network:
    def __init__(self):
        self.linked = {}
        self.roles = {}

    def apply(self, t, nodes, strands):
        changed = set()
        for _, i, x, y, z, _, linked, parent, _ in nodes:
            if not linked:
                self.linked.pop(i, None)
                continue
            xyz = x, y, z
            s = self.linked.get(i)
            if s is None or s.xyz != xyz:
                self.linked[i] = Segment(xyz, t, parent)
                changed.add(i)
            else:
                s.parent = parent
        for _, i, mask, band in strands:
            self.roles[i] = mask, band
            if i in self.linked:
                changed.add(i)
        for i in changed:
            s = self.linked[i]
            mask, band = self.roles[i]
            if i and not mask & SCOUT and s.used is None:
                s.used = t
            s.strong = int(band >= 2)

    def route(self, carrier, seen):
        path = []
        ids = set()
        i = carrier
        while True:
            require(i in self.linked and i not in ids, f"broken parent chain through {i}")
            s = self.linked[i]
            if s.born < seen:
                return (i, s), path
            path.append((i, s))
            ids.add(i)
            i = s.parent
            require(i in self.linked and 0 < dist(s.xyz, self.linked[i].xyz) <= 3**0.5,
                    "non-adjacent parent")


class Channel:
    def __init__(self, record, carrier, network):
        c = record["contact"]
        self.picked = record["pickup"]["tick"]
        seen = c["tick"]
        (i, old), self.path = network.route(carrier, seen)
        self.anchor = (i, old)
        self.changes = []
        self.report = dict(basin=record["basin"], seen=seen, pickup=self.picked,
                           face=record["pickup"]["xyz"], anchor=old.xyz,
                           sensors=len(c["sensors"]), candidates=c["sensors"],
                           anchor_in_range=any(i == q["id"] and old.xyz == tuple(q["xyz"])
                                               for q in c["sensors"]),
                           length=len(self.path), changes=self.changes,
                           chain=[dict(slot=k, xyz=s.xyz, since=s.born) for k, s in self.path])
        self.report["distance_dm"] = round(sum(dist(a.xyz, b.xyz)
            for (_, a), (_, b) in zip(self.path, self.path[1:] + [self.anchor])), 2)
        # Exclude tissue carrying other goods before this first pickup.
        self.fresh = bool(self.path) and all(s.used is None for _, s in self.path)
        self.report["fresh"] = self.fresh
        if self.fresh:
            births = sorted(s.born for _, s in self.path)
            for j, tick in enumerate(births, 1):
                if j == len(births) or births[j] != tick:
                    self.changes.append([tick, j, 0, 0])

    def observe(self, t, network):
        if not self.fresh:
            return False
        parent, old = self.anchor
        if network.linked.get(parent) is not old:
            self.report["ended"] = t
            return False
        for i, s in reversed(self.path):
            if network.linked.get(i) is not s or s.parent != parent:
                self.report["ended"] = t
                return False
            parent = i
        n = len(self.path)
        used = sum(s.used is not None for _, s in self.path)
        strong = sum(s.strong for _, s in self.path)
        require(0 <= strong <= used <= n, "reinforced scout")
        if self.changes[-1][1:] != [n, used, strong]:
            self.changes.append([t, n, used, strong])
        for ok, key in [(used, "started"), (used == n, "crossed"), (strong == n, "reinforced")]:
            if ok:
                self.report.setdefault(key, t)
        return strong < n


def measure(folder, tuning):
    checked = audit(folder, tuning)
    require(not checked["issues"], "resolve contact or receipt discrepancies first")
    require((folder / "receipts.csv").is_file(), "native v1 receipts required")
    wanted = {}
    for b in checked["basins"]:
        c, p = b["contact"], b["pickup"]
        if c and p and c["sensors"] and c["tick"] < p["tick"] and all(
                f["event"] == "sensed" for f in c["faces"]):
            wanted[p["tick"]] = b
    nodes, strands, receipts = (Rows(folder, k) for k in ("nodes", "strands", "receipts"))
    channels, reports = [], []
    net = Network()
    for t in range(checked["through_tick"] + 1):
        net.apply(t, nodes.at(t), strands.at(t))
        rows = list(receipts.at(t))
        if t in wanted:
            item = Channel(wanted.pop(t), rows[0][-2], net)
            channels.append(item)
            reports.append(item.report)
        channels = [item for item in channels if item.observe(t, net)]
        if not channels and not wanted:
            break
    files = ("source.ron", "proof.csv", "verified.txt", "receipts.csv")
    return dict(through=checked["through_tick"], settings=checked["settings"],
                basins=len(checked["basins"]), channels=reports,
                inputs={p: sha256((folder / p).read_bytes()).hexdigest() for p in files})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recording", type=Path)
    parser.add_argument("--tuning", type=Path, required=True)
    parser.add_argument("--json", type=Path)
    args = parser.parse_args()
    result = measure(args.recording, args.tuning)
    print("basin seen pickup cells used crossed reinforced ends anchor_in_range")
    for r in result["channels"]:
        print(*(r.get(k, "-") for k in ("basin", "seen", "pickup", "length", "started",
                                        "crossed", "reinforced", "ended", "anchor_in_range")))
    if args.json:
        args.json.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
