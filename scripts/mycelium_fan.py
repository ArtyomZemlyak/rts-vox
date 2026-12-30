"""Audit first-contact fan geometry and paid packet paths in mycelium-basins.
Records without receipts can only provide an inferred route.
python scripts/mycelium_fan.py out/10 --tuning data/range-mycelium-growth.ron --out report
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import csv
from math import dist, hypot, isqrt
from pathlib import Path
import re
from statistics import mean
import sys

FRONT, FLOW, SCOUT = 1, 4, 8


def check(ok, why):
    if not ok:
        raise ValueError(why)


def step(a, b):
    dx, dy, dz = (abs(x-y) for x, y in zip(a, b))
    check(max(dx,dz) == 1 and dy <= 1, f"nonlocal edge {a}, {b}")
    return dist(a,b)


class Graph:
    """Only the current snapshot, plus each slot's observed incarnation."""
    def __init__(self):
        self.xyz, self.slot, self.parent, self.born = {}, {}, {}, {}
        self.live, self.connected, self.flow = set(), set(), set()
        self.child, self.cross = defaultdict(set), defaultdict(set)
        self.mask, self.band = {}, {}
        self.promoted = set()
        self.ends = 0

    def update(self, t, nodes, roles, links):
        changed = set()
        for _,i,x,y,z,live,connected,j,_ in nodes:
            p = x,y,z
            changed.add(i)
            if i in self.live:
                self.slot.pop(self.xyz[i])
            if live and (i not in self.live or self.xyz[i] != p):
                self.born[i] = t
            self.ends += (connected - (i in self.connected))*len(self.cross[i])
            for group,flag in ((self.live,live),(self.connected,connected)):
                (group.add if flag else group.discard)(i)
            old = self.parent.get(i,-1)
            if old != j:
                if old >= 0:
                    self.child[old].remove(i)
                if j >= 0:
                    check(connected, f"disconnected parent at {t}")
                    self.child[j].add(i)
            self.xyz[i], self.parent[i] = p,j
        for i in changed & self.live:
            p = self.xyz[i]
            check(p not in self.slot, f"ambiguous carrier at {t}")
            self.slot[p] = i
        self.promoted.clear()
        for _,i,mask,band in roles:
            if band >= 2 and (self.band.get(i,0)<2 or self.born.get(i)==t):
                self.promoted.add(i)
            changed.add(i)
            self.mask[i], self.band[i] = mask,band
            (self.flow.add if mask & FLOW else self.flow.discard)(i)
        for _,i,j,present in links:
            check(0 <= i < j and present in (0,1) and bool(present) != (j in self.cross[i]),
                  f"bad crosslink at {t}")
            if present:
                check(i in self.live and j in self.live and (i in self.connected)==(j in self.connected)
                      and self.parent[i]!=j and self.parent[j]!=i, f"invalid bridge at {t}")
                step(self.xyz[i], self.xyz[j])
            for u,v in ((i,j),(j,i)):
                (self.cross[u].add if present else self.cross[u].remove)(v)
                if u in self.connected:
                    self.ends += 1 if present else -1
        return changed

    def edges(self, i):
        j = self.parent[i]
        return self.child[i] | self.cross[i] | ({j} if j >= 0 else set())

    def edge(self, i, j):
        return i,self.born[i],j,self.born[j]


def disk_area(x,z,r,w,h):
    total = 0
    for dx in range(max(-r,-x),min(r,w-x-1)+1):
        dz = isqrt(r*r-dx*dx)
        total += min(z+dz,h-1)-max(z-dz,0)+1
    return total


def inside(p, center, r):
    return (p[0]-center[0])**2+(p[2]-center[2])**2 <= r*r


