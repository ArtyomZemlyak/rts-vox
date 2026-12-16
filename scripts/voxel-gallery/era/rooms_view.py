"""Portable offline interior comparison and game captures."""

import argparse
import json
import runpy

from assemble import HERE, ROOT, SIZES, out, paths
from compare import preview
from demo import CLIENT, ZOOM, capture
from rooms import folder, modes


def take(exe):
    for name in SIZES:
        for tag in "bc":
            key = name + tag + "-rooms-damage"
            capture(exe, folder / (key + ".bin"), folder / key, str(ZOOM[name]))
            print(key, flush=True)


def page():
    gallery = runpy.run_path(str(HERE.parent / "build.py"))
    gallery["VOL"].mkdir(parents=True, exist_ok=True)
    records = {}
    for name in SIZES:
        src, plans = paths(name)
        record = {
            "colour": preview(plans, 900),
            "mask": preview(src.with_stem(src.stem + "-rooms"), 900),
        }
        for tag in "bc":
            key = name + tag
            stats = json.loads((folder / (key + ".json")).read_text())
            bodies = {}
            for mode in modes:
                uid = key + "-" + mode
                gallery["body"](uid, folder / (uid + ".ron"))
                model = gallery["bundles"][uid]
                model.update(stats[mode])
                bodies[mode] = model
            record[tag] = {
                "models": bodies,
                "before": preview(out / ("damage-" + key) / "0000.png", 1280),
                "after": preview(folder / (key + "-rooms-damage") / "0000.png", 1280),
            }
        records[name] = record
    template = (HERE / "rooms.html").read_text(encoding="utf-8")
    css = (
        (HERE / "viewer.html")
        .read_text(encoding="utf-8")
        .split("<style>")[1]
        .split("</style>")[0]
    )
    for token, value in [
        ("/*STYLE*/", css),
        ("/*RENDER*/", (HERE.parent / "render.js").read_text(encoding="utf-8")),
        ("/*STUDIES*/", json.dumps(records, separators=(",", ":"))),
    ]:
        assert template.count(token) == 1
        template = template.replace(token, value)
    path = ROOT / "docs/voxel-studio/rooms.html"
    path.write_text(template, encoding="utf-8", newline="\n")
    print(path, path.stat().st_size)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--capture", action="store_true")
    args = parser.parse_args()
    if args.capture:
        take((out / CLIENT).resolve())
    page()
