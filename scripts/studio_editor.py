"""Build the offline Voxel Studio layout editor from the actual model library."""

import argparse
import base64
from html import escape
import json
from pathlib import Path
import sys
from urllib.parse import quote

if __package__:
    from . import studio_conifers as trees, studio_library as library
else:
    import studio_conifers as trees
    import studio_library as library


UI = Path(__file__).with_suffix("")
EXAMPLES = tuple(library.LAYOUT_EXAMPLES)


def resource_list():
    """Summarize existing bake reports without loading any model or texture."""
    items = library.resources()
    root = library.ROOT
    manifests = {}
    for item in items:
        family, key = item["family"], item["id"]
        if item["missing"]:
            continue
        source = root / item["files"][0]
        if family == "rail":
            if source not in manifests:
                manifests[source] = json.loads(source.read_text(encoding="utf-8"))
            stats = manifests[source][key + ".rsh"]
            item["triangles"] = stats.get("triangles")
        elif family == "foundry":
            path = source.with_name("stats.json")
            if path.exists():
                stats = json.loads(path.read_text(encoding="utf-8"))
                for field in ("title", "callsign", "mm", "dims", "envelope_m"):
                    if field in stats:
                        item[field] = stats[field]
                item["triangles"] = stats.get("intact_tris")
        elif family == "world":
            kit = json.loads(source.read_text(encoding="utf-8-sig"))
            item["owners"] = {k: len(v) for k, v in kit["owners"].items()}
    return items


def expanded_grove():
    """Freeze the seeded scatter result once to make each instance editable."""
    raw = library.example_plan("grove")
    _, _, report = library.compile_plan(raw)
    terrain = raw["terrain"]
    cells = [[terrain["legend"][s] for s in row] for row in terrain["rows"]]
    placements = []
    for item in report["placements"]:
        p = {k: item[k] for k in ("id", "variant", "scale", "yaw")}
        x, _, z = item["at"]
        p["at"] = [x, z]
        if "allied" in item:
            p["allied"] = item["allied"]
        placements.append(p)
    plan = {"schema": raw["schema"], "terrain": {"cell": terrain["cell"], "cells": cells},
            "placements": placements, "seed": raw["seed"], "reserved": raw["reserved"],
            "focus": raw["focus"]}
    _, _, fixed = library.compile_plan(plan)
    if report["scene_sha256"] != fixed["scene_sha256"]:
        raise ValueError("manual placements must reproduce the generated grove")
    return plan


def shape_library():
    """WKM3 primitives in the same local coordinates as the game."""
    if __package__:
        from .world_recipes import crags, fabrication, littoral, nature, structures
    else:
        from world_recipes import crags, fabrication, littoral, nature, structures

    def flat(vertices):
        return [[*(round(v, 5) for v in point[:8]), point[8]] for point in vertices]

    result = {key: flat(crags.vertices(key)) for key in crags.NAMES if key.endswith("_q0")}
    for pack in (littoral, structures, fabrication):
        for key in pack.NAMES:
            if key.endswith("_q0"):
                if key in result:
                    raise ValueError(f"duplicate owner {key}")
                result[key] = flat(pack.vertices(key))
    result["pine"] = flat(nature.pine(1))
    result["pine_trunk"] = flat(nature.pine_trunk())
    # Single models get real branch wood, populated layouts get the same
    # mid-distance forms as the renderer, sharing the light central bole.
    for name in trees.PROFILES.values():
        for key in (name, name + "_mid", name + "_limbs"):
            result[key] = flat(trees.vertices(key))
    return result


def _relief(props, row, level, side, finish):
    """BC5 XY and ORM from the same WPK mip as colour. Reuse the top RGBA."""
    import numpy as np

    maps = []
    while side >= 8:
        xy = props.decode_level(row[1], level)
        orm = props.decode_level(row[2], level)
        if xy.shape != (side, side, 2) or orm.shape != (side, side, 4):
            raise ValueError("unexpected WPK3 normal or ORM format")
        channels = [xy, orm[..., :3]]
        if maps:
            rgba = props.decode_level(row[0], level)
            if rgba.shape != (side, side, 4):
                raise ValueError("unexpected WPK3 colour format")
            channels.append(rgba[..., :3])
        packed = np.concatenate(channels, axis=2)
        if packed.dtype != np.uint8:
            raise ValueError("expected 8-bit WPK3 channels")
        maps.append(base64.b64encode(packed.tobytes()).decode("ascii"))
        side >>= 1
        level += 1
    return {"finish": finish, "maps": maps}


