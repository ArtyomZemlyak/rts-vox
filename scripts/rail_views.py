"""Capture one physical railway save on pause and publish an offline proof."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

if __package__:
    from . import range_views as viewer
else:
    import range_views as viewer

ROOT = viewer.ROOT
# Each pose is eye, aim (world decimetres), ortho height or zero, vertical FOV.
ROUTE = {
    "front": ("Депо и магистраль", [1016, 747, 1510, 590, 26, 661, 0, 45]),
    "consist": ("Локомотив и вагоны", [653, 221, 1041, 459, 44, 675, 0, 43]),
    "car": ("Башня на платформе", [213, 137, 905, 431, 46, 680, 0, 41]),
    "cut": ("Карьер и феррит", [1132, 433, 714, 839, 32, 279, 0, 41]),
    "overhead": ("Схема фронта", [769, 1230, 778, 768, 16, 766, 1510, 42]),
}


def capture(save, exe, out, *, tier=0, hud=False, look="golden"):
    save, exe = save.resolve(strict=True), exe.resolve(strict=True)
    label = "Фронт" if not tier else f"Разведка Т{tier}"
    poses = {name: pose for name, (_, pose) in ROUTE.items()}
    stamps = [viewer.fingerprint(path) for path in (save, exe)]
    viewer.capture_scene(save, exe, out, look, poses, "1600,900", hud=hud,
                         load_snapshot=True, geo_tier=tier)
    if stamps != [viewer.fingerprint(path) for path in (save, exe)]:
        raise RuntimeError("The save or client changed during capture")
    files = [out/f"{name}.png" for name in poses]
    subprocess.run([sys.executable, "-B", str(ROOT/"scripts/image-preview.py"), *files,
                    "--max-dimension", "1088"], check=True, stdout=subprocess.DEVNULL)
    photos = []
    for frame in files:
        title, pose = ROUTE[frame.stem]
        preview = frame.with_suffix(".preview.jpg")
        if not preview.is_file():
            raise ValueError(f"No preview for {frame.name}")
        photos.append(dict(image=frame.name, preview=preview.name, id=frame.stem,
                           size=viewer.png_size(frame), camera=pose, title=title))
    meta = dict(snapshot=stamps[0], exe=stamps[1], zone=None, size="1600,900", views=poses,
                look=look, hud=hud, geo_tier=tier, aa="spatial",
                sha256={p.stem: viewer.fingerprint(p) for p in files})
    viewer.publish(out/"meta.json", json.dumps(meta, indent=2).encode())
    viewer.write_page(out/"index.html", [dict(
        brand="Железнодорожный фронт", id="rail", title=label, images=photos, previewOnly=True,
        note="Загруженное сохранение на паузе · 10 см на ячейку",
    )])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--save", type=Path, default=ROOT/"out/rail-frontline/fixture.bin")
    parser.add_argument("--exe", type=Path, default=viewer.EXE)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--look", choices=viewer.LOOKS, default="golden")
    parser.add_argument("--tier", choices=[0, 1, 2], type=int, default=0)
    parser.add_argument("--hud", action="store_true")
    args = parser.parse_args()
    folder = args.out or ROOT/"out/rail-frontline"/f"{args.look}-t{args.tier}-{'hud' if args.hud else 'clean'}"
    capture(args.save, args.exe, folder, tier=args.tier, hud=args.hud, look=args.look)
