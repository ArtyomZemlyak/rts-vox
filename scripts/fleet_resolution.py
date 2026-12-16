"""Measure damage-grid alternatives using the actual articulated local volumes.

Input: cargo run -p render --example studio-volume -- out/volumes --fleet
No game settings are modified. Counts are spatial accuracy, not FPS estimates.
"""

import argparse
import itertools
import json
from collections import Counter
from math import prod
from pathlib import Path

OCCUPIED = bytes(int(i != 0) for i in range(256))


def storage(root, kind):
    """Flat u64 occupancy rows, before splitting poses or allocating metadata."""
    dims = [p["size"] for p in json.loads((root / (kind + ".json")).read_bytes())]
    return {
        "volumes": len(dims),
        "slots": sum(prod(s) for s in dims),
        "occupancy_bytes": sum(((x + 63) // 64) * 8 * y * z for x, y, z in dims),
    }


def volumes(root, kind):
    """Split at every *moving* interface. Never merge across a rotating head."""
    parts = json.loads((root / (kind + ".json")).read_bytes())
    raw = memoryview((root / (kind + ".roles")).read_bytes())
    finish = memoryview((root / (kind + ".bin")).read_bytes())
    for i, p in enumerate(parts):
        nx, ny, nz = p["size"]
        n = nx * ny * nz
        roles, raw = raw[:n], raw[n:]
        paint, finish = finish[:n], finish[n:]
        if len(roles) != n or len(paint) != n:
            raise ValueError(f"{kind}: truncated part {i}")
        if (
            roles.tobytes().translate(OCCUPIED) != paint.tobytes().translate(OCCUPIED)
            or max(roles) > 5
            or p["mm"] <= 0
        ):
            raise ValueError(f"{kind}: mismatched registrations in part {i}")
        # Keep a byte for empty, armour, core, drive, emitter or sensor.
        # Apply the same split as witness::split_crawler_cutter.
        cut = p["split"] if not i else 0
        height = [(0, cut), (cut, ny)] if 0 < cut < ny else [(0, ny)]
        for lo, hi in height:
            for head in [False, True] if kind == "Crawler" and not i else [None]:
                rows = bytearray()
                tags = bytearray()
                for z in range(nz):
                    start = (z * ny + lo) * nx
                    end = start + (hi - lo) * nx
                    rows.extend(roles[start:end])
                    tags.extend(paint[start:end])
                if head is not None:
                    for idx, r in enumerate(rows):
                        if (r == 4) != head:
                            rows[idx] = tags[idx] = 0
                yield (nx, hi - lo, nz), p["mm"], bytes(rows), bytes(tags)
    if raw or finish:
        raise ValueError(f"{kind}: trailing part data")


def blocks(size, k):
    nx, ny, nz = size
    for z in range(0, nz, k):
        for y in range(0, ny, k):
            for x in range(0, nx, k):
                yield (x, y, z), (min(k, nx - x), min(k, ny - y), min(k, nz - z))


def window(data, size, pos, extent):
    nx, ny, _ = size
    x, y, z = pos
    w, h, d = extent
    return b"".join(
        data[i : i + w]
        for t in range(z, z + d)
        for i in range((t * ny + y) * nx + x, (t * ny + y + h) * nx + x, nx)
    )


def masks():
    """2x2x2 centre samples of cardinal half-slabs and 45 degree cuts.
    Ties are included or excluded consistently. This is classification,
    NOT proof that the continuous shape has the same volume or ray hits.
    """
    corners = [(i & 1, (i >> 1) & 1, i >> 2) for i in range(8)]
    result = {}
    for normal in itertools.product([-1, 0, 1], repeat=3):
        n = sum(abs(v) for v in normal)
        if not n:
            continue
        tests = [sum((2 * p - 1) * v for p, v in zip(c, normal)) for c in corners]
        for threshold in (0, 1):
            value = sum((x >= threshold) << i for i, x in enumerate(tests))
            result[value] = ["", "slab", "wedge", "corner"][n]
    return result


MASKS = masks()


def shape_counts(size, roles):
    # Unpaired rows on the high boundary cannot be a complete 2^3 cell.
    nx, ny, nz = size
    c = Counter()
    plane = nx * ny
    for z in range(0, nz - 1, 2):
        for y in range(0, ny - 1, 2):
            row = (z * ny + y) * nx
            for i in range(row, row + nx - 1, 2):
                j = i + plane
                mask = (
                    (roles[i] != 0)
                    | (bool(roles[i + 1]) << 1)
                    | (bool(roles[i + nx]) << 2)
                    | (bool(roles[i + nx + 1]) << 3)
                    | (bool(roles[j]) << 4)
                    | (bool(roles[j + 1]) << 5)
                    | (bool(roles[j + nx]) << 6)
                    | (bool(roles[j + nx + 1]) << 7)
                )
                if mask not in (0, 255):
                    c[MASKS.get(mask, "other")] += 1
    return c


def scale(size, mm, roles, tags, limit):
    """One explicit, conservative hierarchy plus a lossy control.

    One macroblock represents a uniform full region. Each mixed block
    retains a 1:1 mask of local samples and its original values. Count
    occupied leaves, excluding empty and internal records; no memory claim.
    """
    k = max(1, limit // mm)
    out = Counter()
    for pos, extent in blocks(size, k):
        a = window(roles, size, pos, extent)
        holes = a.count(0)
        occupied = len(a) - holes
        if not occupied:
            continue
        out["blocks"] += 1
        out["solid"] += occupied
        out["any_extra"] += holes
        sensitive = occupied - a.count(1)
        out["functional"] += sensitive
        # Coarse control uses the in-bounds portion only, favouring it at
        # object boundaries. 50% coverage is considered occupied.
        if occupied < holes:
            out["missing"] += occupied
            out["lost_functional"] += sensitive
        else:
            out["extra"] += holes
        out["shape_leaves"] += occupied if holes else 1
        same_role = not holes and a.count(a[0]) == len(a)
        out["role_leaves"] += 1 if same_role else occupied
        if same_role:
            b = window(tags, size, pos, extent)
            if b.count(b[0]) == len(b):
                out["paint_leaves"] += 1
                continue
        out["paint_leaves"] += occupied
    return out


def dyadic(size, mm, roles, tags):
    """Combine whole 2/4/8/... cubes only after checking every underlying sample.
    With a full homogeneous parent, all eight children also qualified, so the
    incremental reduction is exactly seven leaves. Ignore partial border cubes.
    """
    cells = len(roles) - roles.count(0)
    out = Counter({"shape_leaves": cells, "role_leaves": cells, "paint_leaves": cells})
    width = 2
    while width * mm <= 1000 and width <= min(size):
        for pos, extent in blocks(size, width):
            if extent != (width,) * 3:
                continue
            block = window(roles, size, pos, extent)
            if 0 in block:
                continue
            out["shape_leaves"] -= 7
            if block.count(block[0]) != len(block):
                continue
            out["role_leaves"] -= 7
            out["merges_" + str(width)] += 1
            color = window(tags, size, pos, extent)
            if color.count(color[0]) == len(color):
                out["paint_leaves"] -= 7
        width *= 2
    return out


def measure(root, kind, limits):
    rows = {str(n): Counter() for n in limits}
    geometry = Counter()
    hierarchy = Counter()
    steps = set()
    parts = 0
    for size, mm, roles, tags in volumes(root, kind):
        steps.add(mm)
        geometry.update(shape_counts(size, roles))
        hierarchy.update(dyadic(size, mm, roles, tags))
        parts += 1
        for limit in limits:
            rows[str(limit)].update(scale(size, mm, roles, tags, limit))
    return {
        "parts": parts,
        "steps": sorted(steps),
        "masks": geometry,
        "grid": rows,
        "hierarchy": hierarchy,
        "storage": storage(root, kind),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--grid", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("names", nargs="*")
    args = parser.parse_args()
    names = args.names or sorted(p.stem for p in args.grid.glob("*.roles"))
    if not names:
        parser.error("No registrations, export with --fleet")
    result = {}
    for name in names:
        r = result[name] = measure(args.grid, name, [400, 1000])
        v = r["grid"]["1000"]
        print(name, v["solid"], v["missing"], v["extra"], v["role_leaves"], flush=True)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n", newline="\n")


if __name__ == "__main__":
    main()
