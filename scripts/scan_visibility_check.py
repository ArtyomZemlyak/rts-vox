"""Compare the range rock bake with independent Blender BVH rays.

Optional, CPU only. Requires bpy (or Blender's Python) in addition to
the bake requirements. The normal asset build does not depend on Blender.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path

import numpy as np
from PIL import Image

if __package__:
    from . import range_rocks as rocks, range_sources, scan_visibility
else:
    import range_rocks as rocks
    import range_sources
    import scan_visibility


def reference(xyz, normals, faces, sample, count=1024):
    import bpy
    from mathutils.bvhtree import BVHTree

    tree = BVHTree.FromPolygons(xyz.tolist(), faces.tolist(), all_triangles=True)
    t = np.arange(count)
    y = (t + .5) * 2 / count - 1
    az = t * 2.399963229728653
    radius = np.sqrt(1 - y*y)
    d = np.stack((radius*np.sin(az), y, radius*np.cos(az)), axis=-1)
    weights = (normals[sample] @ d.T).clip(0, 1)
    directions = d.tolist()
    result = []
    for i, vertex in enumerate(sample):
        origin = (xyz[vertex] + .002 * normals[vertex]).tolist()
        solid = 0.
        for j in np.flatnonzero(weights[i] > 0):
            if tree.ray_cast(origin, directions[j], 2.)[2] is not None:
                solid += weights[i, j]
        result.append(1 - solid / weights[i].sum())
    return np.array(result).clip(0, 1), bpy.app.version_string


def compare(home):
    name = "namaqualand_boulder_05"
    range_sources.verify(home, [name])
    mesh = rocks.read_mesh(home, name)
    xyz, n, uv, faces = mesh
    indices = np.arange(len(xyz))
    # Exclude every vertex inspected during depth bias selection.
    exclude = np.random.Generator(np.random.PCG64(73361)).choice(indices, 4096, replace=False)
    sample = np.random.Generator(np.random.PCG64(83364)).choice(
        np.setdiff1d(indices, exclude), 4096, replace=False)
    expected, blender = reference(xyz, rocks.unit(n), faces, sample)
    baked = scan_visibility.sky_access(*mesh[:2], faces)
    x, y = np.int32(1024 * np.clip(uv[sample], .002, .998)).T
    with Image.open(home / f"{name}_arm_1k.png") as img:
        original = np.asarray(img.convert("RGB"))[:, :, 0] / 255.
    chart = scan_visibility.unwrap(uv, faces, baked, original.shape)
    arm = (rocks.DEST / "range-rocks-arm.rgba").read_bytes()
    target = np.frombuffer(arm, np.uint8, count=1024**2 * 4).reshape(1024, 1024, 4)
    i, j = np.int32(512 * np.clip(uv[sample], .002, .998)).T
    shipped = target[j+512, i+512, 0].astype(float)/255.
    centres = uv[faces].mean(1).clip(.002, .998)
    u, v = np.int32(512 * centres).T
    first = np.int32(1024 * centres).T

    def metrics(values):
        return dict(mae=round(float(abs(expected-values).mean()), 6),
                    bias=round(float((values-expected).mean()), 6),
                    correlation=round(float(np.corrcoef(expected, values)[0, 1]), 6))

    return dict(scan=name, blender=blender, vertices=len(xyz), triangles=len(faces),
                held_out=len(sample), sphere_directions=1024, origin_offset=.002,
                arm_sha256=sha256(arm).hexdigest(),
                raw_centres_below_ten=int((original[first[1], first[0]] < 10/255.).sum()),
                shipped_centres_below_ten=int((target[v+512, u+512, 0] < 10).sum()),
                source_ao=metrics(original[y, x]), geometric_access=metrics(baked[sample]),
                uv_access=metrics(chart[y, x]), shipped_with_micro_normals=metrics(shipped))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("cache", type=Path)
    cli.add_argument("--out", type=Path)
    args = cli.parse_args()
    report = compare(args.cache)
    if report["geometric_access"]["mae"] > .03 or report["shipped_with_micro_normals"]["mae"] > .12:
        raise SystemExit(f"Scan no longer matches independent rays: {report}")
    text = json.dumps(report, indent=2) + "\n"
    if args.out:
        args.out.write_bytes(text.encode("utf-8"))
    print(text, end="")
