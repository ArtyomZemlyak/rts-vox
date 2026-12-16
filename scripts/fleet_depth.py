"""Compare six first-hit maps on the actual three Studio drives and coarse controls.

The physical samples come from the engine's --fleet export. Check the reassembly
against the exact shipped template. Project onto a 2 cm pixel grid, different
from the 2.5 cm grid used in the shell fit. This measures a rest pose only.
"""

import argparse
import json
import re
from collections import Counter, defaultdict
from itertools import product
from pathlib import Path

import fleet_resolution as grid
import mesh_to_studio as mesh
import studio_contact as contact

FLEET = Path(__file__).resolve().parents[1] / "data/asset-studio/fleet"
SAMPLES = 10
AXES = ((0, 2, 1), (0, 1, 2), (2, 1, 0))


def points(size, roles):
    x, y, _ = size
    return {(i % x, i // x % y, i // (x * y)): r for i, r in enumerate(roles) if r}


def dyadic_boxes(cells, mm):
    """Emit complete equal-role octets bottom up. Unmerged children are terminal."""
    remaining = cells
    side = 1
    while remaining and side * 2 * mm <= 1000:
        parent = side * 2
        candidate = Counter(
            (tuple(v // parent * parent for v in p), role) for p, role in remaining.items()
        )
        merged = {p: role for (p, role), count in candidate.items() if count == 8}
        for p, role in remaining.items():
            if tuple(v // parent * parent for v in p) not in merged:
                yield p, (side,) * 3, role
        side, remaining = parent, merged
    for p, role in remaining.items():
        yield p, (side,) * 3, role


def expand(boxes):
    """Lossless check also rejects duplicated material between volumes."""
    values = {}
    for start, size, role in boxes:
        for p in product(*(range(v, v + w) for v, w in zip(start, size))):
            mesh.require(p not in values, f"overlap at {p}")
            values[p] = role
    return values


def majority(size, mm, roles, limit):
    for start, shape in grid.blocks(size, max(1, limit // mm)):
        mask = grid.window(roles, size, start, shape)
        if mask.count(0) * 2 <= len(mask):
            yield start, shape, 1


def gather(root, name):
    """The three GLBs use aligned, equal-pitch rest nodes. Keep pivots separate."""
    parts = json.loads((root / (name + ".json")).read_bytes())
    mm, size = parts[0]["mm"], parts[0]["size"]
    mesh.require(mm == 200 and name in ("Meridian", "Fumarole", "Iris"), "wrong drive or pitch")
    sections = iter(grid.volumes(root, name))

    def layers():
        for i, part in enumerate(parts):
            mesh.require(
                part["mm"] == mm and part["axes"] == [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
                "expected grid-aligned rest transforms",
            )
            origin = [v - b for v, b in zip(part["origin"], parts[0]["origin"])]
            mesh.require(all(v == round(v) for v in origin), "lossy import of relative origin")
            split = part["split"]
            for dy in [0, split] if not i and 0 < split < size[1] else [0]:
                a, b, c = map(int, origin)
                dims, pitch, roles, _ = next(sections)
                mesh.require(mm == pitch, "pitch changed at split")
                yield (a, b + dy, c), dims, roles
        mesh.require(next(sections, None) is None, "more sections than rests")

    proxies = defaultdict(list)
    frames = []
    for offset, dims, roles in layers():
        local = points(dims, roles)
        frames.append({contact.shift(p, offset): r for p, r in local.items()})
        mixed = list(dyadic_boxes(local, mm))
        mesh.require(expand(mixed) == local, "changed material in an adaptive part")
        for key, boxes in [
            ("native", ((p, (1, 1, 1), r) for p, r in local.items())),
            ("mixed", mixed),
            ("400", majority(dims, mm, roles, 400)),
            ("1000", majority(dims, mm, roles, 1000)),
        ]:
            proxies[key].extend((contact.shift(p, offset), extent, r) for p, extent, r in boxes)
    rig = FLEET / name.lower()
    text = (rig / "body.ron").read_text()
    raw = bytes.fromhex(re.search(r'voxels:Some\("([a-f0-9]+)"', text)[1])
    expected = points(size, bytes(c % 16 for c in raw))
    mesh.require(
        expand(proxies["native"]) == expected, "export differs from the shipped definition"
    )
    mesh.require(expand(proxies["mixed"]) == expected, "adaptive export differs from the source")
    return mesh.load_glb(rig / "model.glb"), size, mm, proxies, frames


def project(boxes, axes):
    a, b, c = axes
    depth = {}
    for p, extent, _ in boxes:
        for u in range(p[a], p[a] + extent[a]):
            for v in range(p[b], p[b] + extent[b]):
                lo, hi = depth.get((u, v), (p[c], p[c] + extent[c]))
                depth[(u, v)] = min(lo, p[c]), max(hi, p[c] + extent[c])
    return depth


NEIGHBOURS = (1, 2, 4)
HIGH_FACE = {d: sum(1 << i for i in range(8) if i & d) for d in NEIGHBOURS}


def connected(bits):
    """Face connectivity inside a single occupied mask."""
    reached = bits & -bits
    while reached:
        more = reached
        for d in NEIGHBOURS:
            face = HIGH_FACE[d]
            more |= ((reached << d) & face) | ((reached & face) >> d)
        more &= bits
        if more == reached:
            return more == bits
        reached = more
    return False


def seams(masks):
    """Pairs sharing a face as 20 cm parents but separated as subcells."""
    for p, mask in masks.items():
        for axis, d in enumerate(NEIGHBOURS):
            q = list(p)
            q[axis] += 1
            q = tuple(q)
            if q in masks and not ((mask & HIGH_FACE[d]) >> d) & masks[q]:
                yield p, q


def surface_masks(native, fine, *, protect=False):
    """Keep 20 cm ownership. Refine exposed hull cells using 8 subcell bits.
    Never reassign material to a neighbouring rig. Guarded variant also
    preserves the native face graph and local connectivity within each rig.
    """
    masks = Counter()
    for x, y, z in fine:
        p = x // 2, y // 2, z // 2
        if p in native:
            masks[p] |= 1 << ((x & 1) | (y & 1) << 1 | (z & 1) << 2)
    if not masks:
        raise ValueError("no aligned fine samples for a moving group")
    result = {}
    for p, role in native.items():
        exposed = role == 1 and any(
            tuple(v + (j == axis) * delta for j, v in enumerate(p)) not in native
            for axis in range(3)
            for delta in (-1, 1)
        )
        result[p] = (masks[p] or 255) if exposed else 255
    disconnected = [p for p, mask in result.items() if not connected(mask)]
    broken = list(seams(result))
    if protect:
        for p in disconnected:
            result[p] = 255
        # Order independent. Restoring both endpoints can only add contacts.
        for p, q in broken:
            result[p] = result[q] = 255
        mesh.require(not any(seams(result)), "lost parent face")
    stats = Counter(
        changed=sum(m != 255 for m in result.values()),
        missing_sample=len(native) - len(masks),
        broken_faces=0 if protect else len(broken),
        disconnected=0 if protect else len(disconnected),
        removed_children=sum(8 - m.bit_count() for m in result.values()),
    )
    return result, stats


def mask_boxes(native, masks):
    for p, bits in masks.items():
        if bits == 255:
            yield tuple(2 * v for v in p), (2, 2, 2), native[p]
        else:
            for i in range(8):
                if bits >> i & 1:
                    yield (
                        tuple(2 * v + ((i >> k) & 1) for k, v in enumerate(p)),
                        (1, 1, 1),
                        native[p],
                    )


def fine_candidate(art, size, mm, split, frames):
    """Experimental 10 cm conversion. Keep each limb and bearing separate.
    Report discarded islands and ambiguous owners instead of hiding them.
    No runtime body or scene is published by this measurement.
    """
    half = tuple(n * 2 for n in size)
    covered, leaves = set(), []
    islands = overlap = 0
    samples = []
    for i, node in enumerate(art):
        _, _, live, discarded, _ = mesh.cut_group(node, half, mm // 2, mesh.DEFAULT_COVERAGE)
        islands += discarded
        overlap += len(covered.intersection(live))
        covered.update(live)
        sections = (
            (live,)
            if i
            else tuple(
                {p: r for p, r in live.items() if (p[1] >= 2 * split) == high}
                for high in (False, True)
            )
        )
        for cells in sections:
            roles = {p: r % 16 for p, r in cells.items()}
            samples.append(roles)
            mixed = list(dyadic_boxes(roles, mm // 2))
            mesh.require(expand(mixed) == roles, "fine role or cavity changed")
            leaves.extend(mixed)
    metrics = {
        "occupied": len(covered),
        "discarded": islands,
        "shared": overlap,
        "leaves_by_mm": dict(Counter(w[0] * (mm // 2) for _, w, _ in leaves)),
    }
    results = {"100": (leaves, metrics)}
    for label, protect in (("mask", False), ("guarded", True)):
        boxes, totals = [], Counter()
        for parents, raw in zip(frames, samples, strict=True):
            masks, counts = surface_masks(parents, raw, protect=protect)
            totals.update(counts)
            boxes.extend(mask_boxes(parents, masks))
        results[label] = boxes, dict(totals)
    return results


def compare(proxy, truth, size, mm, axes, *, factor=1):
    """Sample all meshes along the same 2 cm rays, regardless of box size."""
    width, near, far = truth
    counts = Counter()
    histogram = Counter()
    resolution = SAMPLES // factor
    for x in range(size[axes[0]] * factor):
        for y in range(size[axes[1]] * factor):
            limits = proxy.get((x, y))
            for row in range(y * resolution, (y + 1) * resolution):
                offset = row * width + x * resolution
                for index in range(offset, offset + resolution):
                    if far[index] < 0:
                        if limits is not None:
                            counts["extra"] += 1
                    elif limits is None:
                        counts["missed"] += 1
                    else:
                        counts["both"] += 1
                        histogram[abs(limits[0] * mm - near[index])] += 1
                        histogram[abs(limits[1] * mm - far[index])] += 1
    return counts, histogram


def stats(counts, histogram):
    both, missed, extra = (counts[k] for k in ("both", "missed", "extra"))
    n = histogram.total()
    mesh.require(n > 0 and n == 2 * both, "no comparable first-hit samples")
    cum = 0
    for value, count in sorted(histogram.items()):
        cum += count
        if cum * 100 >= n * 95:
            p95 = value
            break
    return {
        "iou": round(both / (both + missed + extra), 5),
        "hits": both,
        "missed": missed,
        "extra": extra,
        "p95_mm": p95,
        "mean_mm": round(sum(k * v for k, v in histogram.items()) / n, 2),
    }


def audit(root, name, fine=False):
    art, size, mm, proxies, frames = gather(root, name)
    finer = {}
    if fine:
        split = json.loads((root / (name + ".json")).read_bytes())[0]["split"]
        finer = fine_candidate(art, size, mm, split, frames)
        proxies.update({k: boxes for k, (boxes, _) in finer.items()})
    summary = {k: (Counter(), Counter()) for k in proxies}
    report = {k: {"boxes": len(boxes)} for k, boxes in proxies.items()}
    for key, (_, detail) in finer.items():
        report[key].update(detail)
    for label, axes in zip(("top", "side", "front"), AXES):
        truth = contact.sample(art, size, mm, axes, samples=SAMPLES)
        native = project(proxies["native"], axes)
        for key, boxes in proxies.items():
            proxy = project(boxes, axes)
            if key == "mixed":
                mesh.require(proxy == native, "first contact changed in the adaptive control")
            factor = 2 if key in finer else 1
            counts, histogram = compare(proxy, truth, size, mm // factor, axes, factor=factor)
            report[key][label] = stats(counts, histogram)
            summary[key][0].update(counts)
            summary[key][1].update(histogram)
    for key, sums in summary.items():
        report[key]["all"] = stats(*sums)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--grid", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--fine", action="store_true", help="Also test 100 mm registration offline")
    args = parser.parse_args()
    report = {}
    for name in ("Meridian", "Iris", "Fumarole"):
        result = report[name] = audit(args.grid, name, args.fine)
        for key, data in result.items():
            item = data["all"]
            print(
                name, key, data["boxes"], item["iou"], item["mean_mm"], item["p95_mm"], flush=True
            )
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
