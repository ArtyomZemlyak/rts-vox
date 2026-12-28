"""Compile original, articulated equipment layers against the game's stock chassis.

Generate registration grids with render/examples/studio-volume. All art is
authored in local group coordinates. Rendering and fracture share the owner.
"""

import argparse
import hashlib
import json
import struct
from collections import defaultdict
from math import floor
from pathlib import Path

import fleet_glb
import fleet_mounts
import meridian
from fleet_art import civil, feet, plating, running, special, stations

GROUPS = {
    running: ["Tank", "LightningTank", "EidolonTank", "Artillery", "ArtilleryT2"],
    feet: ["Strider", "Spider", "Walker04", "Commander", "RazlomT3"],
    stations: [
        "TurretT1",
        "TurretT2",
        "ArtilleryTurretT2",
        "ArtilleryTurretT3",
        "NuclearSilo",
        "Base",
    ],
    civil: [
        "KilFactoryT1",
        "KilFactoryT2",
        "KilFactoryT3",
        "KilFactoryT4",
        "GrebenStorage",
        "PowerPlantT1",
        "PowerPlantT2",
        "PowerPlantT3",
    ],
    special: ["PryahaT4", "KupelT4", "Crawler", "SkobaDrone"],
}
ART = {kind: module for module, kinds in GROUPS.items() for kind in kinds}


class Group:
    """Half-open physical grid. Beams and shutters can use any continuous coordinate."""

    def __init__(self, part, segment, cells):
        self.segment = segment
        self.mm = part["mm"]
        self.split = part["split"]
        self.size = tuple(part["size"])
        self.origin = part["origin"]
        self.axes = part["axes"]
        self.cells = cells
        self.lo = tuple(min(p[i] for p in cells) for i in range(3))
        self.hi = tuple(max(p[i] for p in cells) + 1 for i in range(3))
        self._faces = {}

    def edge(self, axis, sign, a, b):
        if axis not in self._faces:
            grid = self._faces[axis] = {}
            i, j = (axis + 1) % 3, (axis + 2) % 3
            for p in self.cells:
                key = p[i], p[j]
                q = p[axis]
                span = grid.get(key)
                if span is None:
                    grid[key] = [q, q + 1]
                elif q < span[0]:
                    span[0] = q
                elif q >= span[1]:
                    span[1] = q + 1
        span = self._faces[axis].get((floor(a), floor(b)))
        return span[sign > 0] if span else None

    def top(self, x, z):
        return self.edge(1, 1, z, x)


