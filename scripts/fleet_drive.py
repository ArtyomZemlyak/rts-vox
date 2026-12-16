"""Rebuild playable 3D chassis from the existing registered concept passes.

The original non-combat GLBs and comparison fixtures remain reproducible.
The gameplay version adds a closed, independently aimed fictional projector.
Measurements here are decimetres, the same coordinate system as the art source.
"""

import argparse
import hashlib
import json
from math import cos, pi, sin, tau
from pathlib import Path

import meridian
import mesh_to_studio as mesh
from meridian import (
    ALLOY,
    COPPER,
    DISPLAY,
    ENERGY,
    GLASS,
    GRAPHITE,
    IVORY,
    ORANGE,
    PLATE,
    RUBBER,
    SLATE,
    STEEL,
)

ROOT = Path(__file__).resolve().parents[1]
# Height of the bearing in PHYSICAL cells. The geometry on both sides
# of this plane is assigned in the same frame used by the game.
RIGS = {
    "meridian": ("Меридиан", "МРД", 19, 14, 18),
    "iris": ("Ирис", "ИРС", 21, 21, 35),
    "fumarole": ("Фумарола", "ФМЛ", 25, 19, 23),
}


# Per-finish paint mask in the GLB. Keep optics, rubber, the cut metal, lights
# and moving contact patches recognisable even on the opposite side.
TEAM_PAINT = {
    # 1=team, 8=ceramic, 9=enamel, 13=alloy, 14=slate, 15=coloured panels.
    "meridian": {8: 24, 13: 210, 14: 248},
    "iris": {8: 13, 13: 135, 14: 138, 15: 210},
    "fumarole": {8: 27, 13: 188, 14: 193, 15: 170},
}


def livery(tag):
    return [TEAM_PAINT[tag].get(index, 0) for index in range(1, 16)]


