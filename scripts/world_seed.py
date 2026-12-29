"""Generate a playable physical variant and its matching world survey.

python -B scripts/world_seed.py --seed 431 --biome granite --out out/delta
python -B scripts/world_seed.py --seed 431 --biome granite --out out/delta --verify
"""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import numpy as np

if __package__:
    from . import (
        proving_ground as pg,
        range_survey as local,
        world_build,
        world_terraces as terraces,
    )
    from .world_recipes import habitat
else:
    import proving_ground as pg
    import range_survey as local
    import world_build
    import world_terraces as terraces
    from world_recipes import habitat


def presets():
    return {b.name: b for b in habitat.library()[1]}


def derive(seed, name):
    options = presets()
    if name not in options:
        raise ValueError(f"Unknown biome {name}")
    src = pg.MAP.read_bytes()
    body, fields, stats = terraces.generate(src, seed, options[name])
    pg.kit.check_bindings(body, pg.BINDINGS.read_bytes())
    stats.update(parent=sha256(src).hexdigest(), scene=sha256(body).hexdigest())
    return body, fields, stats


def recipe(scene):
    """Restore a registered recipe only for the precise regenerated simulation."""
    data = scene.read_bytes()
    line = data.partition(b"\n")[0]
    match = re.fullmatch(terraces.HEADER + rb"([a-zA-Z]+) (\d{1,10})", line)
    if not match:
        raise ValueError("Bad world seed header")
    name = match[1].decode("ascii")
    biome = presets().get(name)
    if biome is None:
        raise ValueError(f"Unknown landscape {name}")
    original, fields, _ = derive(int(match[2]), name)
    if original != data:
        raise ValueError(
            "Seeded world differs from the recipe. Regenerate it or build a generic survey."
        )
    shared = local.recipe()
    weight = fields["weight"]
    # The authoring mask writes only to ground touched by the seeded
    # relief. Keep the existing erosion and service roads below it.
    # Invert graded_terrain and use its digest to validate the original
    # weathering atlas without rebuilding 390,625 height samples.
    packed = terraces.from_map(pg.MAP.read_bytes()).astype(np.int32)
    delta = np.frombuffer(pg.erosion_payload(), count=packed.size, dtype=np.int8, offset=32)
    source = (packed.ravel() - 16 * delta.astype(np.int32)).astype(">u2").tobytes()
    _, masks = pg.erosion_for(source)
    wear, deposit = (
        np.frombuffer(masks, "u1").reshape(local.N, local.N, 2).astype("f").transpose(2, 0, 1)
        / 255.0
    )
    wear = wear * (1.0 - weight) + weight * np.maximum(fields["bare"], fields["wash"])
    deposit = deposit * (1.0 - weight) + weight * fields["bank"]

    def generated_fields(terrain, x, z, verge):
        result = local.art_fields(terrain, x, z, verge, scene=data, drainage_masks=(wear, deposit))
        base = result["finish_grassland"]

        def finish(*masks):
            turf, rock, wet, lee = base(*masks)
            cover = weight * (terrain.water == 0)
            stony = cover * fields["exposure"] * fields["bare"]
            turf *= 1.0 + cover * (biome.soil - 0.6) * 0.58 - stony * 0.28
            exposed = np.maximum(rock, stony * biome.exposure)
            moisture = wet + cover * (fields["wash"] * 0.34 + (biome.wash - 0.35) * 0.13)
            return np.clip(turf, 0.0, 1.0), exposed, np.clip(moisture, 0.0, 1.0), lee

        result.update(
            finish_grassland=finish, wash=np.maximum(result["wash"], weight * fields["wash"])
        )
        return result

    shared.update(
        recipe=generated_fields,
        inputs=(
            *shared["inputs"],
            Path(__file__),
            Path(terraces.__file__),
            Path(habitat.__file__),
            habitat.LIBRARY,
            pg.MAP,
        ),
    )
    return shared


def build(out, seed, biome, *, verify=False, sampler=None):
    root = out.resolve()
    scene = root / "world.ron"
    proof = root / "seed.json"
    body, _, stats = derive(seed, biome)
    report = (json.dumps(stats, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode()
    if verify:
        if scene.read_bytes() != body or proof.read_bytes() != report:
            raise ValueError("Physical variant has changed")
    else:
        # Each output is a separate playable copy. Do not clobber a map,
        # another seed, or an artist's edits. A failed bake can be resumed.
        root.mkdir(parents=True, exist_ok=True)
        if any(root.iterdir()) and not (
            scene.is_file()
            and scene.read_bytes() == body
            and proof.is_file()
            and proof.read_bytes() == report
        ):
            raise FileExistsError(f"{root}: use a new output folder")
        if not scene.exists():
            with scene.open("xb") as f:
                f.write(body)
            with proof.open("xb") as f:
                f.write(report)
    world_build.compile_map(scene, root / "surface", exe=sampler, verify=verify, mode="seed")
    print(f"Map {scene} · {biome} {seed} · {stats['changed_samples']} new heights")
    print(
        f'--scene "{scene}" --ground-survey "{root / "surface" / world_build.PACK}" '
        "--zone 1 --drive --skip-menu --fps-limit 60 "
        "--compute-workers 1 --physics-workers 1 --nav-workers 1"
    )
    return stats


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", type=int, required=True)
    parser.add_argument("--biome", choices=tuple(presets()), default="granite")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--sampler", type=Path)
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    build(args.out, args.seed, args.biome, verify=args.verify, sampler=args.sampler)


if __name__ == "__main__":
    main()
