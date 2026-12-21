"""Compile an existing RON map and explicit owner assignments into world-kit/1 (WKM2)."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
from html import escape
import json
from pathlib import Path
import re
import struct
import tempfile
from uuid import uuid4

from world_recipes import architecture, nature
from world_kit_readback import ALLOWED_OWNER_MATERIALS, VERTEX_STRIDE, strip_ron_comments, verify


ROOT = Path(__file__).resolve().parents[1]
MATERIALS = {
    # roughness, metallic, diffuse transmission
    "wall": (.84, .00, .00),
    "wall_plain": (.84, .00, .00),
    "hangar": (.54, .40, .00),
    "hangar_plain": (.54, .40, .00),
    "masonry": (.89, .00, .00),
    "masonry_plain": (.89, .00, .00),
    "brick": (.87, .00, .00),
    "stone": (.88, .00, .00),
    "chimney": (.90, .00, .00),
    "window": (.34, .18, .00),
    "door": (.76, .04, .00),
    "roof": (.78, .04, .00),
    "gable_roof": (.78, .04, .00),
    "hip_roof": (.78, .04, .00),
    "zinc": (.47, .55, .00),
    "gable_zinc": (.47, .55, .00),
    "hip_zinc": (.47, .55, .00),
    "deck": (.72, .16, .00),
    "deck_center": (.72, .16, .00),
    "deck_line": (.72, .16, .00),
    "deck_edge": (.70, .20, .00),
    "pier": (.85, .00, .00),
    "rail": (.48, .46, .00),
    "frame": (.42, .46, .00),
    "pine": (.83, .00, .16),
    "pine_mid": (.83, .00, .16),
    "pine_far": (.83, .00, .16),
    "shrub": (.86, .00, .14),
    "grass": (.92, .00, .19),
    "boulder": (.91, .02, .00),
    "boulder_slab": (.91, .02, .00),
    "boulder_angular": (.90, .02, .00),
}
NON_OWNER_MODULES = frozenset((
    "gable_roof", "hip_roof", "gable_zinc", "hip_zinc",
    "deck_center", "deck_line", "deck_edge",
    "pine_mid", "pine_far", "shrub", "grass",
    "boulder", "boulder_slab", "boulder_angular",
))


def blocks(scene):
    source = strip_ron_comments(scene.decode("utf8") if isinstance(scene, (bytes, bytearray)) else scene)
    found = re.search(r"\bblocks\s*:\s*\[([^\]]*)\]", source)
    if not found:
        raise ValueError("missing blocks array")
    body = found[1]
    tuples = re.findall(r"\(([^()]+(?:\([^()]*\)[^()]*)*)\)", body)
    parsed = []
    for item in tuples:
        compact = re.sub(r"\s+", "", item)
        if not compact:
            continue
        m_min = re.search(r"\bmin:\(([-\d,]+)\)", compact)
        m_max = re.search(r"\bmax:\(([-\d,]+)\)", compact)
        m_mat = re.search(r"\bmaterial:(\d+)\b", compact)
        if not (m_min and m_max and m_mat):
            raise ValueError("unsupported block syntax")
        lo = [int(x) for x in m_min[1].split(",") if x]
        hi = [int(x) for x in m_max[1].split(",") if x]
        if len(lo) != 3 or len(hi) != 3:
            raise ValueError("expected 3D block bounds")
        parsed.append([*lo, *hi, int(m_mat[1])])
    if not parsed or len(parsed) != len(re.findall(r"\bmaterial\s*:", body)):
        raise ValueError("unsupported block syntax")
    return parsed


def extract_ground_level(scene):
    source = strip_ron_comments(scene.decode("utf8") if isinstance(scene, (bytes, bytearray)) else scene)
    match = re.search(r"\bground_level\s*:\s*(\d+)\b", source)
    return int(match[1]) if match else 16


def mesh(name):
    encoded = name.encode("utf8")
    if not (1 <= len(encoded) <= 16):
        raise ValueError(f"mesh name {name!r} exceeds 16-byte header field")
    if name.startswith("pine"):
        vertices = nature.pine(("pine", "pine_mid", "pine_far").index(name))
    elif name in ("shrub", "grass", "boulder", "boulder_slab", "boulder_angular"):
        vertices = getattr(nature, name)()
    else:
        vertices = architecture.module(name)
    return (
        struct.pack("<16s3fI", encoded, *MATERIALS[name], len(vertices))
        + b"".join(struct.pack("<8fI", *v) for v in vertices)
    )


def compile_kit(spec, scene, jobs):
    if spec["schema"] != "world-kit/1" or spec["world_mm"] != 100:
        raise ValueError("expected world-kit/1 at 100 mm")
    physical = blocks(scene)
    if sha256(json.dumps(physical).encode()).hexdigest() != spec["blocks_sha256"]:
        raise ValueError("map geometry changed, review owners")
    assigned = {}
    for kind, ids in spec["owners"].items():
        if kind not in MATERIALS or kind in NON_OWNER_MODULES:
            raise ValueError(f"invalid module {kind!r}")
        for i in ids:
            if type(i) is not int or not 0 <= i < len(physical) or i in assigned:
                raise ValueError("invalid owner")
            if physical[i][6] not in ALLOWED_OWNER_MATERIALS:
                raise ValueError("air opening or terrain cannot own a mesh")
            assigned[i] = kind
    if not assigned:
        raise ValueError("empty kit")
    ground = extract_ground_level(scene)
    owners = dict(
        schema=spec["schema"],
        ground=ground,
        blocks=physical,
        kinds=[assigned.get(i, "") for i in range(len(physical))],
    )
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        geometry = b"WKM2" + b"".join(pool.map(mesh, MATERIALS))
    # Keep an inspectable reverse index, including later air cuts in source order.
    tiles = {}
    rows = []
    for i, (x, y, z, u, v, w, mat) in enumerate(physical):
        for tx in range(x // 128, (u - 1) // 128 + 1):
            for tz in range(z // 128, (w - 1) // 128 + 1):
                tiles.setdefault(f"{tx},{tz}", []).append(i)
        name = assigned.get(i, "physical" if mat else "air cut")
        rows.append(
            f"<tr><td>{i}</td><td>{escape(name)}</td><td>{mat}</td>"
            f"<td>{x}, {y}, {z}</td><td>{u}, {v}, {w}</td></tr>"
        )
    report = (
        '<!doctype html><meta charset="utf-8"><title>World kit</title>'
        '<style>body{font:16px system-ui;margin:3em}td,th{padding:.3em 1em;text-align:left}'
        'tr:nth-child(even){background:#e8f0ea}</style>'
        f'<h1>{escape(spec["map"])}</h1><p>{len(assigned)} owners · {len(tiles)} tiles · 100 mm</p>'
        '<table><tr><th>Block</th><th>Module</th><th>Material</th><th>Min</th><th>Max (exclusive)</th></tr>'
        + "".join(rows)
        + "</table>"
    )
    return {
        "scene.ron": scene,
        "mesh.bin": geometry,
        "tiles/index.json": json.dumps(tiles, sort_keys=True).encode(),
        "inspection.html": report.encode(),
        "owners.bin": json.dumps(owners, separators=(",", ":")).encode(),
        "world.json": json.dumps(spec, indent=2).encode(),
    }


def build(path, output, jobs, check):
    spec = json.loads(path.read_text("utf8"))
    source = (ROOT / spec["map"]).resolve()
    if not source.is_relative_to(ROOT) or source.suffix != ".ron":
        raise ValueError("expected a repository RON map")
    scene = source.read_bytes()
    parts = compile_kit(spec, scene, jobs)
    if check and parts != compile_kit(spec, scene, 3 - jobs):
        raise ValueError("non-repeatable world kit")
    hashes = {name: sha256(data).hexdigest() for name, data in parts.items()}
    manifest = dict(
        schema="world-kit/1",
        sha256=hashes,
        world_mm=100,
        vertex_stride=VERTEX_STRIDE,
        map=spec["map"],
        ground=json.loads(parts["owners.bin"])["ground"],
        tile_size=128,
        lod=["pine", "pine_mid", "pine_far"],
        bytes={name: len(data) for name, data in parts.items()},
    )
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as temp:
        stage = Path(temp)
        (stage / "tiles").mkdir()
        for name, data in parts.items():
            (stage / name).write_bytes(data)
        (stage / "manifest.json").write_text(json.dumps(manifest, indent=2), "utf8")
        verify(stage)
        (output / "tiles").mkdir(exist_ok=True)
        for name in [*parts, "manifest.json"]:
            # A Windows TemporaryDirectory can have a private ACL. Renaming a file
            # out of it preserves that ACL, making it unreadable by the renderer.
            target = output / name
            pending = target.with_name(f".{target.name}.{uuid4().hex}")
            try:
                pending.write_bytes((stage / name).read_bytes())
                pending.replace(target)
            finally:
                pending.unlink(missing_ok=True)
    print(f"{spec['map']}  {len(blocks(scene))} blocks  {len(MATERIALS)} meshes  {hashes['mesh.bin']}")


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recipe", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--jobs", choices=(1, 2), type=int, default=1)
    args = parser.parse_args(argv)
    build(args.recipe, args.out, args.jobs, args.verify)
