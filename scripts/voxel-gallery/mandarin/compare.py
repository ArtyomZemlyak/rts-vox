"""One portable, offline comparison of the three checked RON bodies."""

import base64
import json
import runpy
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
OUT = ROOT / "out/three"
DATA = ROOT / "data/asset-studio/mandarin"


def image(path):
    kind = "png" if path.suffix == ".png" else "jpeg"
    return f"data:image/{kind};base64," + base64.b64encode(path.read_bytes()).decode()


def main():
    gallery = runpy.run_path(str(HERE.parent / "build.py"))
    gallery["VOL"].mkdir(parents=True, exist_ok=True)
    bundles = gallery["bundles"]
    stats = json.loads((OUT / "locked.json").read_text())
    auto = json.loads((OUT / "b/report.json").read_text())["bodies"][0]["image_unit"]
    voids = [
        stats["agent_voids"],
        auto["section"]["carved_voxels"] + auto["voids"]["removed"],
        stats["hybrid_voids"],
    ]
    art = {
        f.stem: image(f) for f in sorted(DATA.iterdir()) if f.suffix in (".jpg", ".png")
    }
    for i, key in enumerate("abc"):
        gallery["body"](key, OUT / key / "scene.ron")
        item = bundles[key]
        item["voids"] = voids[i]
        assert item["parts"][0]["cuts"]
        for mode in ("live", "drive", "damage"):
            src = OUT / (mode + "-" + key) / "0000.png"
            jpg = src.with_suffix(".jpg")
            subprocess.run(
                [
                    "ffmpeg",
                    "-v",
                    "error",
                    "-y",
                    "-threads",
                    "2",
                    "-i",
                    src,
                    "-q:v",
                    "2",
                    "-threads",
                    "2",
                    jpg,
                ],
                check=True,
            )
            art[mode + key] = image(jpg)
    assert bundles["a"]["parts"][0]["cuts"] == bundles["c"]["parts"][0]["cuts"]
    html = (HERE / "viewer.html").read_text(encoding="utf-8")
    for marker, data in [
        ("/*MODELS*/", json.dumps(bundles)),
        ("/*ART*/", json.dumps(art)),
        ("/*RENDER*/", (HERE.parent / "render.js").read_text(encoding="utf-8")),
    ]:
        assert html.count(marker) == 1
        html = html.replace(marker, data)
    dest = ROOT / "docs/voxel-studio/mandarin.html"
    dest.write_text(html, encoding="utf-8", newline="\n")
    print(dest, dest.stat().st_size)


if __name__ == "__main__":
    main()
