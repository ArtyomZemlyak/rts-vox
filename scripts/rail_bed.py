"""Bake the non-voxel part of a track bed using the same PBR codec as rolling stock.

Run python -B scripts/rail_bed.py from a checkout with the asset tools installed.
All dimensions in the height fit are millimetres. The source stores colour only.
"""
import argparse
import hashlib
from pathlib import Path

import numpy as np
from PIL import Image
if __package__:
    from . import aaa_bc
else:
    import aaa_bc


ROOT = Path(__file__).resolve().parents[1] / "data/asset-studio/track"
SOURCE = "05134d66285177b357a310ba6ef3f0b498c3d2121b9d0891ba9dac87ee95c96c"
PITCH_MM = 3600
SIDE = 1024


def quantize(a):
    return np.clip(a * 255 + .5, 0, 255).astype("u1")


def periodic_crop(a, axis, size):
    # Wrapped overlap outside the tile. Use the start and end of one continuous
    # strip at the wrap, not the same mirrored row of stones.
    pad = a.shape[axis] - size
    if not 1 < pad < size:
        raise ValueError("Need one border on each axis")
    view = np.moveaxis(a, axis, 0)
    out = view[:size].copy()
    t = (np.arange(pad, dtype=np.float32) + .5) / pad
    t = (t*t*(3 - 2*t))[:, None, None]
    out[:pad] = view[size:] * (1 - t) + view[:pad] * t
    return np.moveaxis(out, 0, axis)


def blur(field, offsets):
    for offset in offsets:
        for axis in [0, 1]:
            field = .5 * field + .25 * (np.roll(field, offset, axis) + np.roll(field, -offset, axis))
    return field


def materials(source):
    if hashlib.sha256(source.read_bytes()).hexdigest() != SOURCE:
        raise ValueError("Unexpected aggregate sample")
    with Image.open(source) as image:
        rgb = np.asarray(image.convert("RGB"), dtype="f") / 255
    rgb = periodic_crop(periodic_crop(rgb, 0, SIDE), 1, SIDE)
    luma = rgb @ np.array([.2126, .7152, .0722], dtype="f")
    chips = luma - blur(luma, [1, 2, 3])
    # Local contrast gives a shallow relief proxy. Dark minerals should not
    # turn into deep holes and large weather stains should remain flat.
    height = 1.15 * np.tanh(6 * blur(chips, [1])) + .26 * np.tanh(9 * chips)
    def slope(axis):
        diff = np.roll(height, -1, axis) - np.roll(height, 1, axis)
        return diff * (SIDE / (2 * PITCH_MM))
    normal = np.stack((-slope(1), slope(0), np.ones_like(chips)), axis=2)
    normal /= np.linalg.norm(normal, axis=2, keepdims=True)
    ao = 1 - np.clip(-.18 * height, 0, .17)
    roughness = np.clip(.80 + .05 * np.tanh(-6 * chips) + .06 * np.tanh(height), .58, .94)
    orm = np.stack((ao, roughness, np.zeros_like(chips)), axis=2)
    # Vertex tint still carries the construction/damage state, including
    # warm sleepers and shaded supports. Modulate it around a neutral point.
    color = np.clip(.80 + (rgb - rgb.mean((0, 1))) * .87, .28, 1)
    return dict(albedo=quantize(color), normal=quantize(normal * .5 + .5), orm=quantize(orm))


def bake(folder=ROOT, verify=False):
    pack = aaa_bc.encode_surface(materials(folder / "aggregate.png"), side=SIDE)
    for key, data in pack.items():
        target = folder / (key + ".ktx2")
        aaa_bc.read_ktx(key, data, side=SIDE)
        if verify:
            if target.read_bytes() != data:
                raise ValueError(f"Outdated track bed texture {key}")
        else:
            target.write_bytes(data)
        print(key, len(data), hashlib.sha256(data).hexdigest())


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--verify", action="store_true")
    p.add_argument("--folder", type=Path, default=ROOT)
    args = p.parse_args()
    bake(args.folder, args.verify)
