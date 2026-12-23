"""Verify the paused world's appearance after continuous and distant camera returns.

All observations come from a single native route. Compares every return with
the FIRST observation of its pose, so both slow settling and hysteresis show.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path

import numpy as np
from PIL import Image, ImageChops

if __package__:
    from .world_capture import EXE, ROOT, capture_scene
    from .range_views import SCENE, LOOKS, VIEWS
    from .world_motion import read_luma, sampling_grid
    from .world_files import publish
else:
    from world_capture import EXE, ROOT, capture_scene
    from range_views import SCENE, LOOKS, VIEWS
    from world_motion import read_luma, sampling_grid
    from world_files import publish

# Arrival at the junction, hold, pan across the map, back via the hollow.
SEQUENCE = ("steppe live elm highpass dirt dirt dirt wet steppe glade "
            "dirt dirt dirt wet glade glade glade").split()


def route(sequence):
    if not 2 <= len(sequence) <= 64 or len(sequence) == len(set(sequence)):
        raise ValueError("Expected 2..64 cameras with at least one repeated name")
    return {f"{index:02}-{name}": VIEWS[name][1] for index, name in enumerate(sequence)}


def compare(first, other):
    with Image.open(first) as a, Image.open(other) as b:
        if a.size != b.size:
            raise ValueError(f"Different sizes for {first} and {other}")
        # Absolute RGB error, never unsigned subtraction. One coloured pixel
        # counts once, even if it trips the threshold in multiple channels.
        delta = np.asarray(ImageChops.difference(a.convert("RGB"), b.convert("RGB")))
    peak = delta.max(axis=2)
    large = int(np.count_nonzero(peak > 12))
    return dict(pixels=peak.size, changed=large, fraction_above_12=large/peak.size,
                mean_rgb=float(delta.mean()), maximum=int(peak.max()))


def measure(sequence, folder, max_fraction):
    if not 0 <= max_fraction <= 1:
        raise ValueError("Expected a fraction of pixels in 0..1")
    first, grid, pairs, failures = {}, {}, [], []
    previous = None
    for name, key in zip(sequence, route(sequence), strict=True):
        source = folder / f"{key}.png"
        if name in first:
            match = first[name]
            delta = compare(folder / f"{match}.png", source)
            pairs.append(dict(view=name, first=match, current=key, hold=name == previous, **delta))
            if delta["fraction_above_12"] > max_fraction:
                failures.append(key)
        else:
            first[name] = key
            grid[name] = sampling_grid(read_luma(source))
        previous = name
    return dict(pairs=pairs, grid=grid, failures=failures, max_fraction=max_fraction)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT / "out/proving-ground-v2/revisit")
    parser.add_argument("--scene", type=Path, default=SCENE)
    parser.add_argument("--survey", type=Path)
    parser.add_argument("--exe", type=Path, default=EXE)
    parser.add_argument("--look", choices=LOOKS, default="golden")
    parser.add_argument("--zone", type=int, default=7)
    parser.add_argument("--views", nargs="+", choices=VIEWS, default=SEQUENCE)
    parser.add_argument("--dimensions", default="3840,2160")
    parser.add_argument("--max-fraction", type=float, default=.0001,
                        help="Largest accepted fraction of pixels with an absolute RGB channel error >12")
    args = parser.parse_args()
    w, h = map(int, args.dimensions.split(","))
    if not (320 <= w <= 8192 and 180 <= h <= 8192 and 0 <= args.max_fraction <= 1):
        parser.error("Expected WIDTH,HEIGHT and a fraction in 0..1")
    cameras = route(args.views)
    out = args.out.resolve()
    scene, exe = (p.resolve(strict=True) for p in (args.scene, args.exe))
    survey = args.survey.resolve(strict=True) if args.survey else None
    inputs = {p.name: sha256(p.read_bytes()).hexdigest() for p in (scene, exe, survey) if p}
    capture_scene(scene, exe, out, args.look, cameras, args.dimensions, zone=args.zone, survey=survey)
    report = dict(cameras=cameras, dimensions=[w, h], inputs=inputs, zone=args.zone, look=args.look,
                  aa="spatial", **measure(args.views, out, args.max_fraction))
    for pair in report["pairs"]:
        print(pair["first"], pair["current"], pair["changed"], "/", pair["pixels"])
    publish(out / "revisit.json", (json.dumps(report, indent=2) + "\n").encode())
    if report["failures"]:
        raise SystemExit("Unstable views: " + ", ".join(report["failures"]))


if __name__ == "__main__":
    main()
