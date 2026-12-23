"""Show what a ground pack changes in the game with two matching native captures.

Supply --base to frame the edited region automatically. Without it, compare a
zone with the game's default ground to the same zone with the requested pack.
"""
import argparse
import json
import math
from pathlib import Path
import subprocess
import sys

import numpy as np
from PIL import Image

if __package__:
    from . import world_survey as ws
    from .range_views import LOOKS, fingerprint, write_page
    from .world_capture import EXE, ROOT, capture_scene, png_size
    from .world_files import publish
else:
    import world_survey as ws
    from range_views import LOOKS, fingerprint, write_page
    from world_capture import EXE, ROOT, capture_scene, png_size
    from world_files import publish

TITLES = {"zone": "Игровая камера", "top": "Вид сверху", "slope": "Со склона", "reverse": "Обратная сторона"}


def changes(before, after, terrain):
    """Only compare packs for the same physical surface, projections and suns."""
    first = ws.HEADER.unpack_from(before)
    nz, nx = terrain.height.shape
    if (first[:5] != (b"RTSVGS03", nx*ws.PITCH, nz*ws.PITCH, ws.PITCH, len(ws.LAYERS))
            or first[7] != terrain.key or before[:40] != after[:40]
            or before[48:ws.HEADER.size] != after[48:ws.HEADER.size]):
        raise ValueError("The two surveys must use the same map, format, lights and apron")

    def layers(raw):
        return np.frombuffer(raw, "u1", offset=ws.HEADER.size).reshape(len(ws.LAYERS), nz, nx, 4)

    delta = layers(before) != layers(after)
    counts = delta.sum(axis=(1, 2))
    fields = {key: int(counts[i,j]) for i, names in enumerate(ws.LAYERS)
              for j, key in enumerate(names) if counts[i,j]}
    if not fields:
        raise ValueError("The ground packs are identical")
    changed = delta.any(axis=(0,3))
    # Material properties also live in dry cells for future flooding. Prefer
    # the current free surface when the artist has changed only the medium.
    wet = changed & (terrain.water > 0)
    focus = wet if set(fields).issubset(ws.LAYERS[6]) and wet.any() else changed
    return dict(cells=int(changed.sum()), focus=int(focus.sum()), fields=fields), focus


def cameras(terrain, focus):
    """Fit the edited rectangle, then find two clear sightlines over the actual terrain."""
    z, x = np.where(focus)
    pitch = ws.PITCH
    nx, nz = terrain.height.shape[::-1]
    cx = float(x.min()+x.max()+1)*pitch/2
    cz = float(z.min()+z.max()+1)*pitch/2
    surface = np.maximum(terrain.height, terrain.water)
    cy = float(np.median(surface[focus]))
    # Include the bank or shoulder beyond the paint, even for one-cell edits.
    radius = max(60., .5*pitch*math.hypot(int(np.ptp(x))+1, int(np.ptp(z))+1))
    top = max(cy+2*radius+120, float(surface.max())+100)
    views = {"top": (cx, top, cz+1, cx, cy, cz, round(radius*2.35, 2), 42)}
    for name, angle in [("slope", -.78), ("reverse", 2.36)]:
        options = []
        for offset in (0., -.32, .32, -.64, .64, -1., 1., -1.32, 1.32):
            a = angle + offset
            dx, dz = 2.45*radius*math.cos(a), 2.45*radius*math.sin(a)
            if not (0 <= cx+dx < nx*pitch and 0 <= cz+dz < nz*pitch):
                continue
            t = np.linspace(.10, 1., 64)
            ix = ((cx+t*dx)/pitch).astype(int)
            iz = ((cz+t*dz)/pitch).astype(int)
            lift = max(1.48*radius, float(np.max((surface[iz,ix]+5-cy)/t)))
            options.append((lift+abs(offset)*radius*.32, (cx+dx, cy+lift, cz+dz)))
        if options:
            eye = min(options)[1]
            views[name] = (*[round(v, 2) for v in eye], cx, cy, cz, 0, 48)
    return views


def difference(a, b):
    with Image.open(a) as old, Image.open(b) as new:
        if old.size != new.size:
            raise ValueError("Capture dimensions changed")
        delta = np.abs(np.asarray(new.convert("RGB"), "i2") - np.asarray(old.convert("RGB"), "i2"))
    return {"pixels": int(delta.shape[0]*delta.shape[1]),
            "changed": int(np.count_nonzero(delta.max(axis=2) > 12)),
            "mean_rgb_delta": round(float(delta.mean()), 5)}


def build(scene, exe, out, survey, base, look, zone, sampler=None):
    if base:
        terrain = ws.sample(scene, sampler)
        for pack in (base, survey):
            subprocess.run([ws.sampler(sampler), scene, "--check", pack], check=True)
        edit, focus = changes(base.read_bytes(), survey.read_bytes(), terrain)
        route = cameras(terrain, focus)
    else:
        edit, route = None, {"zone": None}
    sources = {"scene": scene, "exe": exe, "survey": survey}
    if base:
        sources["base"] = base
    hashes = {key: fingerprint(p) for key,p in sources.items()}
    for side, pack in (("before", base), ("after", survey)):
        folder = out/side
        capture_scene(scene, exe, folder, look, route, "1920,1080", zone=zone, survey=pack)
        subprocess.run([sys.executable, "-B", str(ROOT/"scripts/image-preview.py"),
                        *(str(folder/f"{key}.png") for key in route), "--max-dimension", "1440"],
                       check=True, stdout=subprocess.DEVNULL)
    if any(fingerprint(p) != hashes[key] for key,p in sources.items()):
        raise ValueError("Surface inputs changed during comparison")
    shots, images = {}, []
    for key, pose in route.items():
        first, second = (out/side/f"{key}.png" for side in ("before", "after"))
        stats = difference(first, second)
        shots[key] = dict(before=fingerprint(first), after=fingerprint(second), pose=pose, **stats)
        percent = f"{100*stats['changed']/stats['pixels']:.2f}".replace(".", ",")
        message = f"Изменение больше 12 из 255 хотя бы в одном канале у {percent}% пикселей."
        def photo(path):
            return dict(image=path.relative_to(out).as_posix(), size=png_size(path),
                        preview=path.with_suffix(".preview.jpg").relative_to(out).as_posix())
        images.append(dict(id=key, title=TITLES[key], description=message,
                           camera=pose, before=photo(first), **photo(second)))
    report = dict(scene=scene.name, inputs=hashes, zone=zone, look=look, edit=edit, shots=shots)
    publish(out/"proof.json", (json.dumps(report, indent=2, ensure_ascii=False)+"\n").encode())
    note = scene.name + (" · Ячеек с правкой " + str(edit["cells"]) + " · " +
                         ", ".join(edit["fields"]) if edit else " · Штатная поверхность и подключённые поля")
    write_page(out/"index.html", [dict(id="compare", title=LOOKS[look], images=images,
                                       previous="До правки" if base else "Игра", current="С полями" if not base else "После",
                                       brand="Проверка рельефа", note=note)])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path)
    parser.add_argument("--survey", required=True, type=Path)
    parser.add_argument("--base", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--exe", type=Path, default=EXE)
    parser.add_argument("--zone", type=int, default=1)
    parser.add_argument("--look", choices=LOOKS, default="golden")
    parser.add_argument("--sampler", type=Path)
    args = parser.parse_args()
    build(args.scene.resolve(strict=True), args.exe.resolve(strict=True), args.out.resolve(),
          args.survey.resolve(strict=True), args.base.resolve(strict=True) if args.base else None,
          args.look, args.zone, args.sampler)
