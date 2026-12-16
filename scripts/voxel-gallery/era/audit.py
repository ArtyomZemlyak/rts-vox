"""Audit exported cells independently of the intermediate image-unit statistics."""

import json
import re
from math import prod

from assemble import PITCH, SIZES, out, paths, read, sec, unit


def audit(name, tag, stats):
    key = name + tag
    scene = (out / (key + ".ron")).read_text()
    (row,) = [line for line in scene.splitlines() if 'voxels:Some("' in line]
    size = tuple(map(int, re.search(r"size:\(([0-9,]+)\)", row)[1].split(",")))
    assert list(size) == stats["grid"]
    assert f"cell_mm:Some({PITCH[name]})" in row
    vol = bytes.fromhex(re.search(r'voxels:Some\("([a-f0-9]+)"', row)[1])
    assert len(vol) == prod(size)
    solid = len(vol) - vol.count(0)
    assert solid == stats["solid"]
    exterior = sec._exterior_air_mask(*size, vol)
    closed = vol.count(0) - sum(exterior)
    assert closed > 0, f"{key}: no enclosed voids"
    skin = sec._exterior_shell_mask(*size, vol, exterior)
    assert len(sec._label_components(*size, vol)[1]) == 1
    nx, ny, nz = size
    front, side, top = bytearray(nz * ny), bytearray(nx * ny), bytearray(nx * nz)
    for i, v in enumerate(vol):
        if not v:
            continue
        x, y, z = i % nx, i // nx % ny, i // (nx * ny)
        front[z + nz * (ny - 1 - y)] = 1
        side[x + nx * (ny - 1 - y)] = 1
        top[x + nx * z] = 1
    # Compare against the fitting data, NOT an independent test of concept fidelity.
    _, guides, _, _ = unit.read_sheet(paths(name)[0], read, register=size)
    overlap = {}
    for view, mask in zip(("front", "side", "top"), (front, side, top)):
        guide = guides[view]
        assert len(guide) == len(mask)
        common = sum(a & b for a, b in zip(mask, guide))
        overlap[view] = common / (sum(guide) + sum(mask) - common)
        if tag == "b":
            assert overlap[view] == stats["iou"][view], (key, view)
    result = {"closed": closed, "fit": overlap}
    if name == "link":
        # Derive the rotation axis from actual material at the split, as in studio_rig.
        mid = nx // 2
        contacts = [
            (z, y)
            for z in range(nz)
            for y in range(ny)
            if all(vol[x + nx * (y + ny * z)] for x in (mid - 1, mid))
        ]
        z, _ = min(contacts, key=lambda p: (abs(p[0] - nz // 2), abs(p[1] - ny // 2)))
        result["pivot"] = [mid, z]
    return result, (size, skin, exterior)


def verify(name):
    result = {}
    shells = {}
    for tag in "abc":
        stats = json.loads((out / (name + tag + ".json")).read_text())
        result[tag], shells[tag] = audit(name, tag, stats)
    assert shells["a"] == shells["c"], f"{name}: locked exterior differs"
    return result


if __name__ == "__main__":
    for name in SIZES:
        for tag, values in verify(name).items():
            print(
                name + tag,
                values["closed"],
                [round(100 * p, 1) for p in values["fit"].values()],
                values.get("pivot", ""),
            )
