"""Compile an existing RON map and explicit owner assignments into world-kit/1 (WKM3)."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
from html import escape
import json
import math
from pathlib import Path
import re
import struct
import tempfile

if __package__:
    from .world_files import publish
    from .world_recipes import architecture, crags, fabrication, littoral, nature, structures
    from . import world_kit_readback as legacy
else:
    from world_files import publish
    from world_recipes import architecture, crags, fabrication, littoral, nature, structures
    import world_kit_readback as legacy

ALLOWED_OWNER_MATERIALS = legacy.ALLOWED_OWNER_MATERIALS
VERTEX_STRIDE = legacy.VERTEX_STRIDE
strip_ron_comments = legacy.strip_ron_comments


ROOT = Path(__file__).resolve().parents[1]
MATERIALS = {
    # roughness, metallic, WPK3 surface, material flags (mask, emission, no shadow)
    "wall": (.84, 0, 0, 0),
    "wall_plain": (.84, 0, 0, 0),
    "hangar": (.74, .88, 10, 0),
    "hangar_plain": (.74, .88, 10, 0),
    "masonry": (.89, 0, 1, 0),
    "masonry_plain": (.89, 0, 1, 0),
    "brick": (.87, 0, 1, 0),
    "stone": (.88, 0, 1, 0),
    "chimney": (.9, 0, 1, 0),
    "window": (.8, 0, 8, 2),
    "door": (.8, .87, 10, 0),
    "roof": (.87, 0, 2, 0),
    "gable_roof": (.87, 0, 2, 0),
    "hip_roof": (.87, 0, 2, 0),
    "zinc": (.82, .9, 3, 0),
    "gable_zinc": (.82, .9, 3, 0),
    "hip_zinc": (.82, .9, 3, 0),
    "deck": (.92, 0, 4, 0),
    "deck_center": (.92, 0, 4, 0),
    "deck_line": (.92, 0, 4, 0),
    "deck_edge": (.92, 0, 4, 0),
    "pier": (.85, 0, 1, 0),
    "rail": (.77, .87, 3, 0),
    "frame": (.79, .9, 10, 0),
    "pine": (.93, 0, 6, 1),
    "pine_mid": (.93, 0, 6, 1),
    "pine_far": (.93, 0, 6, 1),
    "pine_trunk": (.91, 0, 5, 0),
    "shrub": (.92, 0, 6, 1),
    "grass": (.95, 0, 6, 5),
    "boulder": (.91, 0, 7, 0),
    "boulder_slab": (.91, 0, 7, 0),
    "boulder_angular": (.9, 0, 7, 0),
    "boulder_tall": (.9, 0, 7, 0),
    "boulder_flat": (.91, 0, 7, 0),
    "rubble_skirt_01": (.94, 0, 9, 0),
    "rubble_skirt_02": (.94, 0, 9, 0),
    "rubble_skirt_03": (.94, 0, 9, 0),
    "pine_stump": (.91, 0, 5, 0),
}
NON_OWNER_MODULES = frozenset((
    "gable_roof", "hip_roof", "gable_zinc", "hip_zinc",
    "deck_center", "deck_line", "deck_edge",
    "pine_mid", "pine_far", "shrub", "grass",
    "pine_trunk", "boulder", "boulder_slab", "boulder_angular", "boulder_tall", "boulder_flat",
    "rubble_skirt_01", "rubble_skirt_02", "rubble_skirt_03",
    "pine_stump",
))


# Keep MATERIALS as the exact published default stream. New owner meshes
# follow it only in kits that actually use those names.
_PROFILES = (littoral, structures, fabrication)
_PROFILE_SOURCE = {name: module for module in _PROFILES for name in module.NAMES}
_OPTIONAL = {**dict.fromkeys(crags.NAMES, (.91, 0, 7, 0)),
             **{name: module.MATERIALS[name] for name, module in _PROFILE_SOURCE.items()}}
_ALL_MATERIALS = {**MATERIALS, **_OPTIONAL}


def allowed_owner(kind, material):
    if kind in _PROFILE_SOURCE:
        return material == _PROFILE_SOURCE[kind].OWNERS[kind]
    if kind in crags.NAMES:
        return material == 6
    return kind in MATERIALS and kind not in NON_OWNER_MODULES and material in ALLOWED_OWNER_MATERIALS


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


def check_bindings(scene, table):
    """Match the renderer before previewing with an already compiled owner table."""
    physical = blocks(scene)
    key = json.loads(table)
    expected, names = key["blocks"], key["kinds"]
    if key.get("schema") != "world-kit/1" or not expected or len(expected) != len(names):
        raise ValueError("invalid world-kit ownership table")
    dy = extract_ground_level(scene) - key["ground"]
    for i, (bounds, kind) in enumerate(zip(expected, names)):
        u, y, v, a, top, b, mat = bounds
        need = [u, y + dy, v, a, top + dy, b, mat]
        got = physical[i] if i < len(physical) else None
        # Preflight can also receive a legacy table with an external mesh
        # library. Only the new reserved names require a known profile here.
        valid = (allowed_owner(kind, mat) if kind.startswith(("crag_", "shore_", "arc_", "fab_"))
                 else mat in ALLOWED_OWNER_MATERIALS)
        if got != need or (kind and not valid):
            raise ValueError(f"world-kit owner {i} ({kind!r}) expected {need}, got {got}. "
                             "Recompile the matching world kit before previewing this scene.")
    return len(expected)


def mesh(name):
    encoded = name.encode("utf8")
    if name in ("pine", "pine_mid", "pine_far"):
        vertices = nature.pine(("pine", "pine_mid", "pine_far").index(name))
    elif name in crags.NAMES:
        vertices = crags.vertices(name)
    elif name in _PROFILE_SOURCE:
        vertices = _PROFILE_SOURCE[name].vertices(name)
    elif name.startswith("rubble_skirt_"):
        vertices = nature.rubble(int(name[-2:]))
    elif name.startswith("boulder") or name in ("shrub", "grass", "pine_trunk", "pine_stump"):
        vertices = getattr(nature, name)()
    else:
        vertices = architecture.module(name)
    return (
        struct.pack("<H", len(encoded)) + encoded
        + struct.pack("<ffBBI", *_ALL_MATERIALS[name], len(vertices))
        # WKM2 colors are little-endian packed 0x00RRGGBB.
        + b"".join(struct.pack("<8fI", *v) for v in vertices)
    )


def read_meshes(raw):
    """Check WKM3 records to EOF. Two-sided cards have transferred normals."""
    if raw[:4] != b"WKM3":
        raise ValueError("mesh header")
    at, library = 4, {}
    while at < len(raw):
        if at + 2 > len(raw):
            raise ValueError("missing name length")
        size, = struct.unpack_from("<H", raw, at)
        at += 2
        if not size or at + size + 14 > len(raw):
            raise ValueError("truncated mesh header")
        name = raw[at:at+size].decode("utf8")
        at += size
        rough, metal, surface, flags, n = struct.unpack_from("<ffBBI", raw, at)
        at += 14
        end = at + n * VERTEX_STRIDE
        if (name not in _ALL_MATERIALS or name in library or n % 3 or not 0 < n <= 100_000
                or end > len(raw) or not (0 <= rough <= 1 and 0 <= metal <= 1)
                or (surface, flags) != _ALL_MATERIALS[name][2:]):
            raise ValueError(f"invalid mesh {name}")
        vertices = list(struct.iter_unpack("<8fI", raw[at:end]))
        if name in _OPTIONAL and any((min(p[i] for p in vertices), max(p[i] for p in vertices)) != (0, 1)
                                     for i in range(3)):
            raise ValueError(f"owner mesh must span its unit box: {name}")
        for p in vertices:
            if (not all(abs(x) <= 2 for x in p[:6]) or not all(abs(x) <= 32 for x in p[6:8])
                    or abs(math.hypot(*p[3:6]) - 1) > .001):
                raise ValueError(f"invalid vertex in {name}")
        for i in range(0, n, 3):
            a, b, c = vertices[i:i+3]
            u, v = [[p[j] - a[j] for j in range(3)] for p in (b, c)]
            cross = [u[j-2]*v[j-1] - v[j-2]*u[j-1] for j in range(3)]
            det = (b[6]-a[6])*(c[7]-a[7]) - (c[6]-a[6])*(b[7]-a[7])
            if math.hypot(*cross) < 1e-10 or abs(det) < 1e-8:
                raise ValueError(f"degenerate face or UV in {name} triangle {i//3}")
            if not flags & 1 and any(sum(x*y for x, y in zip(cross, p[3:6])) <= 0
                                     for p in (a, b, c)):
                raise ValueError(f"normal/winding in {name}")
        library[name] = vertices
        at = end
    core = library.keys() - _OPTIONAL.keys()
    if core not in (MATERIALS.keys(), MATERIALS.keys() - {"pine_stump"}):
        raise ValueError("incomplete WKM3 library")
    return library


def verify(folder):
    """Validate the staged WKM3 kit without changing the standalone WKM2 reader."""
    manifest = json.loads((folder / "manifest.json").read_bytes())
    if (manifest["schema"], manifest["world_mm"], manifest["vertex_stride"],
            manifest["tile_size"]) != ("world-kit/1", 100, 36, 128):
        raise ValueError("world kit ABI")
    for name in ("mesh.bin", "owners.bin", "scene.ron", "world.json", "tiles/index.json",
                 "inspection.html"):
        data = (folder / name).read_bytes()
        if len(data) != manifest["bytes"][name] or sha256(data).hexdigest() != manifest["sha256"][name]:
            raise ValueError(f"{name} checksum")
    shapes = read_meshes((folder / "mesh.bin").read_bytes())
    owners = json.loads((folder / "owners.bin").read_bytes())
    spec = json.loads((folder / "world.json").read_bytes())
    physical, ground = legacy._parse_scene_blocks_and_ground((folder / "scene.ron").read_text("utf8"))
    if not physical or owners["blocks"] != physical or ground != owners["ground"] or ground != manifest["ground"]:
        raise ValueError("owner layout differs from scene")
    required = [(i, k) for k, ids in spec["owners"].items() for i in ids]
    if not required or sorted(required) != [(i, k) for i, k in enumerate(owners["kinds"]) if k]:
        raise ValueError("owner assignment differs from recipe")
    tiles = {}
    for i, (block, kind) in enumerate(zip(physical, owners["kinds"], strict=True)):
        if any(block[j] >= block[j+3] for j in range(3)) or (
                kind and (kind not in shapes or not allowed_owner(kind, block[6]))):
            raise ValueError("invalid owner")
        for x in range(block[0] // 128, math.ceil(block[3] / 128)):
            for z in range(block[2] // 128, math.ceil(block[5] / 128)):
                tiles.setdefault(f"{x},{z}", []).append(i)
    if tiles != json.loads((folder / "tiles/index.json").read_bytes()):
        raise ValueError("tile ownership order")


def compile_kit(spec, scene, jobs):
    if spec["schema"] != "world-kit/1" or spec["world_mm"] != 100:
        raise ValueError("expected world-kit/1 at 100 mm")
    physical = blocks(scene)
    if sha256(json.dumps(physical).encode()).hexdigest() != spec["blocks_sha256"]:
        raise ValueError("map geometry changed, review owners")
    assigned = {}
    for kind, ids in spec["owners"].items():
        if kind not in _ALL_MATERIALS or kind in NON_OWNER_MODULES:
            raise ValueError(f"invalid module {kind!r}")
        for i in ids:
            if type(i) is not int or not 0 <= i < len(physical) or i in assigned:
                raise ValueError("invalid owner")
            if not allowed_owner(kind, physical[i][6]):
                raise ValueError(f"invalid owner material {physical[i][6]} for {kind}")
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
    used = set(assigned.values())
    modules = [*MATERIALS, *(name for name in _OPTIONAL if name in used)]
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        geometry = b"WKM3" + b"".join(pool.map(mesh, modules))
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
    write_kit(spec, source.read_bytes(), output, jobs, check)


def write_kit(spec, scene, output, jobs=1, check=False):
    """Encode supplied scene bytes. Also used before an atomic Studio publish."""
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
            publish(output / name, (stage / name).read_bytes())
    count = len(MATERIALS) + len(_OPTIONAL.keys() & set(json.loads(parts["owners.bin"])["kinds"]))
    print(f"{spec['map']}  {len(blocks(scene))} blocks  {count} meshes  {hashes['mesh.bin']}")


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recipe", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--jobs", choices=(1, 2), type=int, default=1)
    args = parser.parse_args(argv)
    build(args.recipe, args.out, args.jobs, args.verify)