def arrival(g, start, center, r, seen=0):
    """Actual incoming run excludes any split at the pickup itself."""
    check(start in g.connected, "detached start")
    i, length, run, spine = start, 0., True, {start}
    end, new, suffix = start, True, 0.
    while i != 0:
        j = g.parent[i]
        check(j in g.connected and j not in spine, "broken parent chain")
        distance = step(g.xyz[i],g.xyz[j])
        if run:
            length += distance
            new = new and g.born[i] >= seen
            if new:
                suffix += distance
            end = j
            run = j != 0 and len(g.edges(j)) == 2
        spine.add(j)
        i = j
    # Induced local component prevents unrelated nearby stems from widening the fan.
    local, stack = {start}, [start]
    while stack:
        for j in g.edges(stack.pop()):
            if j not in local and j in g.connected and inside(g.xyz[j],center,r):
                local.add(j)
                stack.append(j)
    sides = [j for j in local-spine if g.mask[j] & SCOUT]
    tips = [j for j in sides if g.mask[j] & FRONT]
    x,_,z = g.xyz[start]
    dx, dz = x-g.xyz[end][0], z-g.xyz[end][2]
    axis = hypot(dx,dz)
    def width(indices):
        if not axis:
            return None
        projected = [0.] + [((g.xyz[j][2]-z)*dx-(g.xyz[j][0]-x)*dz)/axis for j in indices]
        return round(max(projected)-min(projected),3)
    return dict(run_dm=round(length,3), fresh_suffix_dm=round(suffix,3),
                straight=round(dist(g.xyz[start],g.xyz[end])/length,5) if length else None,
                stop_at="root" if end==0 else "joint", carrier_degree=len(g.edges(start)),
                local_nodes=len(local), side_scouts=len(sides), side_fronts=len(tips),
                side_width_dm=width(sides), front_width_dm=width(tips))


class Trace:
    def __init__(self):
        self.queue = []
        self.gaps = Counter()
        self.first_gap = None
        self.received = Counter()
        self.first = {}
        self.paid = defaultdict(set)
        self.strong = defaultdict(set)
        self.promoted = defaultdict(set)

    def move(self, g, hops, amount, loss, cargo):
        """Mirrors transfer -> destroy_lost -> first arrived -> append new.
        Ambiguous packets may occupy queue positions, never own a paid path.
        """
        if loss:
            return "loss"
        used = set()
        for packet in self.queue:
            i,_,_,owner,path = packet
            if i not in g.live or g.born[i] == self.tick:
                return "cut"
            for _ in range(hops):
                j = g.parent[i]
                if j < 0:
                    break
                if i not in g.flow or g.mask[i] & SCOUT or not g.band[i] or j not in g.connected:
                    return "missing_flow"
                used.add(i)
                if owner is not None:
                    step(g.xyz[i],g.xyz[j])
                    edge = g.edge(i,j)
                    # Crossing the reinforced threshold on this tick
                    # differs from using a previously reinforced edge.
                    path[edge] = path.get(edge,0) | (g.band[i]>=2) | (2 if i in g.promoted else 0)
                i = j
            packet[0] = i
        if used != g.flow:
            return "unexpected_flow"
        arrived = None
        if amount:
            arrived = next((p for p in self.queue if p[0]==0), None)
            if not arrived or amount > arrived[2]:
                return "credit"
            arrived[2] -= amount
            if not arrived[2]:
                self.queue.remove(arrived)
        if len(cargo)!=len(self.queue) or any(
                p[0]!=k or p[1]!=m or p[2]!=a for p,(k,m,a) in zip(self.queue,cargo)):
            return "queue"
        if arrived and arrived[3] is not None:
            i,_,_,owner,path = arrived
            self.received[owner] += amount
            if owner not in self.first:
                self.first[owner] = self.tick, frozenset(path)
            self.paid[owner].update(path)
            self.strong[owner].update(e for e,b in path.items() if b & 1)
            self.promoted[owner].update(e for e,b in path.items() if b & 2)
        return None

    def advance(self,t,g,hops,amount,loss,cargo,birth,owner):
        self.tick = t
        after = [(g.slot.get(row[1:4]),row[4],row[5]) for row in cargo]
        old = after[:-1] if birth else after
        gap = ("unidentified_extraction" if birth and owner is None else
               self.move(g,hops,amount,loss,old))
        if gap:
            self.gaps[gap] += 1
            if self.first_gap is None:
                self.first_gap = t
            self.queue = [[i,m,a,None,{}] for i,m,a in old]
        if birth and after:
            self.queue.append([*after[-1],owner,{}])


