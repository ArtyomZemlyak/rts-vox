"""Measure information lost in projecting existing game volumes to 2D.
Run with Python and the studio's PNG decoder. No model inference, network or GPU.
"""
import base64
from collections import defaultdict
from itertools import groupby, product
import json
from pathlib import Path
import re
import runpy
import sys


HERE = Path(__file__).resolve().parent
DATA = HERE.parent
METHODS = ("mask", "diagonal", "depth", "two", "three", "lossless", "shift", "art")


def inputs():
    for path in ("raster-bodies/radial.ron", "stvor/stvor.ron"):
        file = DATA / path
        text = file.read_text(encoding="utf-8")
        assets = json.loads(file.with_suffix(".json").read_text(encoding="utf-8"))["assets"]
        shapes = re.findall(r'\(size:\(([\d, ]+)\),core_size:\d+,voxels:Some\("([a-f0-9]+)"\)', text)
        for dims, volume in shapes:
            size = tuple(map(int, dims.split(",")))
            asset, = [a for a in assets if tuple(a.get("size", [])) == size]
            yield asset["id"], size, bytes.fromhex(volume)
    for name, size in (("t1", (36, 30, 36)), ("t2", (48, 42, 48))):
        yield name, size, (DATA / f"turrets/{name}/surface.bin").read_bytes()


def rays(cells):
    """Integer positions along each ray, in the same frame for opposing views."""
    groups = [defaultdict(list) for _ in range(3)]
    for x, y, z in cells:
        groups[0][y, z].append(x)
        groups[1][x, z].append(y)
        groups[2][x, y].append(z)
    return groups


def intervals(values):
    """Exact occupied span plus the interior gaps from largest to smallest."""
    values = sorted(values)
    gaps = [(a+1, b) for a, b in zip(values, values[1:]) if b > a+1]
    gaps.sort(key=lambda pair: pair[0]-pair[1])
    return values[0], values[-1], gaps


def diagonal(x, y, z):
    # Four body diagonals. Integer ray keys, not area samples of a rasterized mesh.
    return ((x-y, z-y), (x-y, z+y), (x+y, z-y), (x+y, z+y))


def volume_sets(truth, size):
    """Decode projections from scratch. No connectivity repair or silhouette snapping."""
    groups = rays(truth)
    spans = [{key: intervals(values) for key, values in g.items()} for g in groups]
    projected = [set() for _ in range(4)]
    for p in truth:
        for image, uv in zip(projected, diagonal(*p)):
            image.add(uv)
    recon = {name: set() for name in METHODS}
    for x, y, z in product(*(range(d) for d in size)):
        p = x, y, z
        if (x, z) not in spans[1] or (x, y) not in spans[2]:
            continue
        if (y, z-1) in spans[0]:
            recon["shift"].add(p)
        if (y, z) not in spans[0]:
            continue
        recon["mask"].add(p)
        if all(uv in image for image, uv in zip(projected, diagonal(*p))):
            recon["diagonal"].add(p)
        lines = (spans[0][y, z], spans[1][x, z], spans[2][x, y])
        if not all(lo <= d <= hi for d, (lo, hi, _) in zip(p, lines)):
            continue
        recon["depth"].add(p)
        for j, method in enumerate(("two", "three")):
            if any(len(gaps) > j and gaps[j][0] <= d < gaps[j][1]
                   for d, (_, _, gaps) in zip(p, lines)):
                break
            recon[method].add(p)
    # Lossless control: one axis only, using every interval in every vertical column.
    for (x, z), (lo, hi, gaps) in spans[1].items():
        for y in range(lo, hi+1):
            if not any(a <= y < b for a, b in gaps):
                recon["lossless"].add((x, y, z))
    if recon["lossless"] != truth:
        raise ValueError("lossless control failed")
    for method in METHODS[:5]:
        if not truth <= recon[method] <= recon["mask"]:
            raise ValueError("invalid projection subset")
    runs = [len(g)+1 for _, _, g in spans[1].values()]
    return recon, {"occupiedColumns": len(runs), "runs": sum(runs), "maxRuns": max(runs)}


def pack(data):
    out = bytearray()
    for value, items in groupby(data):
        count = sum(1 for _ in items)
        while count:
            length = min(count, 255)
            out.extend((length, value))
            count -= length
    return base64.b64encode(out).decode("ascii")


def art_masks(name, size, truth, studio):
    files = {"veer": "raster-bodies/veer-grid-v2.png", "relay": "raster-bodies/relay-grid.png",
             "stvor-t3": "stvor/art.png", "t1": "turrets/t1/art.png", "t2": "turrets/t2/art.png"}
    path = DATA / files[name]
    grid, raster = studio["grid"], studio["raster"]
    edge = next(grid.frames(size))[0]
    native = grid.check_canvas(path, 3, 2)
    rgb = studio["read_rgb"](path, 3*edge, 2*edge, native_size=native)
    masks, match = [], []
    for i, (_, pitch, x, y, w, h) in enumerate(grid.frames(size)):
        panel = raster.sample_grid(lambda u, v: rgb[v*3*edge+u], grid.keyed,
                                    (x, y, w*pitch, h*pitch), (w, h), grid.pigment, {})
        observed = {grid.orient(i, w, h, u, v) for v, row in enumerate(panel)
                    for u, code in enumerate(row) if code}
        target = {raster.project(*p, size[1])[i % 3] for p in truth}
        match.append(round(100 * len(observed & target) / len(observed | target), 3))
        masks.append(observed)
    # No ground-truth mask, depth, registration correction or connectivity cleanup.
    shape = {p for p in product(*(range(d) for d in size))
             if all(uv in mask for uv, mask in zip(raster.project(*p, size[1]), masks[:3]))}
    return shape, {"file": files[name], "imageSize": native, "maskIoU": match}


def evaluate(name, size, raw, studio):
    nx, ny, nz = size
    if len(raw) != nx*ny*nz or not any(raw):
        raise ValueError(name)
    truth = {(i % nx, i//nx % ny, i//(nx*ny)) for i, b in enumerate(raw) if b}
    recon, columns = volume_sets(truth, size)
    recon["art"], art = art_masks(name, size, truth, studio)
    table = {}
    payload = bytearray(len(raw))
    for j, (method, cells) in enumerate(recon.items()):
        table[method] = {"extra": len(cells-truth), "missing": len(truth-cells),
                         "iou": round(100 * len(cells & truth) / len(cells | truth), 3)}
        for x, y, z in cells:
            payload[x+nx*(y+ny*z)] |= 1 << j
    return {"id": name, "size": size, "count": len(truth), **columns, "art": art, "scores": table}, pack(payload)


def main():
    scripts = DATA.parents[1] / "scripts"
    sys.path.insert(0, str(scripts))
    studio = runpy.run_path(str(scripts / "asset-studio.py"))
    report, data = [], []
    for name, size, raw in inputs():
        row, compressed = evaluate(name, size, raw, studio)
        report.append(row)
        data.append(compressed)
        print(name, row["count"], *(f"{m}:{r['iou']:.2f}" for m, r in row["scores"].items()))
    if [item["id"] for item in report] != ["veer", "relay", "stvor-t3", "t1", "t2"]:
        raise ValueError("unexpected source models")
    result = {"methods": METHODS, "models": report}
    (HERE / "results.json").write_text(json.dumps(result, indent=2)+"\n", encoding="utf-8")
    (HERE / "slices.js").write_text("const study=" + json.dumps(
        dict(result, slices=data), separators=(",", ":")) + ";\n", encoding="utf-8")


if __name__ == "__main__":
    main()
