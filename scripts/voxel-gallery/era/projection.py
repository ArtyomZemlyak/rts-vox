"""Run the same painted model through different orthographic reconstruction passes."""

import argparse
import json
import subprocess
from functools import lru_cache

from assemble import DRIVE, PITCH, SIZES, out, paths, read, scene, studio, unit

directory = out / "projection"
modes = ("base", "facets", "range", "fusion", "oblique")
cameras = {
    "lyra": [38, 24, 0, 0, 499, 493],
    "atlas": [37, 21, 500, 0, 1000, 490],
    "spire": [46, 21, 0, 500, 452, 1000],
    "link": [24, 16, 452, 500, 1000, 1000],
}
cached = lru_cache(5)(read)
rooms = studio["rooms"]


def build(name, mode):
    src, plans = paths(name)
    edge = 75 if name == "atlas" else max(SIZES[name])
    size, masks, *_ = unit.read_sheet(src, cached, max_edge=edge)
    if name in ("lyra", "spire"):
        unit.PALETTE[15] = (97, 41, 171)
    else:
        unit.PALETTE.pop(15, None)
    report, paint, section = {}, [], []
    vol, fuel = unit.compile_body(
        src,
        cached,
        size,
        2,
        name != "spire",
        paint,
        None,
        report,
        depth=src.with_stem(src.stem + "-depth"),
        profile="studio",
        layers=plans,
        voids=plans,
        fit_contours=True,
        max_edge=edge,
        projection=None if mode == "base" else mode,
        range_sheet=src.with_stem(src.stem + "-range"),
        section_depth=section,
        mobility=DRIVE[name],
        concept=src.parent / "hero.png",
        camera=cameras[name],
    )
    if name == "link":
        vol, fuel = unit.raster.front_roles(size, vol, 2)
    raw = report["cuts"]
    cuts = "".join(
        raw[i : i + 6]
        for i in range(0, len(raw), 6)
        if vol[int(raw[i : i + 5], 16)] & 15 == unit.raster.ARMOUR
    )
    levels, _ = rooms.read_rooms(
        src.with_stem(src.stem + "-rooms"), cached, size, masks["top"]
    )
    vol, air = rooms.refine(
        size,
        vol,
        levels,
        cuts=cuts,
        micro=paint[0],
        mobility=DRIVE[name],
        section_depth=section or None,
    )
    fmt = studio["ron_tuple"]
    extra = f",cell_mm:Some({PITCH[name]})"
    if DRIVE[name]:
        extra += f",mobility:Some({DRIVE[name]}),fuel:Some({fmt(fuel)})"
    body = f'(size:{fmt(size)},core_size:2,voxels:Some("{vol.hex()}"){extra},micro:"{paint[0]}",cuts:"{cuts}")'
    key = name + "-" + mode
    scene(name, [body], directory / (key + ".ron"))
    stats = report["image_unit"]
    summary = {
        "closed": air["closed"],
        "clear3": air["clear3"],
        "section_votes": air["section_votes"],
        "section_removed": air["section_removed"],
        "solid": sum(map(bool, vol)),
        "angled": len(cuts) // 6,
        "fit": stats["final_iou"],
        "projection": stats.get("projection", {}),
    }
    (directory / (key + ".json")).write_text(json.dumps(summary, indent=2))
    print(
        "DONE", key, summary["solid"], air["closed"], air["section_votes"], flush=True
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--test", action="store_true")
    parser.add_argument("--models", nargs="+", default=list(SIZES), choices=list(SIZES))
    parser.add_argument("--modes", nargs="+", default=list(modes), choices=list(modes))
    args = parser.parse_args()
    directory.mkdir(exist_ok=True)
    failed = []
    for name in args.models:
        for mode in args.modes:
            try:
                if args.test:
                    from rooms import exercise

                    exercise(name, "", mode, directory)
                else:
                    build(name, mode)
            except (ValueError, OSError, subprocess.CalledProcessError) as err:
                failed.append(name + "-" + mode)
                print("FAIL", name, mode, str(err)[:160], flush=True)
        cached.cache_clear()
    if failed:
        raise SystemExit("Failed: " + ", ".join(failed))