def measure(folder,tuning,stop,r,c):
    check(r>0,"positive radius required")
    receipt = (folder/"receipts.csv").is_file()
    declared = re.findall(r"\breceipts=(\S+)",(folder/"verified.txt").read_text(encoding="utf8"))
    check(declared == (["v1"] if receipt else []), "receipt file/version mismatch")
    check(not receipt or hasattr(c,"confirm_receipt"), "use the contact reader with receipt v1 support")
    # One validation pass through the official contact reader. Its event
    # coordinates are fixed before measuring any pre-contact coverage.
    report = c.audit(folder,tuning,stop)
    stop = report["through_tick"]
    cfg = report["settings"]
    source = (folder/"source.ron").read_text(encoding="utf-8-sig")
    raw = re.sub(r"//[^\n]*|/\*.*?\*/","",source,flags=re.S)
    if re.search(r"\bgrowth\s*:\s*Some\s*\(",raw):
        for key in ("smell","range_limit"):
            embedded = re.search(r"\b"+key+r"\s*:\s*([\d_]+)",raw)
            check(embedded and int(embedded[1])==cfg[key],"recorded sensor settings disagree with the map")
    values = re.findall(r"\bhops_per_tick\s*:\s*([\d_]+)\s*[,)]",raw)
    check(len(values)==1 and 0<int(values[0])<=128,"missing/ambiguous hops_per_tick")
    hops = int(values[0])
    (w,h,_,hz), = c.stream(folder,"map","width_dm depth_dm ground_dm ticks_per_second")
    dep = c.Deposits(folder)
    points, bins, deadlines = {}, defaultdict(list), {}
    output, visited = {}, defaultdict(set)
    picks, clocks = {}, defaultdict(list)
    for item in report["basins"]:
        b, event, dig = item["basin"],item["contact"],item["pickup"]
        seen = event["tick"] if event else None
        pick = dig["tick"] if dig else None
        row = output[b] = dict(basin=b, seen=seen, witness=event["reason"] or "possible" if event else "none",
            pickup=pick, carrier=dig["status"] if dig else None,
            status="picked" if dig else "seen_only" if event else "unseen")
        if dep.boxes[b][8] < 0:
            row["status"] = "unmeasured"
        if not event:
            continue
        center = dig["xyz"] if dig else min(e["xyz"] for e in event["faces"])
        x,_,z = points[b] = center
        check(0<=x<w and 0<=z<h, "invalid basin coordinates")
        row.update(x=x,z=z,disk_cells=disk_area(x,z,r,w,h))
        for u in range(x//r-1,x//r+2):
            for v in range(z//r-1,z//r+2):
                bins[u,v].append(b)
        deadlines[b] = pick if dig else stop
        row["sample_tick"] = deadlines[b]
        clocks[seen-1].append((b,"pre"))
        clocks[deadlines[b]].append((b,"end"))
        if dig:
            picks[pick] = b
    net, trace = Graph(), Trace()
    # Monitor actual positions in the disk until the first extraction.
    fields = {k:c.Rows(folder,k) for k in ("nodes","strands","cargo","harvest")}
    clock = c.stream(folder,"ticks",c.TICKS)
    canopy = c.stream(folder,"canopy","tick scouts bridges flow reinforced fronts")
    links = c.stream(folder,"crosslinks","tick a b present")
    edge = next(links,None)
    def bridges(t):
        nonlocal edge
        while edge and edge[0]==t:
            yield edge
            edge = next(links,None)
    delivered = lost = 0
    for t in range(stop+1):
        tick, top = next(clock), next(canopy)
        changed = net.update(t,fields["nodes"].at(t),fields["strands"].at(t),bridges(t))
        check(top[0]==tick[0]==t and net.ends==2*top[2] and len(net.flow)==top[3],
              f"bridge/flow census differs at {t}")
        for i in changed:
            if i in net.connected and net.mask[i]&SCOUT:
                x,y,z = point = net.xyz[i]
                for b in bins.get((x//r,z//r),()):
                    if t<=deadlines[b] and inside(point,points[b],r):
                        visited[b].add((x,z))
        for b,phase in clocks.get(t,()):
            n = len(visited[b])
            output[b][phase+"_visited"] = n
            output[b][phase+"_pct"] = round(100*n/output[b]["disk_cells"],4)
        cargo, digs = list(fields["cargo"].at(t)), list(fields["harvest"].at(t))
        owner = None
        if digs:
            dig = digs[0]
            b = dep.identify(dig[2:5],dig[5])
            eligible = receipt or c.pickup(dig,cargo,net.slot,tick[8]>lost)[1] is not None
            if eligible and b is not None and b==dig[1]:
                owner = b
            if t in picks:
                b = picks[t]
                i = net.slot.get(cargo[-1][1:4]) if cargo and owner==b else None
                if i in net.connected:
                    output[b].update(arrival(net,i,points[b],r,output[b]["seen"]))
                else:
                    output[b]["status"] = "no_link" if i is not None else "unverified_pickup"
        check(tick[7]>=delivered, f"credit decreased at {t}")
        trace.advance(t,net,hops,tick[7]-delivered,tick[8]-lost,cargo,bool(digs),owner)
        delivered,lost = tick[7:9]
    if stop==report["final_tick"]:
        check(edge is None and next(canopy,None) is None,"extra graph rows")
    for b,row in output.items():
        first,path = trace.first.get(b,(None,set()))
        paid,strong = trace.paid[b],trace.strong[b]
        row.update(first_credit=first, traced_mass=trace.received[b], first_edges=len(path),
                   first_reinforced=len(path & strong), first_promoted=len(path & trace.promoted[b]),
                   delivered_edges=len(paid), promoted_edges=len(trace.promoted[b]),
                   reinforced_edges=len(strong),
                   reinforced_pct=round(100*len(strong)/len(paid),3) if paid else None)
    rows = list(output.values())
    def values(k):
        return [v[k] for v in rows if v.get(k) is not None]
    def avg(k):
        xs = [v[k] for v in rows if v.get(k) is not None and v["pickup"] is not None]
        return round(mean(xs),4) if xs else None
    common = dict(series=folder.parent.name,run=str(folder),through=stop,hz=hz,
                  smell=cfg["smell"],limit=cfg["range_limit"],radius_dm=r,
                  evidence="receipt_v1_replay" if receipt else "legacy_inference")
    summary = dict(**common,basins=len(rows),seen=len(values("seen")),picked=len(values("pickup")),
                   last_pick=max(values("pickup"),default=None),runs=len(values("run_dm")),
                   run_dm=avg("run_dm"), fresh_suffix_dm=avg("fresh_suffix_dm"),max_dm=max(values("run_dm"),default=None),
                   straight=avg("straight"),side_width_dm=avg("side_width_dm"),
                   side_fronts=avg("side_fronts"),pre_pct=avg("pre_pct"),end_pct=avg("end_pct"),
                   with_credit=len(values("first_credit")),delivered=delivered,lost=lost,
                   traced_mass=sum(trace.received.values()),untraced_mass=delivered-sum(trace.received.values()),
                   first_edges=sum(values("first_edges")),first_reinforced=sum(values("first_reinforced")),
                   first_promoted=sum(values("first_promoted")),
                   gaps=sum(trace.gaps.values()),first_gap=trace.first_gap,reasons=dict(trace.gaps),
                   contact_issues=len(report["issues"]))
    return summary,[dict(**common,**row) for row in rows]


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("recordings",type=Path,nargs="+")
    ap.add_argument("--tuning",type=Path,required=True)
    ap.add_argument("--out",type=Path,required=True)
    ap.add_argument("--deps",type=Path,action="append",default=[],
                    help="script directories in import priority order")
    ap.add_argument("--stop",type=int)
    ap.add_argument("--radius-dm",type=int,default=40)
    args = ap.parse_args()
    sys.path[:0] = list(map(str,args.deps))
    import mycelium_contact as contact
    series,basins = [],[]
    for recording in args.recordings:
        a,rows = measure(recording,args.tuning,args.stop,args.radius_dm,contact)
        series.append(a)
        basins.extend(rows)
        print(recording, "picked",a["picked"],"of",a["basins"],"traced",a["traced_mass"],
              "of",a["delivered"],"gaps",a["gaps"])
    args.out.mkdir(parents=True,exist_ok=False)
    for name,data in (("series",series),("basins",basins)):
        with (args.out/(name+".csv")).open("x",newline="",encoding="utf8") as f:
            keys = dict.fromkeys(k for row in data for k in row)
            if name=="basins":
                keys.update(dict.fromkeys(("x z disk_cells sample_tick pre_visited pre_pct end_visited "
                      "end_pct run_dm fresh_suffix_dm straight stop_at carrier_degree local_nodes "
                      "side_scouts side_fronts side_width_dm front_width_dm").split()))
            writer = csv.DictWriter(f,fieldnames=list(keys))
            writer.writeheader()
            writer.writerows(data)


if __name__ == "__main__":
    main()
