"""Audit an edited rectangle using native, post-grading terrain columns.

The window is in world voxels (10 cm). Default guards protect the unchanged
rim, road and water. A local comparison makes no claim outside the window.
"""
from argparse import ArgumentParser
from hashlib import sha256
import json
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

import numpy as np
from scipy.ndimage import distance_transform_edt

if __package__:
    from . import world_survey as ws
else:
    import world_survey as ws

HEADER = struct.Struct("<8sQ4I")
MAX_COLUMNS = 2_000_000


def validate(box, *, limit=MAX_COLUMNS):
    x, z, width, depth = box
    if (min(x, z) < 0 or min(width, depth) < 1 or width*depth > limit
            or max(x+width, z+depth) > 0xffff_ffff):
        raise ValueError(f"Invalid native terrain window {box}")


def decode(raw, box):
    validate(box)
    x, z, width, depth = box
    if len(raw) != HEADER.size + width*depth*8:
        raise ValueError("Unexpected terrain window length")
    sig, key, *bounds = HEADER.unpack_from(raw)
    if sig != b"RTSWIND2" or tuple(bounds) != tuple(box):
        raise ValueError("Wrong terrain window or format")
    data = np.frombuffer(raw, dtype="<u2", offset=HEADER.size).reshape(depth, width, 4)
    flags = data[..., 3]
    if np.any(flags > 7) or np.any((flags & 5) == 4):
        raise ValueError("Unknown terrain window flags")
    return f"{key:016x}", data


def sample(scene, box, exe):
    validate(box)
    with TemporaryDirectory() as work:
        path = Path(work)/"window.bin"
        subprocess.run([exe, scene, "--window", path, *map(str, box)], check=True,
                       stdout=subprocess.PIPE)
        raw = path.read_bytes()
    key, data = decode(raw, box)
    return dict(terrain_key=key, window_sha256=sha256(raw).hexdigest()), data


def sample_region(scene, box, exe):
    """Keep the per-process limit. Join strips before checking edges or pins."""
    validate(box, limit=2*MAX_COLUMNS)
    x,z,w,d = box
    if w*d<=MAX_COLUMNS:
        return sample(scene,box,exe)
    if w>MAX_COLUMNS:
        raise ValueError("A single row exceeds the native column budget")
    rows = MAX_COLUMNS//w
    parts = []
    output = np.empty((d,w,4), "<u2")
    for offset in range(0,d,rows):
        size = min(rows,d-offset)
        patch = (x,z+offset,w,size)
        info, data = sample(scene,patch,exe)
        if parts and info["terrain_key"]!=parts[0]["terrain_key"]:
            raise ValueError("Terrain key changed between strips")
        output[offset:offset+size] = data
        parts.append(dict(box=list(patch),**info))
    return dict(terrain_key=parts[0]["terrain_key"], strips=parts,
                columns_sha256=sha256(memoryview(output).cast("B")).hexdigest()), output


def quantify(before, after, box, pins=(), root_pins=()):
    validate(box, limit=2*MAX_COLUMNS)
    x, z, w, d = box
    shape = d, w, 4
    if before.shape != shape or after.shape != shape:
        raise ValueError("Both column maps must match the requested window")
    count = lambda mask: int(np.count_nonzero(mask))
    delta = after[..., 0].astype(np.int32)-before[..., 0].astype(np.int32)
    material = before[..., 1] != after[..., 1]
    terrain = (delta != 0) | material
    flags = before[..., 3] ^ after[..., 3]
    roads = ((before[..., 3] | after[..., 3]) & 2) != 0
    wet = (before[..., 2] | after[..., 2]) != 0
    changed = np.any(before != after, axis=2)
    rim = np.ones((d, w), bool)
    rim[1:-1, 1:-1] = False
    rows, cols = np.nonzero(changed)
    xs, zs = cols+x, rows+z

    def distance(mask):
        # Distances to sampled centres only. Never extrapolate off-window.
        if not len(xs) or not mask.any():
            return None
        return round(float(distance_transform_edt(~mask)[changed].min()), 4)

    pin_list = []
    roots = (flags & 4) != 0
    physical = terrain | (before[..., 2] != after[..., 2]) | ((flags & 6) != 0)
    for mode, group in (("cell", pins), ("root", root_pins)):
        for u, v, radius in group:
            if radius < 0 or min(u-radius-x, v-radius-z, x+w-1-u-radius, z+d-1-v-radius) < 0:
                raise ValueError("Protected disc must fit inside the terrain window")
            inside = np.hypot(xs-u, zs-v) <= radius
            indices = rows[inside], cols[inside]
            pin_list.append(dict(x=u, z=v, radius=radius, mode=mode,
                                 tree_cells=count(flags[indices] & 1), roots=count(roots[indices]),
                                 terrain=count(terrain[indices]),
                                 changed=count(physical[indices] if mode == "root" else inside)))
    guard = dict(road=count(changed & roads), water=count(changed & wet),
                 rim=count(changed & rim), pins=sum(p["changed"] for p in pin_list))
    return dict(columns=w*d, changed=count(changed), height=count(delta),
                top_material=count(material), tree_cell=count(flags & 1),
                roots_added=count(roots & ((after[..., 3] & 4) != 0)),
                roots_removed=count(roots & ((before[..., 3] & 4) != 0)),
                road_flag=count(flags & 2), water_level=count(before[..., 2] != after[..., 2]),
                terrain=count(terrain), minimum_dm=int(delta.min()), maximum_dm=int(delta.max()),
                added_voxels=int(delta[delta > 0].sum(dtype=np.int64)),
                removed_voxels=int(-delta[delta < 0].sum(dtype=np.int64)),
                nearest_road_dm=distance(roads), nearest_water_dm=distance(wet),
                changed_bounds=([int(xs.min()), int(zs.min()), int(xs.max()+1), int(zs.max()+1)]
                                if len(xs) else None),
                protected=pin_list, violations=guard)


