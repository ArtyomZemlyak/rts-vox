"""Rebuild the proving ground's render inputs offline from a pinned cache.

First fetch the requested inputs with scripts/range_sources.py CACHE. Then
run python -B scripts/range_assets.py CACHE [--only rocks foliage] [--verify].
The heightfield, owner bindings and survey are separate map compilation steps.
"""
import argparse
from pathlib import Path

if __package__:
    from . import range_sources, world_files
else:
    import range_sources
    import world_files

GROUPS = ("earth", "rocks", "foliage", "models", "sky")


def products(cache, groups):
    if "earth" in groups:
        if __package__:
            from . import range_materials
        else:
            import range_materials
        yield from range_materials.bake(cache).items()
    if "rocks" in groups:
        if __package__:
            from . import range_rocks
        else:
            import range_rocks
        yield from range_rocks.products(cache)
    if "foliage" in groups:
        if __package__:
            from . import range_foliage
        else:
            import range_foliage
        yield from range_foliage.products(cache)
    if "models" in groups:
        if __package__:
            from .world_recipes import range_industrial
        else:
            from world_recipes import range_industrial
        yield range_industrial.DEST, range_industrial.build()
    if "sky" in groups:
        if __package__:
            from . import range_sky
        else:
            import range_sky
        name = "kloofendal_38d_partly_cloudy_puresky"
        range_sources.verify(cache, [name])
        source, = range_sources.SOURCES[name]["files"]
        dest = Path(__file__).resolve().parents[1] / "data/asset-studio/world/range-sky.bin"
        yield dest, range_sky.bake(range_sky.hemisphere(cache / Path(source).name))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--only", choices=GROUPS, nargs="+", default=GROUPS)
    parser.add_argument("--verify", action="store_true", help="compare all outputs without writing")
    args = parser.parse_args()
    world_files.finish(products(args.cache, args.only), verify=args.verify)


if __name__ == "__main__":
    main()
