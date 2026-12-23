"""Capture the same neutral chips in the three opaque rendering paths.

Place the target on a flat 14.4 m wide and 9.6 m deep patch of natural terrain, clear of vegetation
and existing shadows. Numbers are from the game's display-referred PNG after
grading. They measure visible disagreement and are not an irradiance reading.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys

import numpy as np
from PIL import Image

if __package__:
    from .world_capture import EXE, ROOT, capture_scene
else:
    from world_capture import EXE, ROOT, capture_scene

LIGHTS = ("golden", "dusk", "overcast")
CHIPS = (.06, .18, .54)


def measure(rgb):
    h, w, channels = rgb.shape
    if w * 2 < 3 * h or channels != 3 or h < 256:
        raise ValueError(f"Expected a 3:2 or wider RGB capture at least 256 px high, got {rgb.shape}")

    def sample(x, z):
        scale = h / 128
        cx, cy = w / 2 - x * scale, h / 2 - z * scale
        crop = rgb[round(cy-6*scale):round(cy+6*scale), round(cx-4*scale):round(cx+4*scale)]
        a = crop.reshape(-1, 3).astype(float)
        colour = np.median(a, axis=0)
        brightness = a @ [.2126, .7152, .0722]
        return dict(rgb=colour.tolist(), y=round(float(np.median(brightness)), 2),
                    spread=round(float(np.ptp(np.percentile(brightness, [10, 90]))), 2))

    rows = []
    for side, z in (("lit", -24), ("shade", 24)):
        for i, reflectance in enumerate(CHIPS):
            x = i * 16 + 8
            soil, mesh = sample(x, z), sample(-x, z)
            fragment = sample(-48-x, z)
            rows.append(dict(side=side, reflectance=reflectance, terrain=soil, mesh=mesh,
                             fragment=fragment, fragment_delta_y=round(fragment["y"]-mesh["y"], 2),
                             fragment_delta_rgb=[a-b for a, b in zip(fragment["rgb"], mesh["rgb"])],
                             delta_y=round(soil["y"]-mesh["y"], 2),
                             delta_rgb=[a-b for a, b in zip(soil["rgb"], mesh["rgb"])]))
    return rows


def inspect(rows):
    warnings = []
    for path in ("terrain", "mesh", "fragment"):
        for section in (rows[:3], rows[3:]):
            lum = [row[path]["y"] for row in section]
            if any(row[path]["spread"] > 12 for row in section):
                warnings.append(f"{path} {section[0]['side']} chip may be obstructed")
            if min(np.diff(lum)) < 5:
                warnings.append(f"{path} {section[0]['side']} chip ordering or clipping")
        if rows[1][path]["y"] - rows[4][path]["y"] < 15:
            warnings.append(f"{path} light flag did not shade the target")
    return warnings


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scene", type=Path, default=ROOT / "data/range-proving-ground-v2.ron")
    parser.add_argument("--centre", type=int, nargs=3, default=(5660, 272, 3220))
    parser.add_argument("--zone", type=int, default=1)
    parser.add_argument("--survey", type=Path)
    parser.add_argument("--looks", choices=LIGHTS, nargs="+", default=LIGHTS)
    parser.add_argument("--out", type=Path, default=ROOT / "out/proving-ground-v2/meter")
    parser.add_argument("--exe", type=Path, default=EXE)
    args = parser.parse_args()
    x, y, z = args.centre
    scene, exe = (p.resolve(strict=True) for p in (args.scene, args.exe))
    out = args.out.resolve()
    survey = args.survey.resolve(strict=True) if args.survey else None
    route = {"target": (x, y+220, z-1, x, y, z, 128),
             "perspective": (x+1, y+180, z-131, x, y, z, 0, 32)}
    report = dict(centre=args.centre, zone=args.zone, cameras=route, looks={},
                  inputs={p.name: sha256(p.read_bytes()).hexdigest() for p in (scene, exe, survey) if p},
                  units="median display RGB and luma code values (0..255), terrain/fragment minus mesh")
    warnings = []
    for look in args.looks:
        capture_scene(scene, exe, out / look, look, route, "1280,720", zone=args.zone,
                      meter=args.centre, survey=survey)
        png = out / look / "target.png"
        with Image.open(png) as img:
            rows = measure(np.asarray(img.convert("RGB")))
        issues = inspect(rows)
        report["looks"][look] = dict(rows=rows, warnings=issues)
        warnings.extend(f"{look} {issue}" for issue in issues)
        for row in rows:
            print(look, row["side"], row["reflectance"], row["terrain"]["y"],
                  row["mesh"]["y"], row["fragment"]["y"], row["delta_y"], row["fragment_delta_y"])
        subprocess.run([sys.executable, "-B", str(ROOT / "scripts/image-preview.py"), str(png),
                        str(out / look / "perspective.png"), "--max-dimension", "960"],
                       check=True, stdout=subprocess.DEVNULL)
    (out / "meter.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    if warnings:
        raise SystemExit("\n".join(warnings))


if __name__ == "__main__":
    main()
