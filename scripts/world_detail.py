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


def validate(box):
    x, z, width, depth = box
    if (min(x, z) < 0 or min(width, depth) < 1 or width*depth > MAX_COLUMNS
            or max(x+width, z+depth) > 0xffff_ffff):
        raise ValueError(f"Invalid native terrain window {box}")


def decode(raw, box):
    validate(box)
    x, z, width, depth = box
    if len(raw) != HEADER.size + width*depth*8:
        raise ValueError("Unexpected terrain window length")
    sig, key, *bounds = HEADER.unpack_from(raw)
    if sig != b"RTSWIND1" or tuple(bounds) != tuple(box):
        raise ValueError("Wrong terrain window or format")
    data = np.frombuffer(raw, dtype="<u2", offset=HEADER.size).reshape(depth, width, 4)
    if np.any(data[..., 3] > 3):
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


def quantify(before, after, box, pins=()):
    validate(box)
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
    for u, v, radius in pins:
        if radius < 0 or min(u-radius-x, v-radius-z, x+w-1-u-radius, z+d-1-v-radius) < 0:
            raise ValueError("Protected disc must fit inside the terrain window")
        pin_list.append(dict(x=u, z=v, radius=radius,
                             changed=count(np.hypot(xs-u, zs-v) <= radius)))
    guard = dict(road=count(changed & roads), water=count(changed & wet),
                 rim=count(changed & rim), pins=sum(p["changed"] for p in pin_list))
    return dict(columns=w*d, changed=count(changed), height=count(delta),
                top_material=count(material), tree_cell=count(flags & 1),
                road_flag=count(flags & 2), water_level=count(before[..., 2] != after[..., 2]),
                terrain=count(terrain), minimum_dm=int(delta.min()), maximum_dm=int(delta.max()),
                added_voxels=int(delta[delta > 0].sum(dtype=np.int64)),
                removed_voxels=int(-delta[delta < 0].sum(dtype=np.int64)),
                nearest_road_dm=distance(roads), nearest_water_dm=distance(wet),
                changed_bounds=([int(xs.min()), int(zs.min()), int(xs.max()+1), int(zs.max()+1)]
                                if len(xs) else None),
                protected=pin_list, violations=guard)


def review(first, second, box, *, pins=(), sampler=None):
    exe = ws.sampler(sampler)
    paths = [Path(p).resolve(strict=True) for p in (first, second, exe)]
    def inputs():
        return dict(zip(("before", "after", "sampler"),
                        (sha256(p.read_bytes()).hexdigest() for p in paths)))
    hashes = inputs()
    a, left = sample(paths[0], box, exe)
    b, right = sample(paths[1], box, exe)
    if hashes != inputs():
        raise ValueError("Inputs changed during native terrain sampling")
    return dict(schema="terrain-window/1", box=list(box), inputs=hashes, before=a, after=b,
                changes=quantify(left, right, box, pins))


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--window", nargs=4, type=int, required=True,
                        metavar=("X", "Z", "WIDTH", "DEPTH"))
    parser.add_argument("--protect", type=int, nargs=3, action="append", default=[],
                        metavar=("X", "Z", "RADIUS"))
    parser.add_argument("--sampler", type=Path)
    parser.add_argument("--out", type=Path, help="New JSON report")
    parser.add_argument("--allow", choices=["road", "water", "rim"], action="append", default=[],
                        help="Allow deliberate edits to this class and still report them")
    args = parser.parse_args()
    report = review(args.before, args.after, args.window, pins=args.protect, sampler=args.sampler)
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
