"""Opt-in CPU integration check with the real Foundry tools and WKM3 compiler.

python -B scripts/check_studio_world_roundtrip.py --out out/roundtrip-new
"""
import argparse
import json
from pathlib import Path
import subprocess

if __package__:
    from . import studio_world_cli as studio
else:
    import studio_world_cli as studio


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--checker", type=Path)
    parser.add_argument("--sampler", type=Path)
    args = parser.parse_args()
    checker = studio.native("asset-studio-check", args.checker)
    sampler = studio.native("landscape-sample", args.sampler)
    parent = studio.output_path(args.out)
    parent.mkdir(parents=True)
    plain = parent / "plain.ron"
    first, second = parent / "first", parent / "second"
    studio.run(checker, "--blank", 512, plain)
    _, layers = studio.source(plain, checker)
    plan = studio.maps.wrap(layers[0], [
        dict(kind="grass", points=[[120, 120]], radius=64, strength=72,
             delta=7, level=80, material=0),
        dict(kind="raise", points=[[120, 360]], radius=64, strength=90,
             delta=6, level=80, material=0),
        dict(kind="place", model="field_pine_47", x=360, z=360, yaw=0, scale=1),
    ])
    path = parent / "original.json"
    studio.write(path, studio.encoded(plan))
    tools = ["--checker", str(checker), "--sampler", str(sampler)]
    studio.main(["build", str(path), "--scene", str(plain), "--out", str(first), *tools])
    raw, reopened = studio.source(first / "scene.ron", checker)
    if raw != plain.read_bytes() or reopened[0]["commands"] != plan["commands"] or reopened[1]:
        raise ValueError("Reopening did not restore exactly one editable history over the blank base")
    studio.main(["build", "--scene", str(first / "scene.ron"), "--out", str(second), *tools])
    old = studio.verify(first, checker, sampler)
    new = studio.verify(second, checker, sampler)
    for key in ("state", "source", "survey", "owners", "blocks", "layers", "commands"):
        if old[key] != new[key]:
            raise ValueError("Rebuild changed " + key)
    for name in ("source/base.ron", "source/kit.json", "scene.ron", "kit.json", "plan.json",
                 "kit/mesh.bin", "kit/owners.bin", "paint/grass.png", "paint/forest_litter.png",
                 "surface/survey.bin"):
        if old["files"][name] != new["files"][name]:
            raise ValueError("Rebuild changed " + name)
    for package in (first, second):
        binding = json.loads((package / "surface/build.json").read_bytes())
        if set(binding["outputs"]) != {"manifest.json", "survey.bin"}:
            raise ValueError("Portable survey references non-shipped files")
    if old != new:
        raise ValueError("Rebuild changed portable world manifest")
    if new["blocks"] != 4 or new["owners"] != 4:
        raise ValueError("Expected one physical pine with one stem and three crown tiers")
    owners = json.loads((second / "kit/owners.bin").read_bytes())
    if owners["kinds"] != ["pine"] * 4:
        raise ValueError("Missing pine mesh bindings")
    print("Roundtrip OK", new["state"], new["survey"])
    print(subprocess.list2cmdline(["target/release/blast.exe", *studio.args_for(second)]))


if __name__ == "__main__":
    main()
