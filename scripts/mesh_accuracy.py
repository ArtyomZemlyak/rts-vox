"""Quantify false contacts and missed material of a Studio physics proxy.

Sample orthographic rays on a 1 cm lattice against projected *source solids*
and compare the union to the output body. Both signs of each axis cast the
same occupancy ray. Isolate a wheel so the deck cannot hide spoke errors.
"""

import argparse
import json
from math import ceil
from pathlib import Path

import mesh_to_studio as mesh


def scan(sheet, poly):
    # Project each convex solid to one interval per sample row.
    rows = {}
    for i, (x, y) in enumerate(poly):
        a, b = poly[i - 1]
        if b > y:
            x, y, a, b = a, b, x, y
        if b == y:
            continue
        for row in range(ceil(b - 0.5), ceil(y - 0.5)):
            col = a + (x - a) * (row + 0.5 - b) / (y - b)
            rows.setdefault(row, []).append(col)
    for row, hits in rows.items():
        lo, hi = ceil(min(hits) - 0.5), ceil(max(hits) - 0.5)
        if hi > lo:
            sheet[row] = sheet.get(row, 0) | (((1 << (hi - lo)) - 1) << lo)


def project_model(groups, a, b):
    sheet = {}
    for solids in groups:
        for _, _, faces in solids:
            # Faces include every projected edge. The convex hull of all
            # projected points is exactly the footprint of one closed solid.
            points = sorted(
                {(round(p[a] * 100, 6), round(p[b] * 100, 6)) for f in faces for p in f}
            )

            def half(seq):
                hull = []
                for p in seq:
                    while len(hull) > 1:
                        x, y = hull[-2]
                        u, v = hull[-1]
                        if (u - x) * (p[1] - y) - (v - y) * (p[0] - x) > 1e-10:
                            break
                        hull.pop()
                    hull.append(p)
                return hull[:-1]

            scan(sheet, half(points) + half(reversed(points)))
    return sheet


def project_cells(groups, a, b, mm):
    n = mm // 10
    sheet = {}
    for x, y in {(p[a], p[b]) for cells in groups for p in cells}:
        run = ((1 << n) - 1) << (x * n)
        for row in range(y * n, (y + 1) * n):
            sheet[row] = sheet.get(row, 0) | run
    return sheet


def score(exact, proxy):
    area = sum(bits.bit_count() for bits in exact.values())
    missed = sum((bits & ~proxy.get(y, 0)).bit_count() for y, bits in exact.items())
    ghost = sum((bits & ~exact.get(y, 0)).bit_count() for y, bits in proxy.items())
    return {
        "iou": round((area - missed) / (area + ghost), 5),
        "missed": round(missed / area, 5),
        "extra": round(ghost / area, 5),
        "area_cm2": area,
        "missed_cm2": missed,
        "extra_cm2": ghost,
    }


def projections(groups):
    views = [("side", 0, 1), ("roof", 0, 2), ("front", 2, 1)]
    if len(groups) == 5:
        views.append(("rim", 0, 1))
    return [
        (label, a, b, project_model(groups[1:2] if label == "rim" else groups, a, b))
        for label, a, b in views
    ]


def measure(views, cells, mm):
    return {
        name: score(reference, project_cells(cells[1:2] if name == "rim" else cells, a, b, mm))
        for name, a, b, reference in views
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("glb", type=Path)
    parser.add_argument("--mm", type=int, choices=(100, 200), default=200)
    parser.add_argument("--threshold", type=float, nargs="+", default=[mesh.DEFAULT_COVERAGE])
    parser.add_argument("--out", type=Path)
    parser.add_argument("--fit-shell", action=argparse.BooleanOptionalAction, default=None)
    parser.add_argument("--bearing-mm", type=int)
    args = parser.parse_args()
    metadata = {}
    groups = mesh.load_glb(args.glb, metadata)
    options = mesh.bake_options(
        metadata, args.mm, bearing_mm=args.bearing_mm, fit_shell=args.fit_shell
    )
    views = projections(groups)
    scores = []
    for threshold in args.threshold:
        try:
            cells = []
            size, core, physical, _, metrics = mesh.bake(
                groups, args.mm, threshold, metadata, rig_out=cells, **options
            )
            # Fail a candidate that could not be published as a game scene.
            mesh.body_definition(
                size, core, physical, args.mm, mesh.DRIVES[len(groups)], options["rotating_at"]
            )
            ratings = measure(views, cells, args.mm)
            count = sum(map(len, cells))
            scores.append(
                {
                    "mm": args.mm,
                    "threshold": threshold,
                    "cells": count,
                    "ratings": ratings,
                    "rigids": metrics,
                    **options,
                }
            )
            print(
                args.mm,
                threshold,
                count,
                *[f"{k}={rating['iou']:.3f}" for k, rating in ratings.items()],
                "groups",
                len(cells),
                flush=True,
            )
        except ValueError as exc:
            print(threshold, str(exc), flush=True)
            scores.append({"mm": args.mm, "threshold": threshold, "error": str(exc)})
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(scores, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
