"""Reproduce the 2780 comparison from the saved ImageGen evidence."""

import argparse
import json
import os
import runpy
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from forms import DRIVE, PITCH, SIZES, build, internal

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import asset_studio_image_sections as sec
import asset_studio_image_unit as unit
import asset_studio_locked as locked
from asset_studio_image_unit import raster

studio = runpy.run_path(str(ROOT / "scripts/asset-studio.py"))
read = studio["read_body_rgb"]
out = ROOT / "out/era"
data = ROOT / "data/asset-studio/era"
EXE = ".exe" if os.name == "nt" else ""
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "sim-test"
CHECK = TARGET / ("asset-studio-check" + EXE)


def auto(name):
    key = name + ("-v2" if name in ["link", "atlas"] else "")
    path = data / (key + ".png")
    edge = 75 if name == "atlas" else max(SIZES[name])
    size = unit.read_sheet(path, read, max_edge=edge)[0]
    metrics = {}
    layers = data / (key + "-cuts.png")
    ink = []
    res = unit.compile_body(
        path,
        read,
        size,
        2,
        name != "spire",
        ink,
        [],
        metrics,
        depth=data / (key + "-depth.png"),
        profile="studio",
        layers=layers,
        voids=layers,
        fit_contours=True,
        max_edge=edge,
    )
    return size, res, metrics, ink


def author(name):
    size = SIZES[name]
    nx, ny, _ = size
    base, planes = build(name)
    skin = locked.skin_of(size, base)

    def ix(p):
        x, y, z = p
        return x + nx * (y + ny * z)

    protected = {p for p in base if skin[ix(p)]}
    packed = "".join(
        f"{i:05x}{c}" for i, c in sorted((ix(p), c) for p, c in planes.items())
    )
    artist = internal(name, base, protected)
    stock, fuel = raster.encode_body(size, set(base), base, 2, name != "spire")
    mask = bytearray(locked.occupancy(size, artist))
    for i, c in enumerate(stock):
        if c and (c & 15) != raster.ARMOUR:
            mask[i] = 1
    for p in planes:
        i = ix(p)
        mask[i] = mask[i - nx] = 1
    removed = bytearray(c != 0 and not mask[i] for i, c in enumerate(stock))
    _, conn = sec._restore_connectivity(*size, mask, removed)
    assert conn == 1
    a = bytearray(stock)
    for p in base:
        i = ix(p)
        a[i] = (artist.get(p, base[p]) << 4 | (a[i] & 15)) if mask[i] else 0
    return base, skin, packed, a, fuel


def paths(name):
    key = name + ("-v2" if name in ["link", "atlas"] else "")
    return data / (key + ".png"), data / (key + "-cuts.png")


def candidate(name, version):
    if version == "b":
        size, (volume, fuel), report, ink = auto(name)
        m = report["image_unit"]
        stats = {
            "voids": m["section"]["carved_voxels"] + m["voids"]["removed"],
            "iou": m["final_iou"],
            "depth": m["depth"]["removed"],
            "shapes": m["shapes"],
            "layers": m["layers"],
        }
        return size, volume, fuel, ink[0], report["cuts"], stats
    size = SIZES[name]
    base, skin, cuts, a, fuel = author(name)
    stats = {"locked": sum(skin)}
    volume, ink = a, ""
    if version == "c":
        bearings = {
            p for p in base if name == "lyra" and p[1] in (3, 4, 12, 13, 21, 22)
        }
        volume, anchor, ink, studied = locked.transfer(
            size,
            set(base),
            cuts,
            *paths(name),
            read,
            mobile=name != "spire",
            fit=True,
            bearings=bearings,
        )
        assert fuel == anchor
        stats.update(studied)
    assert (
        sec._exterior_shell_mask(*size, volume, sec._exterior_air_mask(*size, volume))
        == skin
    )
    assert len(sec._label_components(*size, volume)[1]) == 1
    stats["voids"] = len(base) - sum(map(bool, volume))
    return size, volume, fuel, ink, cuts, stats


