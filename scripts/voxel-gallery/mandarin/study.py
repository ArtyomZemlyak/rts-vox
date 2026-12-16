"""Build the three single-unit scenes and the side-by-side range."""

import argparse
import json
import os
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import asset_studio_image_sections as sections
import asset_studio_locked as locked
from agent import SIZE, chassis, interior
from asset_studio_image_unit import raster

studio = runpy.run_path(str(ROOT / "scripts/asset-studio.py"))
OUT = ROOT / "out/three"
DATA = ROOT / "data/asset-studio/mandarin"
EXE = ".exe" if os.name == "nt" else ""
CHECK = (
    Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    / "sim-test"
    / ("asset-studio-check" + EXE)
)


def body(volume, fuel, micro, cuts):
    fmt = studio["ron_tuple"]
    ink = f',micro:"{micro}"' if micro else ""
    return (
        f'(size:{fmt(SIZE)},core_size:2,voxels:Some("{volume.hex()}"){ink},'
        f'cuts:"{cuts}",fuel:Some({fmt(fuel)}),mobility:Some(Wheels))'
    )


def range_scene(dest, models):
    scene = studio["compile_scene"]({"version": 1})
    for flag in ("battle", "endless_battle", "idle_enemies"):
        scene = scene.replace(f"    {flag}: false,", f"    {flag}: true,")
    xy = [(256, 256)] if len(models) == 1 else [(256, 256), (192, 192), (320, 320)]
    units = [f"(kind:Tank, at:({x},80,{z}), allied:true)" for x, z in xy]
    rows = [f"{i}: {model}" for i, model in enumerate(models)]
    block = studio["unit_fields"](units, rows, [0] * len(rows))
    start = scene.index("units: [")
    end = scene.index("blocks:", start)
    studio["publish"](dest, scene[:start] + block + "\n    " + scene[end:], CHECK)


def locked_pair():
    base, planes = chassis()
    nx, ny, _nz = SIZE

    def index(p):
        x, y, z = p
        return x + nx * (y + ny * z)

    skin = locked.skin_of(SIZE, base)
    locked_cells = {p for p in base if skin[index(p)]}
    packed = "".join(
        f"{i:05x}{c}" for i, c in sorted((index(p), v) for p, v in planes.items())
    )
    artist = interior(base, locked_cells)
    original, fuel = raster.encode_body(SIZE, set(base), base, 2, True)
    mask = bytearray(locked.occupancy(SIZE, artist))
    for i, c in enumerate(original):
        if c and (c & 15) != raster.ARMOUR:
            mask[i] = 1
    removed = bytearray(c != 0 and not mask[i] for i, c in enumerate(original))
    _, connected = sections._restore_connectivity(*SIZE, mask, removed)
    assert connected == 1
    a = bytearray(original)
    for p in base:
        i = index(p)
        a[i] = (artist.get(p, base[p]) << 4 | (a[i] & 15)) if mask[i] else 0
    range_scene(OUT / "a/scene.ron", [body(a, fuel, "", packed)])
    hybrid, anchor, ink, stats = locked.transfer(
        SIZE,
        set(base),
        packed,
        DATA / "wrap.jpg",
        DATA / "wrap-cuts.jpg",
        studio["read_body_rgb"],
    )
    assert anchor == fuel
    for v in (a, hybrid):
        assert len(sections._label_components(*SIZE, v)[1]) == 1
        assert (
            sections._exterior_shell_mask(
                *SIZE, v, sections._exterior_air_mask(*SIZE, v)
            )
            == skin
        )
        assert all(
            (c & 15) == (v[i] & 15)
            for i, c in enumerate(original)
            if c and (c & 15) != raster.ARMOUR
        )
        assert all(not c or original[i] for i, c in enumerate(v))
    range_scene(OUT / "c/scene.ron", [body(hybrid, anchor, ink, packed)])
    stats.update(
        surface=sum(skin),
        locked_cuts=len(planes),
        original=len(base),
        agent_voids=len(base) - sum(map(bool, a)),
        hybrid_voids=len(base) - sum(map(bool, hybrid)),
    )
    (OUT / "locked.json").write_text(json.dumps(stats, indent=2), encoding="utf-8")
    print(stats)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pair", action="store_true")
    parser.add_argument("--check-motion", action="store_true")
    args = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    locked_pair()
    if args.pair:
        return
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        generated = Path(tmp) / "b"
        subprocess.run(
            [
                sys.executable,
                ROOT / "scripts/asset-studio.py",
                "image-unit",
                DATA / "auto.jpg",
                "--max-edge",
                "60",
                "--mobility",
                "Wheels",
                "--require-complete",
                "--out",
                generated,
                "--checker",
                CHECK,
            ],
            check=True,
        )
        shutil.copytree(generated, OUT / "b", dirs_exist_ok=True)
    models = []
    for key in "abc":
        scene = OUT / key / "scene.ron"
        model = re.search(r"0: (\(size:.*\))", scene.read_text(encoding="utf-8"))[1]
        models.append(model)
        if args.check_motion:
            for task in ("drive", "break"):
                probe = CHECK.parent / "examples" / ("studio-destruction" + EXE)
                extra = ["--drive"] if task == "drive" else []
                with tempfile.TemporaryDirectory(dir=OUT) as tmp:
                    shots = Path(tmp) / "snapshots"
                    subprocess.run([probe, scene, shots, *extra], check=True)
                    shutil.copytree(shots, OUT / f"{key}-{task}", dirs_exist_ok=True)
    range_scene(OUT / "all.ron", [models[1], models[0], models[2]])


if __name__ == "__main__":
    main()