def load(root, kind):
    sections = json.loads((root / (kind + ".json")).read_bytes())
    data = memoryview((root / (kind + ".bin")).read_bytes())
    for i, part in enumerate(sections):
        nx, ny, nz = part["size"]
        raw, data = data[: nx * ny * nz], data[nx * ny * nz :]
        if len(raw) != nx * ny * nz:
            raise ValueError(f"Truncated volume {kind}")
        split = part["split"] if not i else 0
        layers = defaultdict(dict)
        for k, c in enumerate(raw):
            if c:
                y = k // nx % ny
                segment = i - 1 if i else (255 if 0 < split <= y else None)
                layers[segment][k % nx, y, k // (nx * ny)] = c
        for segment, points in layers.items():
            yield Group(part, segment, points)
    if data:
        raise ValueError(f"Trailing bytes {kind}")


def sculpt(kind, group):
    m = meridian.Model()
    ART[kind].build(m, kind, group)
    plating.build(m, kind, group)
    return m


# Four extra cells around the original grid keep overhanging lights and
# machinery representable on both sides. Local coordinates are 1/256 cell.
PAD = 4
Q = 64
ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "data/asset-studio/fleet/series"
MODELS = OUT.parent / "registered"


def nearest(cell, occupied):
    x, y, z = cell
    if cell in occupied:
        return cell
    for ds in OFFSETS:
        p = x + ds[0], y + ds[1], z + ds[2]
        if p in occupied:
            return p


def distance(p, q):
    return sum((a - b) ** 2 for a, b in zip(p, q))


def shift(p):
    return tuple(a + PAD for a in p)


OFFSETS = sorted(
    (
        (i, j, k)
        for k in range(-2, 3)
        for j in range(-2, 3)
        for i in range(-2, 3)
        if 0 < i * i + j * j + k * k <= 5
    ),
    key=lambda p: (sum(x * x for x in p), p[::-1]),
)


def geometry(model):
    for (_, mat, role), pieces in model.parts.items():
        for piece in pieces:
            yield mat, [(None, [tuple(round(v, 6) for v in p) for p in poly]) for poly, _ in piece]


def anchored(group, model, report):
    """Clip the original art, retaining both sides of any future fracture.
    Reject a whole component if the surface fitting strayed over open air.
    """
    import mesh_to_studio as mesh

    anchors = {}
    pieces = []
    used = {}
    for mat, faces in geometry(model):
        report["designed"] += 1
        for _, poly in faces:
            if len({tuple(round(p * 256) for p in v) for v in poly}) < 3:
                raise ValueError(f"Plate smaller than one texture sample {poly}")
        cuts = dict(mesh.partition(faces))
        if not cuts:
            raise ValueError("Missing partition")
        for p in cuts:
            if p not in anchors:
                anchors[p] = nearest(p, group.cells)
        if any(anchors[p] is None for p in cuts):
            report["out_of_bounds"] += 1
            continue
        volume = mesh.volume(faces)
        check = sum(mesh.volume(f) for f in cuts.values())
        if abs(volume - check) > 1e-5 * max(1.0, volume):
            raise ValueError(f"Bad split {volume}, {check}")
        for p in cuts:
            used[p] = anchors[p]
        pieces.append((mat, faces, cuts))
    return pieces, used


def encode(group, pieces, used, report):
    import mesh_to_studio as mesh

    size = tuple(i + 2 * PAD for i in group.size)
    if max(size) > 255:
        raise ValueError(f"Unsupported grid {size}")
    cells = {shift(p): 17 for p in sorted(set(used.values()), key=lambda p: p[::-1])}
    ids = {p: i for i, p in enumerate(cells)}
    owner = {p: ids[shift(q)] for p, q in used.items()}

    def offset(faces):
        return [(side, [shift(p) for p in poly]) for side, poly in faces]

    packed = [
        (mat, offset(faces), {k: offset(v) for k, v in cuts.items()}) for mat, faces, cuts in pieces
    ]
    data = bytearray(struct.pack("<4s3BBH", b"VXA1", *size, 1, Q))
    report["triangles"] += mesh.encode_group(data, cells, owner, packed, size, Q)
    data.extend(b"\x01S\x01S")
    report["owners"] += len(cells)
    report["solids"] += len(pieces)
    report["max_cell_offset_sq"] = max(
        [report["max_cell_offset_sq"]] + [distance(p, q) for p, q in used.items()]
    )
    return data


def build(root, out, kind, glb_out=None, glb_in=None, *, artist=sculpt):
    if artist is sculpt and kind not in ART:
        raise ValueError(f"No registered rig for {kind}")
    groups = []
    rig = list(load(root, kind))
    spec = fleet_glb.descriptor(root, kind, rig)
    path = (glb_out or glb_in or MODELS) / (kind + ".glb")
    if glb_out:
        # A proposed accessory can be cropped away by registration. Reject
        # whole loose islands before exporting GLB, including detached trim.
        drawing = []
        proposal = {"designed": 0, "out_of_bounds": 0, "unseated": 0}
        for group in rig:
            pieces, _ = anchored(group, artist(kind, group), proposal)
            loose = fleet_mounts.unsupported(pieces, group.cells)
            proposal["unseated"] += len(loose)
            drawing.append((group, [p for i, p in enumerate(pieces) if i not in loose]))
        if artist is not sculpt and (proposal["out_of_bounds"] or proposal["unseated"]):
            raise ValueError(f"{kind}: incomplete equipment registration {proposal}")
        fleet_glb.export(path, spec, drawing)
        print(
            f"{kind}: {proposal['out_of_bounds']} outside, {proposal['unseated']} loose culled",
            flush=True,
        )
        del drawing
    # Always compile the actual GLB. This makes a round trip through its
    # float32 coordinates mandatory even for a locally regenerated design.
    report = {
        "owners": 0,
        "triangles": 0,
        "solids": 0,
        "designed": 0,
        "out_of_bounds": 0,
        "max_cell_offset_sq": 0,
    }
    for group, m in zip(rig, fleet_glb.read(path, spec), strict=True):
        pieces, used = anchored(group, m, report)
        if fleet_mounts.unsupported(pieces, group.cells):
            raise ValueError(f"{kind} {fleet_glb.name(group)}: loose components after import")
        if not pieces:
            continue
        data = encode(group, pieces, used, report)
        segment = 254 if group.segment is None else group.segment
        groups.append(struct.pack("<B3BHI", segment, *group.size, group.mm, len(data)) + data)
    if not groups:
        raise ValueError(f"No surface geometry on {kind}")
    if report["out_of_bounds"]:
        raise ValueError(f"{kind}: imported component crosses the registration boundary")
    report["glb_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
    buf = struct.pack("<4sB", b"VXF1", len(groups)) + b"".join(groups)
    if len(buf) > 32 * 1024 * 1024:
        raise ValueError("assembly exceeds the runtime byte budget")
    report["vxf_sha256"] = hashlib.sha256(buf).hexdigest()
    report["sections"] = len(groups)
    report["bytes"] = len(buf)
    out.mkdir(parents=True, exist_ok=True)
    (out / (kind + ".vxf")).write_bytes(buf)
    print(
        kind,
        f"{report['solids']}/{report['designed']}",
        report["owners"],
        report["triangles"],
        len(buf),
        flush=True,
    )
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--grid", type=Path, required=True)
    parser.add_argument("--out", type=Path, default=OUT)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--glb-out", type=Path, help="Export assembled models with their reference hulls"
    )
    mode.add_argument(
        "--glb-in", type=Path, help="Recompile the registered models in this directory"
    )
    parser.add_argument("kinds", nargs="*")
    args = parser.parse_args()
    report_file = args.out / "report.json"
    reports = json.loads(report_file.read_bytes()) if args.kinds and report_file.exists() else {}
    for unit in args.kinds or ART:
        reports[unit] = build(args.grid, args.out, unit, args.glb_out, args.glb_in)
    ordered = {kind: reports[kind] for kind in ART if kind in reports}
    report_file.write_text(json.dumps(ordered, indent=2) + "\n", encoding="utf-8", newline="\n")