def body(name, version):
    size, vol, fuel, ink, cuts, stats = candidate(name, version)
    if name == "link":
        vol, fuel = raster.front_roles(size, vol, 2)
    cuts = "".join(
        cuts[j : j + 6]
        for j in range(0, len(cuts), 6)
        if (vol[int(cuts[j : j + 5], 16)] & 15) == raster.ARMOUR
    )
    fmt = studio["ron_tuple"]
    extra = f",cell_mm:Some({PITCH[name]})"
    if DRIVE[name]:
        extra += f",mobility:Some({DRIVE[name]}),fuel:Some({fmt(fuel)})"
    if ink:
        extra += f',micro:"{ink}"'
    if cuts:
        extra += f',cuts:"{cuts}"'
    stats.update(
        grid=size,
        solid=sum(map(bool, vol)),
        micro=len(ink) // 10,
        angled=len(cuts) // 6,
    )
    return f'(size:{fmt(size)},core_size:2,voxels:Some("{vol.hex()}"){extra})', stats


def scene(name, models, dest):
    mode = {"lyra": "Strider", "spire": "Base"}.get(name, "Tank")
    src = studio["compile_scene"]({"version": 1})
    for flag in ("battle", "endless_battle", "idle_enemies"):
        src = src.replace(f"    {flag}: false,", f"    {flag}: true,")
    delta = {"lyra": 68, "spire": 115, "atlas": 126, "link": 151}[name]
    indices = [1, 0, 2] if len(models) == 3 else [0]
    points = [256, 256 - delta, 256 + delta]
    units = [
        f"(kind:{mode}, at:({p},80,{p}), allied:true)" for p in points[: len(models)]
    ]
    rows = [f"{i}: {models[j]}" for i, j in enumerate(indices)]
    block = studio["unit_fields"](units, rows, [0] * len(rows))
    studio["publish"](
        dest,
        src[: src.index("units: [")] + block + "\n    " + src[src.index("blocks:") :],
        CHECK,
    )


def drive(key):
    with tempfile.TemporaryDirectory(dir=out) as folder:
        folder = Path(folder) / "snapshots"
        subprocess.run(
            [
                TARGET / "examples" / ("studio-destruction" + EXE),
                out / (key + ".ron"),
                folder,
                "--drive",
            ],
            check=True,
        )
        if key.startswith("link"):
            subprocess.run(
                [
                    TARGET / "examples" / ("studio-destruction" + EXE),
                    out / (key + ".ron"),
                    folder.parent / "mirror",
                    "--drive-mirrored",
                ],
                check=True,
            )
        shutil.copytree(folder, out / key, dirs_exist_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("names", nargs="*")
    parser.add_argument("--drive", action="store_true")
    parser.add_argument("--versions", default="abc")
    parser.add_argument("--motion-only", action="store_true")
    args = parser.parse_args()
    if (
        any(n not in SIZES for n in args.names)
        or not args.versions
        or any(v not in "abc" for v in args.versions)
    ):
        parser.error("select known studies and versions a, b or c")
    if len(set(args.versions)) != len(args.versions):
        parser.error("duplicate version")
    out.mkdir(exist_ok=True, parents=True)
    failed = []
    for name in args.names or SIZES:
        if name in ("lyra", "spire"):
            unit.PALETTE[15] = (97, 41, 171)
        else:
            unit.PALETTE.pop(15, None)
        models = []
        for version in sorted(args.versions):
            key = name + version
            print("checking", key, flush=True)
            try:
                if not args.motion_only:
                    model, stats = body(name, version)
                    scene(name, [model], out / (key + ".ron"))
                    (out / (key + ".json")).write_text(json.dumps(stats, indent=2))
                    models.append(model)
                if (args.drive or args.motion_only) and name != "spire":
                    drive(key)
            except (OSError, ValueError, subprocess.SubprocessError) as e:
                print("FAILED", key, str(e)[:160], flush=True)
                failed.append(key)
        if len(models) == 3:
            scene(name, models, out / (name + ".ron"))
    if failed:
        raise SystemExit("Rejected " + str(failed))


if __name__ == "__main__":
    main()
