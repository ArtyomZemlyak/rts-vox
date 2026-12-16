"""Known-volume check, with no colours, interior carving, or generated art."""

import json
import math

from assemble import DRIVE, SIZES, build
from projection import cameras, directory, modes


def render(size, body, yaw, el):
    """Approximate a silhouette by splatting projected centres on a four-sample grid."""
    nx, ny, _nz = size
    a, b = math.radians(yaw), math.radians(el)
    c, s, u, v = math.cos(a), math.sin(a), math.sin(b), math.cos(b)
    points = set()
    for i, cell in enumerate(body):
        if not cell:
            continue
        x, y, z = i % nx, i // nx % ny, i // (nx * ny)
        points.add(
            (round(4 * (c * x - s * z)), round(4 * (u * (s * x + c * z) - v * y)))
        )
    return {
        (x + i, y + j) for x, y in points for i in range(-2, 3) for j in range(-2, 3)
    }


def synthetic(name):
    import asset_studio_projection as projector
    import asset_studio_visual_hull as hull

    size = SIZES[name]
    nx, ny, nz = size
    truth = bytearray(nx * ny * nz)
    for x, y, z in build(name)[0]:
        truth[x + nx * (y + ny * z)] = 1
    lines = projector.rays(size, truth)
    masks = {key: bytes(map(bool, r)) for key, r in zip(projector.VIEWS, lines)}
    # Nine-level range samples, rounded to the closest surface band.
    levels = {
        key: [round(255 * round(8 * col[-1] / (n - 1)) / 8) if col else -1 for col in r]
        for key, n, r in zip(projector.VIEWS, size, lines)
    }
    raw, _ = hull.reconstruct(size, masks["front"], masks["side"], masks["top"])
    yaw, el = cameras[name][:2]
    guide = render(size, truth, yaw, el)
    edge = 768
    magenta = (255, 0, 255)
    pixels = [magenta] * (edge**2)
    for x, y in guide:
        i, j = x + edge // 2, y + edge // 2
        assert 0 <= i < edge and 0 <= j < edge
        pixels[i + edge * j] = (0, 0, 0)
    prior = projector.oblique(size, raw, pixels, edge, [yaw, el, 0, 0, 1000, 1000])
    other = render(size, truth, yaw + 132, el + 11)
    result = {}
    for mode in modes:
        variant = (
            raw
            if mode == "base"
            else projector.fit(
                size, raw, levels, mode, bool(DRIVE[name]), DRIVE[name], prior
            )[0]
        )
        common = sum(a & b for a, b in zip(truth, variant))
        projected = render(size, variant, yaw + 132, el + 11)
        result[mode] = {
            "iou": round(100 * common / (sum(truth) + sum(variant) - common), 2),
            "unseen": round(100 * len(projected & other) / len(projected | other), 2),
            "missed": sum(truth) - common,
        }
    return result


if __name__ == "__main__":
    directory.mkdir(exist_ok=True)
    records = {name: synthetic(name) for name in SIZES}
    (directory / "known.json").write_text(json.dumps(records, indent=2))
    for name, row in records.items():
        print(name, [(v["iou"], v["unseen"]) for v in row.values()])
