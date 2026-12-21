"""Compile an existing RON map and explicit owner assignments into world-kit/1."""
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
from world_kit_readback import verify


ROOT = Path(__file__).resolve().parents[1]
MATERIALS = {
    # roughness, metallic, diffuse transmission
    "wall": (.85, 0, 0), "hangar": (.53, .42, 0), "masonry": (.91, 0, 0),
    "roof": (.78, .04, 0), "zinc": (.48, .55, 0), "deck": (.68, .21, 0),
    "pier": (.85, 0, 0), "rail": (.49, .45, 0), "frame": (.39, .48, 0),
    "pine": (.84, 0, .17), "pine_mid": (.84, 0, .17), "pine_far": (.84, 0, .17),
    "shrub": (.87, 0, .14), "grass": (.94, 0, .19), "boulder": (.92, 0, 0),
}


def blocks(scene):
    source = re.sub(r"//[^\n]*", "", scene.decode("utf8"))
    body = re.search(r"\bblocks\s*:\s*\[([^]]*)\]", source)[1]
    matches = re.findall(r"\(min:\(([-\d,]+)\),max:\(([-\d,]+)\),material:(\d+),?\)",
                         re.sub(r"\s", "", body))
    if not matches or len(matches) != body.count("material"):
        raise ValueError("unsupported block syntax")
    return [list(map(int, (a+","+b+","+c).split(","))) for a, b, c in matches]


def mesh(name):
    if name.startswith("pine"):
        vertices = nature.pine(("pine", "pine_mid", "pine_far").index(name))
    elif name in ("shrub", "grass", "boulder"):
        vertices = getattr(nature, name)()
    else:
        vertices = architecture.module(name)
    return (struct.pack("<16s3fI", name.encode(), *MATERIALS[name], len(vertices)) +
            b"".join(struct.pack("<6fI", *v) for v in vertices))


def compile_kit(spec, scene, jobs):
    if spec["schema"] != "world-kit/1" or spec["world_mm"] != 100:
        raise ValueError("expected world-kit/1 at 100 mm")
    physical = blocks(scene)
    if sha256(json.dumps(physical).encode()).hexdigest() != spec["blocks_sha256"]:
        raise ValueError("map geometry changed, review owners")
    assigned = {}
    for kind, ids in spec["owners"].items():
        if kind not in MATERIALS or kind in ("shrub", "grass", "boulder", "pine_mid", "pine_far"):
            raise ValueError("invalid module")
        for i in ids:
            if type(i) is not int or not 0 <= i < len(physical) or i in assigned:
                raise ValueError("invalid owner")
            if physical[i][6] not in range(2, 6):
                raise ValueError("air opening or terrain cannot own a mesh")
            assigned[i] = kind
    if not assigned:
        raise ValueError("empty kit")
    ground = int(re.search(rb"ground_level:\s*(\d+)", scene)[1])
    owners = dict(schema=spec["schema"], ground=ground, blocks=physical,
                  kinds=[assigned.get(i, "") for i in range(len(physical))])
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        geometry = b"WKM1" + b"".join(pool.map(mesh, MATERIALS))
    # Keep an inspectable reverse index, including later air cuts in source order.
    tiles = {}
    rows = []
    for i, (x, y, z, u, v, w, mat) in enumerate(physical):
        for tx in range(x//128, (u-1)//128+1):
            for tz in range(z//128, (w-1)//128+1):
                tiles.setdefault(f"{tx},{tz}", []).append(i)
        name = assigned.get(i, "physical" if mat else "air cut")
        rows.append(f"<tr><td>{i}</td><td>{escape(name)}</td><td>{mat}</td>"
                    f"<td>{x}, {y}, {z}</td><td>{u}, {v}, {w}</td></tr>")
    report = ('<!doctype html><meta charset="utf-8"><title>World kit</title>'
              '<style>body{font:16px system-ui;margin:3em}td,th{padding:.3em 1em;text-align:left}'
              'tr:nth-child(even){background:#e8f0ea}</style>'
              f'<h1>{escape(spec["map"])}</h1><p>{len(assigned)} owners · {len(tiles)} tiles · 100 mm</p>'
              '<table><tr><th>Block</th><th>Module</th><th>Material</th><th>Min</th><th>Max (exclusive)</th></tr>'
              + ''.join(rows) + '</table>')
    return {"scene.ron": scene, "mesh.bin": geometry,
            "tiles/index.json": json.dumps(tiles, sort_keys=True).encode(),
            "inspection.html": report.encode(),
            "owners.bin": json.dumps(owners, separators=(",", ":")).encode(),
            "world.json": json.dumps(spec, indent=2).encode()}


def build(path, output, jobs, check):
    spec = json.loads(path.read_text("utf8"))
    source = (ROOT / spec["map"]).resolve()
    if not source.is_relative_to(ROOT) or source.suffix != ".ron":
        raise ValueError("expected a repository RON map")
    scene = source.read_bytes()
    parts = compile_kit(spec, scene, jobs)
    if check and parts != compile_kit(spec, scene, 3-jobs):
        raise ValueError("non-repeatable world kit")
    hashes = {name: sha256(data).hexdigest() for name, data in parts.items()}
    manifest = dict(schema="world-kit/1", sha256=hashes, world_mm=100, vertex_stride=28,
                    map=spec["map"], ground=json.loads(parts["owners.bin"])["ground"],
                    tile_size=128, lod=["pine", "pine_mid", "pine_far"],
                    bytes={name: len(data) for name, data in parts.items()})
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