def emitter(model, tag):
    _, _, mx, mz, level = RIGS[tag]
    cx, cz, base = mx * 2, mz * 2, level * 2
    m = model
    m.rigid = next(iter(m.parts))[0]
    m.role = 1

    def panel(mat, x0, x1, y0, y1, z0, z1, bevel=0.14, cut=0.18, axis=1):
        m.box(
            mat,
            (cx + x0, base + y0, cz + z0),
            (cx + x1, base + y1, cz + z1),
            bevel,
            min(cut, 0.4 * min(x1 - x0, z1 - z0, y1 - y0)),
            axis=axis,
        )

    def disc(mat, y0, y1, r, bevel=0.15, sides=24):
        m.cylinder(mat, 1, base + y0, base + y1, cz, cx, r, sides, bevel)

    def rail(mat, start, end, r, y, z=0, sides=12, bevel=0.12):
        m.cylinder(mat, 0, cx + start, cx + end, base + y, cz + z, r, sides, bevel)

    # Real load-bearing geometry bridges the centre to the top of the original
    # GLB. Keep the low structure of the articulated vehicle on its front half.
    if tag == "fumarole":
        panel(STEEL, 0.06, 8.6, -20.4, -0.1, -3.1, 3.1, 0.42, 0.93)
        panel(GRAPHITE, 0.03, 10.1, -6.4, 0, -5.2, 5.2, 0.28, 1.4)
        for side in (-1, 1):
            z = side * 4.2
            panel(PLATE, 0.8, 8.4, -11.2, -2.6, z - 0.9, z + 0.9, 0.18, 0.34)
            panel(COPPER, 1.5, 6.3, -5.6, -5.14, z - 0.99, z + 0.99, 0.08, 0.11)
    elif tag == "iris":
        disc(GRAPHITE, -15.4, -0.08, 4.12)
        disc(IVORY, -5.9, 0, 5.18, 0.29)
        disc(ENERGY, -2.2, -1.38, 5.27)
        for i in range(8):
            t = i * tau / 8
            x, z = 4 * cos(t), 4 * sin(t)
            panel(COPPER, x - 0.38, x + 0.38, -9, -5.1, z - 0.38, z + 0.38)
    else:
        disc(STEEL, -4.5, -0.11, 6.32)
        disc(SLATE, -2.52, 0, 7.6, 0.18, 20)
        disc(DISPLAY, -1.25, -0.59, 7.67, 0.06)
        # Both rolling arches turn on the same bearing as their centre.
        # An H frame keeps the four feet attached at any heading.
        panel(STEEL, -4.14, 3.61, 0.1, 2.85, -14.1, 14.1, 0.24, 1.18)
        for side in (-1, 1):
            z = side * 12.34
            panel(GRAPHITE, -19.5, 16.4, 0.11, 2.52, z - 1.98, z + 1.98, 0.21, 0.85)
            panel(PLATE, -15.0, 11.0, 1.75, 2.94, z - 1.08, z + 1.08, 0.13, 0.52)
            for x in (-12.0, 6.0):
                panel(COPPER, x, x + 3.45, 2.82, 3.12, z - 0.78, z + 0.78, 0.09, 0.12)

    size = {"meridian": 1.0, "iris": 1.12, "fumarole": 1.4}[tag]
    radius = 6.1 * size
    for mat, a, b, r in [
        (RUBBER, 0, 1.3, 1),
        (ALLOY, 1.2, 1.74, 1.02),
        (PLATE, 1.68, 3.8, 0.96),
        (COPPER, 3.52, 4.14, 0.91),
    ]:
        disc(mat, a, b, radius * r)
    for i in range(16):
        t = i * tau / 16
        m.bolt(1, base + 3.82, 1, cz + sin(t) * radius * 0.9, cx + cos(t) * radius * 0.9, 0.24)
    # One continuous physical game emitter surrounded by separate facets.
    # No cosmetic alternative origin is used when the emitter is broken.
    finish = {"meridian": DISPLAY, "iris": ENERGY, "fumarole": ORANGE}[tag]
    length = {"meridian": 23, "iris": 19, "fumarole": 24}[tag]
    height = 7 if tag != "fumarole" else 9
    radius = 2.19 if tag != "fumarole" else 3.02
    panel(
        GRAPHITE, -6.6 * size, 5.9 * size, 3, height + 1.25, -4.55 * size, 4.55 * size, 0.59, 1.18
    )
    m.role = 4
    panel(STEEL, -2, length, height - 2.14, height + 2.14, -2.07, 2.07, 0.21, 0.54, 0)
    rail(GRAPHITE, 4.6, length - 0.13, radius, height)
    rail(finish, length - 0.26, length + 0.07, radius * 0.77, height)
    m.role = 1
    for side in (-1, 1):
        z = side * size * 4.27
        # The segmented crown on Iris and split cheek housings on Fumarole
        # have different profiles and are visible at the tactical camera.
        x0 = -7.8 * size
        x1 = length * (0.4 if tag == "meridian" else 0.61)
        panel(PLATE, x0, x1, 4.15, height + 3, z - 1.42, z + 1.42, 0.37, 0.79)
        panel(IVORY, x0 - 0.2, 1.34, height + 2.69, height + 3.68, z - 1.55, z + 1.55, 0.14, 0.56)
        panel(finish, 1.87, x1 - 0.54, height + 2.84, height + 3.23, z - 0.56, z + 0.56, 0.09)
        for j in range(4):
            x = x0 + 1.3 + j * 1.14
            panel(SLATE, x, x + 0.52, height + 3.63, height + 3.97, z - 0.98, z + 0.98, 0.07)
        if tag == "iris":
            for j in range(3):
                x = 4.2 + j * 3.1
                rail(ALLOY, x, x + 2.57, 1.16 + j * 0.07, height + 1.3, z)
            m.tube(
                COPPER, (cx - 5, base + 7.82, cz + z), (cx - 9, base + 12.1, cz + z * 0.51), 0.31
            )
        elif tag == "fumarole":
            for j in range(4):
                rail(
                    ORANGE if not j else STEEL, 5 + j * 3.2, 7.56 + j * 3.2, 1.46, height, z * 0.72
                )
            panel(IVORY, -11.2, -4.2, 5.2, 10.6, z - 2.35, z + 2.35, 0.42, 1.34)
        else:
            rail(COPPER, -6.27, 5.72, 0.47, 5.3, z * 0.67)
            # Ivory forks silhouette the optic against the twin arches even
            # from the zoomed-out tactical camera.
            post = side * 2.83
            panel(GRAPHITE, 4.2, length - 2.42, 5.7, 9.43, post - 1.11, post + 1.11, 0.26, 0.54, 0)
            panel(IVORY, 7.44, length - 2.67, 7.25, 10, post - 0.92, post + 0.92, 0.22, 0.44, 0)
            panel(ORANGE, 10, 14.4, 9.94, 10.19, post - 0.63, post + 0.63, 0.09, 0.19)
            panel(finish, 16.04, 19.5, 9.93, 10.14, post - 0.32, post + 0.32, 0.05, 0.08)
    panel(ALLOY, -6.2 * size, 4.62, height + 1.1, height + 2.64, -3.24, 3.24, 0.35, 0.68)
    panel(GLASS, -4.3, 0.22, height + 2.4, height + 3.26, -1.92, 1.92, 0.17, 0.22)
    panel(finish, -3.72, -0.18, height + 3.2, height + 3.38, -1.35, 1.35, 0.06, 0.12)
    for j in range(3):
        x = length - 5.8 + 1.77 * j
        rail(finish if j == 1 else SLATE, x, x + 1.23, radius + 0.51, height, 0, 10)
    if tag == "iris":
        # The two spines physically join the projector's outer crown to the case.
        for x in (-5.85, -1.8):
            panel(STEEL, x - 1.11, x + 1.11, 8.35, 13.43, -1.73, 1.73, 0.19, 0.3)
        # A continuous recessed hoop carries the three isolated petals.
        # Keep the visible separation of the bright ceramic faces.
        for i in range(24):
            m.arc(
                GRAPHITE,
                cx - 3,
                base + 7.5,
                cz - 0.66,
                cz + 0.66,
                5.25,
                5.9,
                i * tau / 24,
                (i + 1) * tau / 24,
            )
        for i in range(12):
            t = i * tau / 12
            m.arc(
                PLATE if i % 3 else ALLOY,
                cx - 3,
                base + 7.5,
                cz - 1.16,
                cz + 1.16,
                5.04,
                6.62,
                t + 0.03,
                t + tau / 12 - 0.03,
            )
    if tag == "fumarole":
        panel(PLATE, -9.6, 3.8, 11, 13.2, -4.6, 4.6, 0.38, 0.84)
        for j in range(6):
            panel(GRAPHITE, -8.6 + j * 1.5, -7.8 + j * 1.5, 13.1, 13.63, -3.64, 3.64, 0.12)
    return level