def opposite_box(box, sums):
    """Match integer columns under (x,z) -> (sum_x-x, sum_z-z).

    These are the sums of paired coordinates, not dimensions. In particular
    0..n-1 mirrored around a centre between cells uses n-1 rather than n.
    """
    validate(box, limit=2*MAX_COLUMNS)
    x,z,w,d = box
    other = sums[0]-x-w+1, sums[1]-z-d+1, w,d
    validate(other, limit=2*MAX_COLUMNS)
    return other


def compare_heights(left, right, box, sums):
    other = opposite_box(box, sums)
    x,z,w,d = box
    if left.shape != (d,w,4) or right.shape != left.shape:
        raise ValueError("Unexpected height comparison dimensions")
    delta = left[...,0].astype(np.int32) - right[::-1,::-1,0].astype(np.int32)
    difference = np.abs(delta)
    j,i = np.unravel_index(difference.argmax(), difference.shape)
    maximum = int(difference[j,i])
    return dict(box=list(other), sums=list(sums), pairs=w*d,
                mismatched=int(np.count_nonzero(difference)), maximum_dm=maximum,
                worst_pair=([x+int(i), z+int(j), sums[0]-x-int(i), sums[1]-z-int(j)]
                            if maximum else None))


def review(first, second, box, *, pins=(), root_pins=(), sampler=None, opposite_height=None):
    exe = ws.sampler(sampler)
    paths = [Path(p).resolve(strict=True) for p in (first, second, exe)]
    def inputs():
        return dict(zip(("before", "after", "sampler"),
                        (sha256(p.read_bytes()).hexdigest() for p in paths)))
    hashes = inputs()
    a, left = sample_region(paths[0], box, exe)
    b, right = sample_region(paths[1], box, exe)
    extra = {}
    changes = quantify(left, right, box, pins, root_pins)
    if opposite_height is not None:
        del left
        other = opposite_box(box, opposite_height)
        metadata, opposite = sample_region(paths[1], other, exe)
        if metadata["terrain_key"] != b["terrain_key"]:
            raise ValueError("Different maps in opposite height comparison")
        evidence = compare_heights(right, opposite, box, opposite_height)
        extra["opposite_height"] = dict(sample=metadata, **evidence)
        changes["violations"]["opposite_height"] = evidence["mismatched"]
    if hashes != inputs():
        raise ValueError("Inputs changed during native terrain sampling")
    schema = "terrain-window/3" if "strips" in a else "terrain-window/2"
    return dict(schema=schema, box=list(box), inputs=hashes, before=a, after=b,
                changes=changes, **extra)


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--window", nargs=4, type=int, required=True,
                        metavar=("X", "Z", "WIDTH", "DEPTH"),
                        help="Up to 4M columns. The native sampler reads at most 2M at once.")
    parser.add_argument("--protect", type=int, nargs=3, action="append", default=[],
                        metavar=("X", "Z", "RADIUS"), help="Guard all channels including tree tiles")
    parser.add_argument("--protect-root", type=int, nargs=3, action="append", default=[],
                        metavar=("X", "Z", "RADIUS"),
                        help="Guard ground, material, water, road and exact root columns in this disc")
    parser.add_argument("--opposite-height", type=int, nargs=2, metavar=("SUM_X","SUM_Z"),
                        help="Require equal final heights at x,z and SUM_X-x,SUM_Z-z")
    parser.add_argument("--sampler", type=Path)
    parser.add_argument("--out", type=Path, help="New JSON report")
    parser.add_argument("--allow", choices=["road", "water", "rim"], action="append", default=[],
                        help="Allow deliberate edits to this class and still report them")
    args = parser.parse_args()
    report = review(args.before, args.after, args.window, pins=args.protect,
                    root_pins=args.protect_root, sampler=args.sampler,
                    opposite_height=args.opposite_height)
    report["allowed"] = sorted(set(args.allow))
    failures = [k for k, n in report["changes"]["violations"].items() if n and k not in args.allow]
    report["passed"] = not failures
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        with args.out.open("x", encoding="utf-8", newline="\n") as f:
            json.dump(report, f, sort_keys=True, indent=2)
            f.write("\n")
    print(json.dumps(report, sort_keys=True))
    if failures:
        raise SystemExit("Protected cells changed: " + ", ".join(failures))


if __name__ == "__main__":
    main()
