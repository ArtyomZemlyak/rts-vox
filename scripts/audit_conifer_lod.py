"""CPU silhouette and projected triangle area of the published conifer LODs.

Run python -B -m scripts.audit_conifer_lod [--reference <previous WKM3>].
Nearest-alpha masks at a fixed mip are a reproducible shape proxy. They
do not model temporal filtering, GPU fragment time or the impostor pages.
"""
from argparse import ArgumentParser
from math import cos, sin
from pathlib import Path

from scripts.audit_needle_light import counts, models
from scripts.audit_ray_canopy import charts, estimated_taps
from scripts.audit_tree_sprays import mask, VERTEX
from scripts.world_recipes import conifers


def projected_area(rows, bearing, elevation):
    """Total double-sided projected area including discarded texels and overdraw."""
    u, v, s, t = cos(bearing), sin(bearing), sin(elevation), cos(elevation)
    points = [(x*u-z*v, y*t-(x*v+z*u)*s) for x, y, z, *_ in rows]
    total = 0.
    for j in range(0, len(points), 3):
        (x, y), (a, b), (c, d) = points[j:j+3]
        total += abs((a-x)*(d-y)-(b-y)*(c-x))
    return total * .5


def measure(family, alpha, width, side, elevation):
    # Match instances::pine_lod_xz_boost. The atlas contains consecutive
    # mip levels, beginning with the 1024-square base.
    start = sum(n*n for n in (1024, 512, 256, 128, 64) if n > side)
    mip = alpha[start:start+side*side]
    assert len(mip) == side*side and side in (32, 64, 128)
    covered, area = [0]*3, [0.]*3
    for name in family:
        if name.endswith(("_mid", "_far")):
            continue
        for lod, (suffix, scale) in enumerate(zip(conifers.SUFFIX, (1., 1.04, 1.15))):
            w = width * scale
            rows = [(w*x, y, w*z, *rest) for x, y, z, *rest in family[name+suffix]]
            for bearing in (.0, .88, 2.27):
                covered[lod] += mask(rows, mip, side, bearing, elevation)
                area[lod] += projected_area(rows, bearing, elevation)
    return [x/covered[0] for x in covered[1:]] + [x/area[0] for x in area[1:]]


def audit(world, reference):
    kit = world / "range-industrial.bin"
    family = dict(models(kit))
    assert len(family) == 18
    for name, *_, rows in conifers.modules():
        if name.endswith("_limbs"):
            continue
        assert family[name] == [VERTEX.unpack(VERTEX.pack(*r)) for r in rows], name
    alpha = (world / "range-needles.rgba").read_bytes()[3::4]
    old = dict(models(reference)) if reference else None
    if old is not None:
        assert old.keys() == family.keys()
        for name, rows in family.items():
            if not name.endswith(("_mid", "_far")):
                assert old[name] == rows, name
            assert len(old[name]) == len(rows), name
            assert counts(old[name])[3] == counts(rows)[3], name
        taps = [sum(estimated_taps(c) for c in charts(p)) for p in (reference, kit)]
        assert taps[1] <= taps[0], taps
        print("Estimated alpha taps", *taps)

    print("width mip-side elevation   cover(mid far) area(mid far) relative to near")
    for width, side in ((.35, 32), (.55, 64), (.65, 128)):
        for angle in (.05, .28, .58, .92, 1.15):
            m = measure(family, alpha, width, side, angle)
            values = " ".join(f"{v:.3f}" for v in m)
            if old is not None:
                baseline = measure(old, alpha, width, side, angle)
                values = " ".join(f"{v:.3f}" for v in baseline) + " -> " + values
                if angle <= .28:
                    assert m[0] > baseline[0] + .015 and m[1] > baseline[1] + .10
            print(f"{width:.2f} {side:3d} {angle:.2f}   {values}")
            mid, far, mid_area, far_area = m
            assert .86 < mid < 1.08 and .59 < far < 1.09
            assert mid_area < .91 and far_area < .41
            if angle >= .92:
                assert .85 < far < 1.09


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--reference", type=Path)
    args = parser.parse_args()
    audit(args.root / "data/asset-studio/world", args.reference)