def author(tag, dest):
    title, code, *_ = RIGS[tag]
    if tag == "meridian":
        m = meridian.Model()
        profile = meridian.trace()
        meridian.ring(m, profile, carrier_y=RIGS[tag][-1] * 2)
        meridian.chassis(m, profile)
        meridian.wheels(m, 8 * pi / 180)
        palette = meridian.PALETTE
    else:
        import field_studio as art

        images = art.Sheet(tag)
        m = art.Craft(images)
        getattr(m, tag)()
        art.carve_bays(m)
        palette = images.palette
    bearing = emitter(m, tag)
    meridian.glb(
        m,
        dest,
        title=title,
        callsign=code,
        generator="RTS VOX / Fleet",
        palette=palette,
        studio={
            "bearing_mm": bearing * 200,
            "fit_shell": tag != "meridian",
            "team_paint": livery(tag),
        },
    )
    return bearing


def build(name, out):
    dst = out / name
    dst.mkdir(parents=True, exist_ok=True)
    source = dst / "model.glb"
    bearing = author(name, source)
    meta = {}
    groups = mesh.load_glb(source, meta)
    size, core, body, data, stats = mesh.bake(
        groups, 200, mesh.DEFAULT_COVERAGE, meta, fit=name != "meridian", rotating_at=bearing
    )
    emit = [code for code in body if code % 16 == 4]
    text = mesh.body_definition(size, core, body, 200, mesh.DRIVES[len(groups)], bearing)
    (dst / "body.ron").write_text(text + "\n", encoding="utf-8", newline="\n")
    scene = mesh.scene(
        size, core, body, 200, mesh.DRIVES[len(groups)], [(208, 256, True, 2)], rotating_at=bearing
    )
    (dst / "scene.ron").write_text(scene, encoding="utf-8", newline="\n")
    (dst / "model.vxp").write_bytes(data)
    report = {
        "kind": name,
        "grid": size,
        "rotating_at": bearing,
        "weapon_cells": len(emit),
        "cells": sum(map(bool, body)),
        "source_sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
        "pack_sha256": hashlib.sha256(data).hexdigest(),
        "groups": stats,
    }
    (dst / "binding.json").write_text(
        json.dumps(report, indent=2) + "\n", encoding="utf-8", newline="\n"
    )
    print(name, size, report["cells"], len(emit), len(data), stats[0])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT / "data/asset-studio/fleet")
    parser.add_argument("tags", nargs="*")
    opts = parser.parse_args()
    for tag in opts.tags or RIGS:
        build(tag, opts.out)
