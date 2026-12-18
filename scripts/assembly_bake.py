"""Bake named assemblies, not new geometry. All coordinates in local X,Y,Z.

Recipes classify existing cells. Offline compilation can pick contact pads only
on real shared faces. No face requested means no mechanical link. Rust checks
the actual occupancy fingerprint, parent pose and support again before play.
"""

import argparse
import json
import re
from collections import Counter, defaultdict
from dataclasses import dataclass
from math import isfinite, prod
from pathlib import Path


def check(ok, text):
    if not ok:
        raise ValueError(text)


@dataclass
class Grid:
    size: tuple
    mm: int
    offset: tuple
    cells: set
    parent: int = 0


def coords(pt, axis, d):
    return (*pt[:axis], pt[axis] + d, *pt[axis + 1 :])


def packed(pt):
    return (pt[2], pt[1], pt[0])


def valid_origin(origin):
    return (
        isinstance(origin, (list, tuple))
        and len(origin) == 3
        and all(type(v) in (int, float) and isfinite(v) for v in origin)
    )


def shape(grid):
    """Match UnitVol::solid_and_hash, including padding to 64 cells per row."""
    check(
        isinstance(grid.size, (list, tuple))
        and len(grid.size) == 3
        and all(type(n) is int and 0 < n <= 255 for n in grid.size),
        "invalid grid size",
    )
    nx, ny, nz = grid.size
    words = (nx + 63) // 64
    accum = 0x9E3779B97F4A7C15 ^ nx ^ ny << 8 ^ nz << 16 ^ words << 24
    values = [0] * (words * ny * nz)
    for p in grid.cells:
        check(
            isinstance(p, (list, tuple)) and len(p) == 3 and all(type(v) is int for v in p),
            "invalid cell coordinate",
        )
        x, y, z = p
        check(0 <= x < nx and 0 <= y < ny and 0 <= z < nz, "cell out of range")
        values[(z * ny + y) * words + x // 64] |= 1 << (x % 64)
    for word in values:
        accum = (accum ^ word) * 0xBF58476D1CE4E5B9 & 0xFFFFFFFFFFFFFFFF
    return accum ^ (accum >> 31)


def rig_grids(size, mm, rig):
    """New Studio models use the same local rest grids as studio_rig::take."""
    check(
        type(mm) is int and 200 <= mm <= 65535,
        "new jointed rigs require an integer pitch of at least 200 mm",
    )
    check(isinstance(rig, (list, tuple)) and len(rig) in (1, 2, 5, 13), "unknown Studio rig")
    check(
        isinstance(size, (list, tuple))
        and len(size) == 3
        and all(type(n) is int and 0 < n <= 128 for n in size)
        and prod(size) <= 64**3,
        "invalid rest grid extents",
    )
    groups = []
    taken = set()
    for i, group in enumerate(rig):
        check(
            isinstance(group, (list, tuple, set, frozenset, dict)) and bool(group),
            f"empty frame {i}",
        )
        check(
            all(
                isinstance(p, (list, tuple))
                and len(p) == 3
                and all(type(x) is int and 0 <= x < n for x, n in zip(p, size))
                for p in group
            ),
            f"outside rest grid in frame {i}",
        )
        pts = {tuple(p) for p in group}
        check(taken.isdisjoint(pts), f"overlapping frames at {i}")
        taken.update(pts)
        groups.append(pts)
    out = []
    nz = size[2]
    tread = max(
        (min(z, nz - 1 - z) + 1 for pts in groups for _, y, z in pts if y <= 3),
        default=0,
    )
    for i, pts in enumerate(groups):
        lo = tuple(map(min, zip(*pts))) if i else (0, 0, 0)
        hi = tuple(max(row) + 1 for row in zip(*pts)) if i else tuple(size)
        if i and len(groups) == 5:
            # take() includes the inner endpoint of the axle in the local
            # box, even for an inboard pivot beyond a narrower tire.
            z = tread if i <= 2 else nz - tread
            lo = (*lo[:2], min(z, lo[2]))
            hi = (*hi[:2], max(z, hi[2]))
        dims = tuple(h - l for h, l in zip(hi, lo))
        cells = {tuple(v - d for v, d in zip(q, lo)) for q in pts}
        parent = i - 1 if len(groups) == 13 and i and (i - 1) % 3 else 0
        out.append(Grid(dims, mm, lo, cells, parent))
    return out


def native(root, kind, needed):
    """Read an unmodified --fleet dump, including historical physical pitches."""
    defs = json.loads((root / (kind + ".json")).read_bytes())
    check(isinstance(defs, list), f"{kind} definitions must be a list")
    raw = memoryview((root / (kind + ".roles")).read_bytes())
    wanted = set(needed)
    out = [None] * len(defs)
    for i, row in enumerate(defs):
        check(isinstance(row, dict), f"{kind} frame {i} must be an object")
        raw_size = row.get("size")
        check(
            isinstance(raw_size, (list, tuple))
            and len(raw_size) == 3
            and all(type(d) is int and d >= 0 for d in raw_size),
            f"{kind} invalid grid size",
        )
        dims = tuple(raw_size)
        n = prod(dims)
        roles, raw = raw[:n], raw[n:]
        check(len(roles) == n, "truncated roles")
        if i not in wanted:
            continue
        check(i <= 255 and all(0 < d <= 255 for d in dims), f"{kind} invalid grid")
        mm = row.get("mm")
        check(type(mm) is int and 0 < mm <= 65535, f"{kind} invalid pitch")
        nx, ny, _ = dims
        cells = {(j % nx, j // nx % ny, j // nx // ny) for j, v in enumerate(roles) if v}
        origin, root_origin = row.get("origin"), defs[0].get("origin")
        check(valid_origin(origin) and valid_origin(root_origin), f"{kind} invalid origin")
        delta = tuple(a - b for a, b in zip(origin, root_origin))
        check(
            all(isfinite(d) and float(d).is_integer() for d in delta),
            f"{kind} offset not on rest grid",
        )
        offset = tuple(map(int, delta))
        parent = row.get("parent", i - 1 if len(defs) == 13 and i and (i - 1) % 3 else 0)
        check(
            type(parent) is int and (parent == 0 if i == 0 else 0 <= parent < i),
            "invalid segment parent",
        )
        if i:
            check(
                "axes" in row and "axes" in defs[0] and row["axes"] == defs[0]["axes"],
                f"{kind} limb needs a registered transform",
            )
        out[i] = Grid(dims, mm, offset, cells, parent)
    check(not raw, "trailing roles")
    return out


def patches(candidates, pads, width, radial=False):
    """Choose real pins around evenly spaced points on the longest axis.

    Faces tie by z, y, x then axis. Shared corners alone never count.
    """
    check(
        type(pads) is int and type(width) is int and 1 <= pads <= 16 and 1 <= width <= 64,
        "invalid contact pad size",
    )
    check(
        len(candidates) >= pads * width,
        f"only {len(candidates)} real faces for {pads}x{width}",
    )
    # For a ring, choose one patch per side of the hub rather than
    # splitting several adjacent spokes into a single arc of supports.
    if radial:
        check(pads == 4, "radial mounting requires four pads")
        lo = tuple(map(min, zip(*(p for p, _ in candidates))))
        hi = tuple(map(max, zip(*(p for p, _ in candidates))))
        sides = defaultdict(list)
        for p, a in candidates:
            sides[(a, 2 * p[a] >= lo[a] + hi[a])].append((p, a))
        check(len(sides) == 4, "hub needs four distinct sides")
        return [face for key in sorted(sides) for face in patches(sides[key], 1, width)]

    def centre2(pair):
        p, direction = pair
        if isinstance(direction, int):
            return tuple(2 * v + int(a == direction) for a, v in enumerate(p))
        return p

    axes = list(zip(*map(centre2, candidates)))
    axis = max(range(3), key=lambda k: max(axes[k]) - min(axes[k]))
    ranked = sorted(candidates, key=lambda it: (centre2(it)[axis], packed(centre2(it)), it[1]))
    out = []
    for k in range(pads):
        group = ranked[len(ranked) * k // pads : len(ranked) * (k + 1) // pads]
        centre = tuple(map(sum, zip(*map(centre2, group))))

        count = len(group)

        def key(pair, n=count, mid=centre):
            distance = sum((x * n - a) ** 2 for x, a in zip(centre2(pair), mid))
            return distance, packed(pair[0]), pair[1]

        out.extend(sorted(group, key=key)[:width])
    return out


def boxes(name, raw, size):
    check(0 < len(raw) <= 128, f"missing or excessive boxes for {name}")
    for bounds in raw:
        check(
            len(bounds) == 6 and all(type(v) is int for v in bounds),
            f"bad box on {name}",
        )
        lo, hi = tuple(bounds[:3]), tuple(bounds[3:])
        check(
            all(0 <= l < h <= m for l, h, m in zip(lo, hi, size)),
            f"{name} outside {size}",
        )
        yield lo, hi


def points(lo, hi):
    for z in range(lo[2], hi[2]):
        for y in range(lo[1], hi[1]):
            for x in range(lo[0], hi[0]):
                yield (x, y, z)


def connected(cells, pins, owners):
    pending = set(cells)
    start = min(pending, key=packed)
    pending.remove(start)
    queue = [start]
    for p in queue:
        for i in range(3):
            for d in (-1, 1):
                q = coords(p, i, d)
                if q in pending and (owners.get(p) == owners.get(q) or (min(p, q), i) in pins):
                    pending.remove(q)
                    queue.append(q)
    return pending


def sockets(grids, index, spec, owners, base):
    if spec is None:
        return []
    check(
        isinstance(spec, dict) and {"pads", "faces"} <= spec.keys(),
        "socket needs pads and faces",
    )
    check(index > 0, "root cannot have a parent socket")
    child = grids[index]
    parent = grids[child.parent]
    check(child.mm == parent.mm, "socket grid mismatch")
    candidates = []
    check(not (spec.keys() - {"pads", "faces", "member"}), "unknown socket key")
    member = spec.get("member")
    check(member in (None, base) or member in owners.values(), "unknown socket member")
    for q in child.cells:
        if member is not None and owners.get(q, base) != member:
            continue
        at = tuple(x + c - p for x, c, p in zip(q, child.offset, parent.offset))
        for axis in range(3):
            for d in (-1, 1):
                p = coords(at, axis, d)
                if p in parent.cells:
                    candidates.append((p, q))
    return patches(candidates, spec["pads"], spec["faces"])


def ron(value):
    if isinstance(value, dict):
        return "(" + ",".join(k + ":" + ron(v) for k, v in value.items()) + ")"
    if isinstance(value, tuple):
        return "(" + ",".join(map(ron, value)) + ")"
    if isinstance(value, list):
        return "[" + ",".join(map(ron, value)) + "]"
    return json.dumps(value, separators=(",", ":"))


def compile_graph(grids, recipe):
    frames, members, occupied = set(), set(), set()
    baked, stats = [], []
    check(isinstance(grids, (list, tuple)), "assembly grids must be a sequence")
    check(
        isinstance(recipe, list) and 1 <= len(recipe) <= 64,
        "missing or excessive assembly frames",
    )
    check(
        all(
            isinstance(g, dict) and type(g.get("frame")) is int and isinstance(g.get("base"), str)
            for g in recipe
        ),
        "assembly frames require frame and base",
    )
    check(any(g["frame"] == 0 for g in recipe), "missing root assembly frame")
    records = 0
    drives = 0
    for src in sorted(recipe, key=lambda x: x["frame"]):
        check(
            not (
                src.keys()
                - {"frame", "base", "parts", "links", "socket", "release_base", "drive"}
            ),
            "unknown assembly key",
        )
        i = src["frame"]
        check(
            type(i) is int and 0 <= i < min(len(grids), 256) and i not in frames,
            "invalid or repeated frame",
        )
        frames.add(i)
        grid, base = grids[i], src["base"]
        check(
            isinstance(grid, Grid)
            and isinstance(grid.size, (list, tuple))
            and len(grid.size) == 3
            and all(type(n) is int and 0 < n <= 255 for n in grid.size)
            and type(grid.mm) is int
            and 0 < grid.mm <= 65535
            and isinstance(grid.offset, (list, tuple))
            and len(grid.offset) == 3
            and all(type(v) is int for v in grid.offset)
            and isinstance(grid.cells, (set, frozenset))
            and bool(grid.cells)
            and all(
                isinstance(p, tuple)
                and len(p) == 3
                and all(type(v) is int and 0 <= v < n for v, n in zip(p, grid.size))
                for p in grid.cells
            ),
            "invalid assembly grid",
        )
        check(
            type(grid.parent) is int
            and (grid.parent == 0 if i == 0 else 0 <= grid.parent < i and grid.parent in frames),
            "missing joint parent",
        )
        if i:
            check(grid.mm == grids[grid.parent].mm, "socket grid mismatch")
        world = {tuple(x + o for x, o in zip(p, grid.offset)) for p in grid.cells}
        check(occupied.isdisjoint(world), f"overlapping rest cells in frame {i}")
        occupied.update(world)
        check(
            isinstance(src.get("parts", {}), dict)
            and all(isinstance(k, str) for k in src.get("parts", {}))
            and isinstance(src.get("links", []), list)
            and type(src.get("release_base", False)) is bool,
            "invalid parts, links or release_base",
        )
        owners = {}
        parts = []
        for name, raw in sorted(src.get("parts", {}).items()):
            check(
                isinstance(raw, list) and all(isinstance(b, (list, tuple)) for b in raw),
                "part needs boxes",
            )
            areas = list(boxes(name, raw, grid.size))
            for lo, hi in areas:
                for p in points(lo, hi):
                    check(p not in owners, f"overlap at {p} in frame {i}")
                    owners[p] = name
            parts.append((name, areas))
        counts = Counter(owners.get(p, base) for p in grid.cells)
        names = [base, *(p[0] for p in parts)]
        check(len(names) <= 255, "too many pieces")
        for name in names:
            check(
                re.fullmatch(r"[a-zA-Z0-9._-]{1,64}", name) and name not in members,
                f"invalid or duplicate member {name}",
            )
            check(counts[name], f"empty member {name}")
            members.add(name)
        drive = src.get("drive", [])
        check(
            isinstance(drive, list) and all(isinstance(d, str) for d in drive),
            "invalid drive list",
        )
        check(len(set(drive)) == len(drive), "duplicate drive member")
        local_names = set(names)
        for d in drive:
            check(d in local_names, f"unknown drive member {d}")
        drives += len(drive)
        check(drives <= 8, "too many drive members")
        contacts, links = defaultdict(list), []
        for p in grid.cells:
            a = owners.get(p, base)
            for axis in range(3):
                q = coords(p, axis, 1)
                b = owners.get(q, base)
                if b != a and q in grid.cells:
                    contacts[tuple(sorted((a, b)))].append((p, axis))
        pins = set()
        retention = []
        seen_child_studs = {}
        for link in src.get("links", []):
            check(
                isinstance(link, (list, tuple))
                and len(link) in (4, 5)
                and all(isinstance(n, str) for n in link[:2]),
                "invalid seam specification",
            )
            a, b, pads, width = link[:4]
            opts = link[4] if len(link) == 5 else {}
            check(
                isinstance(opts, dict) and not (opts.keys() - {"axis", "radial", "hold"}),
                "unknown pad option",
            )
            check(
                type(opts.get("radial", False)) is bool
                and type(opts.get("axis", 0)) is int
                and opts.get("axis", 0) in (0, 1, 2),
                "invalid pad option",
            )
            hold = opts.get("hold", 1)
            check(type(hold) is int and 1 <= hold <= 65535, "invalid hold option")
            key = tuple(sorted((a, b)))
            check(key in contacts, f"missing or repeated interface {a}, {b}")
            support = contacts.pop(key)
            try:
                eligible = [pair for pair in support if pair[1] == opts.get("axis", pair[1])]
                selected = patches(eligible, pads, width, opts.get("radial", False))
            except ValueError as e:
                raise ValueError(f"{a}/{b}: {e}") from e
            check(hold <= len(selected), f"{a}/{b}: hold {hold} exceeds {len(selected)} pins")
            pins.update(selected)
            entry = {"a": a, "b": b, "faces": len(support), "pins": selected}
            if hold > 1:
                child_studs = {
                    p if owners.get(p, base) == b else coords(p, axis, 1)
                    for p, axis in selected
                }
                overlap = child_studs & seen_child_studs.keys()
                if overlap:
                    stud = min(overlap, key=packed)
                    other = seen_child_studs[stud]
                    raise ValueError(
                        f"{a}/{b}: child stud {stud} overlaps retention rule {other}/{b}"
                    )
                for stud in child_studs:
                    seen_child_studs[stud] = a
                retention.append((a, b, hold))
                entry["hold"] = hold
            links.append(entry)
        check(len(retention) <= 64, "too many retention rules")
        mount = sockets(grids, i, src.get("socket"), owners, base)
        check(not i or mount, "child frame requires a physical socket")
        records += len(pins) + len(mount) + sum(len(a) for _, a in parts)
        check(
            len(mount) <= 256 and len(pins) <= 4096 and records <= 16384,
            "assembly exceeds runtime capacity",
        )
        loose = connected(grid.cells, pins, owners)
        if loose:
            missing = Counter(owners.get(p, base) for p in loose)
            raise ValueError(
                f"{base} unsupported members {dict(missing)}, first {min(loose, key=packed)}"
            )
        baked.append(
            {
                "frame": i,
                "mm": grid.mm,
                "shape": shape(grid),
                "base": base,
                "parts": parts,
                "pins": sorted(pins),
                "sockets": mount,
            }
        )
        if src.get("release_base"):
            check(i == 0 and parts, "only a partitioned root can have primary mounts")
            baked[-1]["release_base"] = True
        if drive:
            baked[-1]["drive"] = drive
        if retention:
            baked[-1]["retention"] = sorted(retention)
        stats.append(
            {
                "frame": i,
                "mm": grid.mm,
                "counts": dict(sorted(counts.items())),
                "links": links,
                "parent": grid.parent,
                "sockets": mount,
            }
        )
    return {"grids": baked}, stats


def automatic(grids, rotating_at):
    """Minimal real rig. For authored subassemblies pass a recipe instead."""
    nx, ny, nz = grids[0].size
    check(type(rotating_at) is int and rotating_at >= 0, "invalid rotating_at")
    root = {"frame": 0, "base": "hull"}
    if 0 < rotating_at < ny:
        support = sum(
            y == rotating_at and (x, y - 1, z) in grids[0].cells for x, y, z in grids[0].cells
        )
        check(support, "rotating assembly lacks a physical bearing")
        root["release_base"] = True
        root["parts"] = {"crown": [[0, rotating_at, 0, nx, ny, nz]]}
        root["links"] = [["hull", "crown", 1, min(8, support)]]
    check(len(grids) > 1 or "parts" in root, "a rigid body needs a named assembly recipe")
    recipe = [root]
    for i, grid in enumerate(grids[1:], 1):
        if len(grids) == 13:
            name = f"leg{(i - 1) // 3}." + ("upper", "lower", "foot")[(i - 1) % 3]
        elif len(grids) == 5:
            name = f"wheel{i}"
        else:
            name = "trailer"
        # Locate a compact attachment at the contact between these two
        # motion nodes. Do not assign arbitrary faces to rigid decorative art.
        at = {"pads": 1, "faces": 1}
        n = sum(
            coords(
                tuple(x + c - p for x, c, p in zip(q, grid.offset, grids[grid.parent].offset)),
                i_axis,
                d,
            )
            in grids[grid.parent].cells
            for q in grid.cells
            for i_axis in range(3)
            for d in (-1, 1)
        )
        at["faces"] = min(6, n)
        check(n, f"{name} has no face contact with its parent")
        entry = {"frame": i, "base": name, "socket": at}
        if len(grids) == 5:
            entry["drive"] = [name]
        recipe.append(entry)
    return recipe


def from_studio(size, mm, rig, rotating_at, spec):
    grids = rig_grids(size, mm, rig)
    if spec == "auto":
        spec = automatic(grids, rotating_at)
    check(isinstance(spec, list), "assembly recipe must be an array or auto")
    check(
        all(isinstance(g, dict) and type(g.get("frame")) is int for g in spec)
        and {g["frame"] for g in spec} == set(range(len(grids))),
        "name every moving frame",
    )
    return compile_graph(grids, spec)


def main():
    if __package__:
        from .assembly_catalog import catalog
    else:
        from assembly_catalog import catalog

    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--volumes", type=Path, required=True, help="studio-volume --fleet directory")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--stats", type=Path)
    p.add_argument("--recipes", type=Path)
    args = p.parse_args()
    lines, stats = [], {}
    src = catalog()
    for kind, recipe in sorted(src.items()):
        grids = native(args.volumes, kind, [s["frame"] for s in recipe])
        graph, report = compile_graph(grids, recipe)
        lines.append("    (" + kind + "," + ron(graph) + "),")
        stats[kind] = report
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(
        "// Generated by scripts/assembly_bake.py from registered rest grids.\n[\n"
        + "\n".join(lines)
        + "\n]\n",
        encoding="utf-8",
        newline="\n",
    )
    if args.stats:
        args.stats.write_text(json.dumps(stats, indent=2) + "\n", encoding="utf-8", newline="\n")
    if args.recipes:
        args.recipes.mkdir(parents=True, exist_ok=True)
        for k, r in src.items():
            (args.recipes / (k + ".json")).write_text(
                json.dumps(r, indent=2) + "\n", encoding="utf-8", newline="\n"
            )
    n = sum(len(frame["counts"]) for frames in stats.values() for frame in frames)
    print(f"{len(lines)} registered designs, {n} structural members")


if __name__ == "__main__":
    main()
