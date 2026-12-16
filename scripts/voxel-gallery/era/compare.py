"""Write the autonomous comparison from validated range files and game captures."""

import json
import runpy
import subprocess
from base64 import b64encode

from assemble import HERE, ROOT, data, out, paths
from audit import verify
from forms import PITCH, SIZES


def preview(path, width):
    encoded = subprocess.check_output(
        [
            "ffmpeg",
            "-v",
            "error",
            "-threads",
            "2",
            "-i",
            path,
            "-frames:v",
            "1",
            "-vf",
            f"scale={width}:-2:flags=lanczos",
            "-threads",
            "2",
            "-q:v",
            "3",
            "-c:v",
            "mjpeg",
            "-f",
            "image2pipe",
            "-",
        ]
    )
    return "data:image/jpeg;base64," + b64encode(encoded).decode()


def main():
    gallery = runpy.run_path(str(HERE.parent / "build.py"))
    gallery["VOL"].mkdir(parents=True, exist_ok=True)
    records = {}
    for name in SIZES:
        src, plans = paths(name)
        art = {
            "auto": preview(src, 1024),
            "depth": preview(src.with_stem(src.stem + "-depth"), 1024),
            "plans": preview(plans, 1024),
            "group": preview(out / ("group-" + name) / "0000.png", 1440),
        }
        audit = verify(name)
        models = {}
        for tag in "abc":
            key = name + tag
            gallery["body"](key, out / (key + ".ron"))
            m = gallery["bundles"][key]
            stats = json.loads((out / (key + ".json")).read_text())
            assert stats["solid"] == m["count"]
            m.update(audit[tag])
            models[tag] = m
            for mode in ["live", "damage"] + ([] if name == "spire" else ["drive"]):
                art[mode + tag] = preview(out / (mode + "-" + key) / "0000.png", 1280)
        assert models["a"]["parts"][0]["cuts"] == models["c"]["parts"][0]["cuts"]
        records[name] = {"models": models, "art": art, "pitch": PITCH[name]}
    write_page(records, "era")


def write_page(records, filename):
    template = (HERE / "viewer.html").read_text(encoding="utf-8")
    for marker, content in [
        ("/*STUDIES*/", json.dumps(records, separators=(",", ":"))),
        (
            "/*HERO*/",
            json.dumps(
                "data:image/png;base64,"
                + b64encode((data / "hero.png").read_bytes()).decode()
            ),
        ),
        ("/*RENDER*/", (HERE.parent / "render.js").read_text(encoding="utf-8")),
    ]:
        assert template.count(marker) == 1
        template = template.replace(marker, content)
    dest = ROOT / "docs/voxel-studio" / (filename + ".html")
    dest.write_text(template, encoding="utf-8", newline="\n")
    print(dest, dest.stat().st_size)


if __name__ == "__main__":
    main()
