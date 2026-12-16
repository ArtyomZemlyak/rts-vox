"""An external Studio example. Refit the Meridian without changing the game binary."""

import argparse
from math import pi
from pathlib import Path

import fleet_drive
import meridian as art


def canopy(model, profile):
    """Heat shutters on the moving frame. All dimensions in decimetres."""
    x, y = profile[:2]
    model.rigid = "Deck"
    model.role = 1
    step = pi / 24
    for i in range(9, 20):
        lo, hi = i * step, (i + 1) * step
        for z in (18.9, 37.1):
            model.arc(art.GRAPHITE, x, y, z - 1.65, z + 1.65, 17.1, 20.25, lo, hi)
            model.arc(art.COPPER, x, y, z - 0.45, z + 0.45, 20.14, 20.6, lo, hi)
    for i in range(5):
        a = (9 + i * 2) * step
        b = a + 1.68 * step
        # The gaps are real. Two rails carry each individually removable louvre.
        model.arc(art.SLATE, x, y, 19.9, 36.1, 18.52, 20.89, a, b, 0.25)
        for z in (23.8, 32.2):
            model.arc(art.IVORY, x, y, z - 3.78, z + 3.78, 20.72, 21.44, a + 0.012, b - 0.016, 0.14)
            model.arc(art.GRAPHITE, x, y, z - 2.87, z + 2.87, 21.37, 21.58, a + 0.055, b - 0.055)
            model.arc(art.ENERGY, x, y, z - 2.24, z + 2.24, 21.51, 21.75, a + 0.07, a + 0.104)
        model.arc(art.COPPER, x, y, 27.42, 28.58, 20.85, 21.52, a + 0.004, b - 0.004, 0.11)
    for i in range(4, 20):
        a, b = i * step, (i + 1) * step
        for z in (11.52, 44.48):
            model.arc(art.COPPER, x, y, z - 0.34, z + 0.34, 15.86, 17.31, a, b)
            if i % 4:
                model.arc(art.ENERGY, x, y, z - 0.44, z + 0.44, 16.1, 16.66, a + 0.009, b - 0.009)


def build(path):
    model = art.Model()
    # Use the same registered artwork and chassis as the original GLB.
    profile = art.trace()
    level = fleet_drive.RIGS["meridian"][-1]
    art.ring(model, profile, carrier_y=level * 2)
    art.chassis(model, profile)
    art.wheels(model, 8 * pi / 180)
    fleet_drive.emitter(model, "meridian")
    canopy(model, profile)
    colors = (
        "33587a",
        "202639",
        "d2fcfa",
        "181a29",
        "ffca52",
        "889cb0",
        "33f8bc",
        "423463",
        "62deb0",
        "ffae52",
        "252944",
        "71fff1",
        "f9e9c2",
        "726194",
    )
    palette = [(slot[0], color, *slot[2:]) for slot, color in zip(art.PALETTE, colors, strict=True)]
    palette.append(("Ceramic", "ffedc7", 0.4, 0.26))
    team = [0] * 15
    team[art.ALLOY - 1] = 164
    team[art.SLATE - 1] = 205
    team[art.IVORY - 1] = 107
    art.glb(
        model,
        path,
        title="Меридиан · Аврора",
        callsign="АВР",
        generator="RTS VOX / External Studio example",
        palette=palette,
        studio={"bearing_mm": level * 200, "fit_shell": False, "team_paint": team},
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    build(args.out)