def read_surfaces(path):
    """Keep the original colour mips for terrain, architecture and cards."""
    if __package__:
        from . import world_kit, world_props_pack as props
    else:
        import world_kit
        import world_props_pack as props
    records = props.unpack(path.read_bytes())
    surfaces = {}
    for tag, index in (("pine", 6), ("stone", 7), ("bark", 5),
                       ("concrete", 12), ("metal", 3), ("sand", 0), ("windows", 8)):
        side = props.profile(index)[0]
        level = max(0, (side // 128).bit_length() - 1)
        rgba = props.decode_level(records[index][0], level)
        if rgba.shape != (side >> level, side >> level, 4):
            raise ValueError(f"unexpected format for {tag}")
        surfaces[tag] = {"side": side >> level,
                         "rgba": base64.b64encode(rgba.tobytes()).decode("ascii")}
        # Keep the very same owner factors used to serialize WKM3. One atlas
        # can serve several families, only the listed opaque meshes opt in.
        finish = {key: [rough, metal]
                  for key, (rough, metal, surface, flags) in world_kit._ALL_MATERIALS.items()
                  if key.startswith(("shore_", "crag_")) and key.endswith("_q0")
                  and surface == index and not flags}
        if finish:
            surfaces[tag]["detail"] = _relief(props, records[index], level, side >> level, finish)
    return surfaces


def catalogue():
    """One geometry per model/variant/scale. Quarter turns preserve integer edges."""
    entries = []
    seen = set()
    for meta in library.catalog():
        name = meta["id"]
        if name in seen:
            raise ValueError(f"duplicate catalog id {name!r}")
        seen.add(name)
        models = []
        for variant in meta["variants"]:
            for scale in meta["scales"]:
                model = library.model(name, variant=variant, scale=scale, yaw=0)
                for part in model["parts"]:
                    if part["material"] not in library.PALETTE:
                        raise ValueError(f"unknown material on {name}")
                models.append({
                    "variant": variant,
                    "scale": scale,
                    "size": model["size"],
                    "step": model["step"],
                    "boxes": [[*p["min"], *p["max"], p["material"], p.get("owner")] for p in model["parts"]],
                })
        if not models:
            raise ValueError(f"no variants for {name}")
        entries.append({**meta, "models": models})
    return {
        "palette": library.PALETTE,
        "geometry": shape_library(),
        "conifers": trees.PROFILES,
        "items": entries,
        "resources": resource_list(),
        "groveRecipe": library.example_plan("grove"),
        "scenes": {**{k: library.example_plan(k) for k in EXAMPLES}, "grove": expanded_grove()},
    }


def paired_page(out, world):
    """The map opens Voxel-Studio.html beside itself. Check that edge too."""
    if out.name != "Voxel-Studio.html":
        raise ValueError("--world-page requires --out ending in Voxel-Studio.html")
    if world.suffix.lower() != ".html" or not world.is_file():
        raise ValueError("--world-page must name an existing HTML map editor")
    if world.parent.resolve() != out.parent.resolve() or world.is_symlink() or out.is_symlink():
        raise ValueError("--world-page and --out must be regular files in the same directory")
    if out.exists() and out.samefile(world):
        raise ValueError("--world-page cannot be the model editor output")
    # A gallery or the unpacked shell is not an exported world editor.
    # Bound the read to the header, before the large JSON payload.
    with world.open("rb") as stream:
        header = stream.read(96 * 1024).split(b'<script id="project" type="application/json">', 1)
    if len(header) != 2 or b'<a id="models"' not in header[0] or b'<canvas id="world"' not in header[0]:
        raise ValueError("--world-page must be a Studio World editor export")
    return world.name


def document(data, *, world_name=None):
    """All content is local. JSON is data, including a title containing </script>."""
    def read(filename):
        return (UI / filename).read_text(encoding="utf-8")

    payload = json.dumps(data, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    js = "\n".join(read(f"{src}.js") for src in ("layout", "recipes", "body_preview", "earth", "viewport", "panel"))
    before, navigation, after = read("index.html").split("<!--WORLD_LINK-->")
    if world_name is None:
        navigation = ""
    else:
        navigation = navigation.replace("WORLD_HREF", "./" + quote(world_name, safe=""))
    examples = "\n".join(f'<option value="{key}">{escape(title)}</option>'
                         for key, title in library.LAYOUT_EXAMPLES.items())
    return ((before + navigation + after)
            .replace("<!--LAYOUT_EXAMPLES-->", examples)
            .replace("/*STYLE*/", read("studio.css"))
            .replace("/*APP*/", js)
            .replace("/*ITEMS*/", payload.replace("<", r"\u003c")))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=Path("out/Voxel-Studio.html"),
                        help="Standalone .html file, default out/Voxel-Studio.html")
    parser.add_argument("--world-page", type=Path,
                        help="Existing Studio World HTML next to the Voxel-Studio.html output")
    parser.add_argument("--previews", action="store_true",
                        help="Add offline renders from GLB and RSH1 (asset-tools Python)")
    parser.add_argument("--surfaces", type=Path, help="Optional WPK3 surfaces for terrain, trees and built structures")
    parser.add_argument("--cache-dir", type=Path, help="On-disk preview cache")
    parser.add_argument("--body-dir", type=Path, help="Studio hull releases plus the four Foundry bodies")
    parser.add_argument("--stock-bodies", action="store_true", help="Embed interactive Foundry bodies")
    args = parser.parse_args(argv)
    if args.out.suffix.lower() != ".html":
        parser.error("--out must end in .html")
    try:
        world_name = paired_page(args.out, args.world_page) if args.world_page else None
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
    data = catalogue()
    if args.body_dir or args.stock_bodies:
        if __package__:
            from . import studio_body_preview as bodies
        else:
            import studio_body_preview as bodies
        bodies.attach(data, library.ROOT, args.body_dir)
    if args.previews:
        if __package__:
            from . import studio_previews as previews
        else:
            import studio_previews as previews
        previews.attach_previews(data["resources"], root=library.ROOT,
                                 cache_dir=args.cache_dir or args.out.parent / "studio-previews")
    if args.surfaces:
        data["surfaces"] = read_surfaces(args.surfaces)
    page = document(data, world_name=world_name)
    args.out.parent.mkdir(exist_ok=True, parents=True)
    args.out.write_text(page, encoding="utf-8")
    print(f'{len(data["items"])} models, {len(data["scenes"])} layouts: {args.out}')
    return 0


if __name__ == "__main__":
    sys.exit(main())
