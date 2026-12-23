"""Bake editable dry and rainy alternatives from the same playable ground.

No camera coordinates or hand-coded planting zones. The two masks are
ordinary world_build inputs, and the final data uses the native reader.
"""
import argparse
from io import BytesIO
import json
from pathlib import Path

import numpy as np
from PIL import Image

if __package__:
    from . import world_build as wb, world_survey as ws
    from .world_files import finish
else:
    import world_build as wb
    import world_survey as ws
    from world_files import finish

SEASONS = ("dry", "spring")


def smooth(lo, hi, x):
    x = ws.clip((x-lo)/(hi-lo))
    return x*x*(3.-2.*x)


def growth(terrain, layers, season):
    """Change only visual growth, leaving simulated water and soil intact."""
    if season not in SEASONS:
        raise ValueError(f"Unknown season {season}")
    keys = {"normal_x", "normal_z", "grass", "moisture", "bedrock", "verge",
            "scree", "apron", "drainage", "forest_litter", "leeward", "water_margin", "cavity"}
    fields = {key: layers[i, :, :, j].astype("f")/255.
              for i, group in enumerate(ws.LAYERS) for j, key in enumerate(group) if key in keys}
    ground = fields["grass"]
    moist = fields["moisture"]
    rock = fields["bedrock"]
    slope = np.hypot(fields["normal_x"]*2.-1., fields["normal_z"]*2.-1.)
    dry = terrain.water == 0
    open_soil = ((terrain.mat == 7) | (terrain.mat == 0)) & dry
    # Leave existing road edges, stone and apron alone.
    soil = (open_soil*smooth(.48,.73,fields["verge"])*
            (1.-smooth(.18,.61,rock))*(1.-smooth(.2,.8,slope))*
            (1.-smooth(.15,.80,fields["scree"]))*(fields["apron"]==0))
    # Reuse the survey's downhill router. Bare stone and bare soil deliver
    # more to their downslope neighbours than vegetated slopes do.
    supply = dry * (.28+.66*rock+.38*(1.-ground))
    delivered = ws.scree_deposition(terrain.height, supply, steps=8)
    foot = smooth(.02,.85,ws.blur(np.maximum(delivered-supply,0.),.82))
    if season == "dry":
        # Drier open flats, persistent greens in pockets below converging flows.
        refuges = ws.clip(.51*foot+.46*fields["drainage"]+.39*fields["forest_litter"]
                          +.28*fields["leeward"]+.67*fields["water_margin"])
        moisture = ws.clip(moist + soil*((refuges-.56)*.58+.13*foot)*(.70+.30*ground))
    else:
        moisture = ws.clip(moist + soil*(.12+.32*foot+.09*fields["leeward"])*(.40+.60*ground))
    # Colonies spread best in moist, low-lying patches. Root competition
    # within the wider neighbourhood keeps neighbouring dry flats open.
    vitality = (.50*moisture+.30*fields["leeward"]+.14*fields["cavity"]+.18*foot)
    if season == "dry":
        vitality += .16*(refuges-.6) - .064
    seed = ground * soil
    cover = seed
    for _ in range(4):
        neighbours = ws.blur(cover,.90)
        competition = ws.blur(cover,3.8)
        gain = smooth(.28,.92,vitality + .79*neighbours + .35*seed - .50*competition)
        cover = np.maximum(.3*seed,soil * (.12+.88*gain))
    # Leave some perennial cover in open areas. No changes outside soil.
    meadow = ground + soil*(.92*cover+.08*ground-ground)
    return dict(grass=ws.clip(meadow), moisture=moisture)

def masks(terrain, layers, season):
    """Emit 8-bit values and a binary alpha covering only modified samples."""
    masks, stats = {}, {}
    alternatives = growth(terrain, layers, season)
    for name, patch in alternatives.items():
        if patch.shape != terrain.height.shape or not np.isfinite(patch).all():
            raise ValueError(f"Invalid {name} field")
        src = layers[2, :, :, ws.LAYERS[2].index(name)]
        dst = np.rint(patch*255).astype("u1")
        affected = src != dst
        alpha = affected.astype("u1") * 255
        data = BytesIO()
        Image.fromarray(np.stack([dst, alpha], -1)).save(data, format="PNG")
        masks[name] = data.getvalue()
        stats[name] = dict(changed=int(affected.sum()), png=wb.digest(masks[name]))
    return masks, stats


def build(scene, out, season, *, sampler=None, verify=False):
    scene, out = scene.resolve(strict=True), out.resolve()
    exe = ws.sampler(sampler)
    terrain = ws.sample(scene, exe)
    recipe = wb.select_recipe(scene, terrain, "auto", exe)
    layers = ws.compile_layers(terrain, suns=recipe["suns"], recipe=recipe["recipe"])
    baseline = ws.encode(terrain, layers, recipe["suns"], recipe["apron"])
    images, changes = masks(terrain, layers, season)
    report = dict(season=season, generator=wb.digest(Path(__file__).read_bytes()),
                  base=wb.digest(baseline), scene=wb.digest(scene.read_bytes()), fields=changes)
    paint = out / "generated"
    record = out / "season.json"
    products = [(paint/f"{name}.png", raw) for name, raw in images.items()]
    if not verify:
        prior_record = json.loads(record.read_bytes()) if record.is_file() else {}
        occupied = (out / wb.RECORD).exists() or (out / wb.PACK).exists()
        if (occupied or prior_record) and (prior_record.get("season") != season
                or prior_record.get("scene") != report["scene"]):
            raise ValueError("Choose a separate output directory for each scene and season")
        paint.mkdir(parents=True, exist_ok=True)
        # A generated layer may have been opened and painted by hand.
        # Require a fresh output directory instead of discarding those strokes.
        prior = prior_record.get("fields", {})
        for file, raw in products:
            if file.exists() and wb.digest(file.read_bytes()) not in (
                    wb.digest(raw), prior.get(file.stem, {}).get("png")):
                raise ValueError(f"{file} contains local changes. Keep this output and use a new --out")
    extras = {p.name for p in paint.iterdir() if p.suffix.lower() == ".png"} - {p.name for p, _ in products}
    if extras:
        raise ValueError("Unexpected masks in generated output: " + ", ".join(sorted(extras)))
    finish(products + [(record, (json.dumps(report, indent=2)+"\n").encode())], verify=verify)
    wb.compile_map(scene, out, exe=exe, paint=paint, verify=verify)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--season", choices=SEASONS, required=True)
    parser.add_argument("--sampler", type=Path)
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    build(args.scene, args.out, args.season, sampler=args.sampler, verify=args.verify)
