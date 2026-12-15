"""Build the two physical tower families and project registered ImageGen paint."""
import argparse
import math
from pathlib import Path
import runpy

studio = runpy.run_path(str(Path(__file__).with_name("asset-studio.py")))
cuboids = studio["cuboids"]
ROOT = Path(__file__).resolve().parents[1] / "data/asset-studio/turrets"

# Finish ids from the shared voxel palette.
TEAM, DARK, GLASS, BLACK, AMBER, STEEL, WHITE, ORANGE, LIGHT = 1, 2, 3, 4, 5, 6, 8, 9, 12


def foot(x, y, z, heavy, wing):
    """Octagonal plinth or a four-footed stand, with inset strip lights."""
    a, b = sorted((abs(x), z))
    if heavy:
        profile = [20, 20, 19, 19, 19, 19, 19, 19, 18, 17, 16, 15, 13, 12, 12, 12]
        band = [BLACK, DARK, STEEL, DARK, DARK, DARK, TEAM, TEAM, TEAM, DARK,
                DARK, WHITE, DARK, STEEL, BLACK, DARK]
    else:
        profile = [16, 16, 15, 15, 15, 15, 14, 13, 11, 9, 8, 8]
        band = [DARK, WHITE, TEAM, DARK, DARK, TEAM, TEAM, STEEL, WHITE, DARK, BLACK, DARK]
    color = 0
    reach = profile[y-1] - (3 if wing and y < 9 else 0)
    corner = (23 if heavy else 22) if y < 9 else (22 if heavy else 14)
    if b < reach and a+b <= min(corner, 2*reach-2):
        color = band[y-1]
        if y in (4, 5) and a < (5 if heavy else 4) and b > 9:
            color = LIGHT
        if heavy and y in (10, 11) and 2 < a < 7 and int(a) % 2:
            color = ORANGE
        if y == len(profile)-1 and a < 3:
            color = LIGHT
    # Splayed corner pods with a contrasting band on the slope.
    if heavy or wing:
        end = 14 if heavy else 10
        reach = (22 if heavy else 16) - max(0, y-5)
        if y <= end and a >= (9 if heavy else 6) and b <= reach and b-a < (10 if heavy else 7):
            if a+b < (40 if heavy else 28):
                color = BLACK if y <= 2 else WHITE
                # Break the support into two broad plates. The belt lies on
                # horizontal rows so it crosses both sloping faces intact.
                if y == 3:
                    color = DARK
                elif y in (4, 5, 7) and b-a < (8 if heavy else 6):
                    color = ORANGE
                elif y >= 9 and b-a < 2:
                    color = TEAM
                if y >= end-1 and b-a < 3:
                    color = TEAM
    elif y <= 8 and 9 <= a+b < 23-max(0, y-5) and b-a < 3:
        color = ORANGE if y in (3, 4, 5) else WHITE
    return color


def dome(x, y, z, heavy):
    """Layered visor, split porcelain cap and glass skylight."""
    if heavy:
        profile = [11, 12, 13, 14, 15, 17, 18, 18, 17, 17, 17, 17,
                   19, 19, 18, 17, 16, 15, 14, 12, 10, 8, 7, 6]
        bottom, visor, crown = 5, 12, 20
    else:
        profile = [7, 8, 9, 10, 11, 12, 11, 11, 11, 12, 12, 11, 10, 9, 7, 5, 4]
        bottom, visor, crown = 3, 9, 14
    # Keep the diagonal walls vertical while the broad faces taper.
    # A fixed diagonal intercept avoids a compound stairstep on every ring.
    a, b = sorted((abs(x), z))
    r = max(b, (a+b)/1.44)
    wall = 27 if heavy else 17
    color = 0
    if y < len(profile) and b < profile[y] and a+b <= min(wall, 2*profile[y]-2):
        if y < bottom:
            color = TEAM if y == 1 else DARK
        elif y < visor-3:
            color = WHITE if x > -2 else TEAM
        elif y < visor:
            color = BLACK
            if (y == visor-2 or heavy and y == visor-3) and x >= 2:
                color = LIGHT
            elif x < -2:
                color = TEAM if y != visor-2 or int(z) % 4 else DARK
        elif y < crown:
            color = WHITE
            if z > abs(x)*2 and r > 6:
                color = TEAM
            if x > 0 and ((1 <= z < 3) if heavy else z < 2):
                color = ORANGE
            if y == visor and abs(x) > 5 and z > 5:
                color = DARK
            if r < (11 if heavy else 7) and y >= crown-2:
                color = DARK
            if not heavy and z >= 6 and abs(x) < 5 and 9 <= y <= 13:
                # A double step echoes the tank and the service gantry.
                color = TEAM
                if int(x + 5) + abs(11 - y) in (3, 4, 7, 8):
                    color = WHITE
            if x > 3 and z < 2 and not heavy:
                color = ORANGE
        else:
            color = LIGHT if r < (5 if heavy else 3) else WHITE if y == crown else DARK
    return color


def manta(x, y, z, heavy):
    """Swept fins with inset team panels on a raised central saddle."""
    scale = 1.4 if heavy else 1
    u, v, h = x/scale, z/scale, y/scale
    color = 0
    if math.hypot(u, v) < 7+min(2, h/2) and h < 8:
        color = DARK if h < 5 else TEAM
        if 2 <= h < 3 and abs(u) < 3:
            color = LIGHT
    lead, tail = 14-0.8*v, -10+0.25*v
    if v < 15 and tail <= u <= lead and 5+v/5 <= h <= 11-v/10:
        color = TEAM if tail+1.5 <= u < lead-2 else WHITE
        if v > 13 and 8 <= h < 9:
            color = LIGHT
    if v < 6 and -10 < u < 12 and 6 <= h <= min(16, 16-u*0.4)-max(0, v-4):
        color = WHITE
        if u < -3 and v <= 3:
            color = LIGHT if v < 2 and -9 < u < -4 and h >= 15 else DARK
        elif (1 <= z < 3 if heavy else z < 2):
            color = ORANGE
        elif v > 4 and 0 <= u < 8 and int(u)%3 == 0 and 8 <= h < 11:
            color = DARK
    return color


def sculpt(tier, style, *, uncut=False):
    heavy = tier == 2
    wing = style == "manta"
    w, h, split = (48, 42, 17) if heavy else (36, 30, 13)
    size = (w, h, w)
    body = {}
    for y in range(1, h):
        for i in range(w):
            for k in range(w//2):
                x = i+0.5-w/2
                z = w/2-k-0.5
                t = y-split
                if t < 0:
                    color = foot(x, y, z, heavy, wing)
                else:
                    color = (manta if wing else dome)(x, t, z, heavy)
                    # Small glass prism and amber-backed fins, shared by both families.
                    mid, half = (9, 4) if heavy else (7, 3)
                    if x > (9 if heavy else 6) and z < half and -half <= t-mid < half:
                        color = DARK
                        if x >= w/2-2 and z < half-1 and -half+1 <= t-mid < half-1:
                            color = LIGHT if x >= w/2-1 else GLASS
                        elif x < w/2-3 and abs(t-mid+0.5) > half-1:
                            color = STEEL
                    if heavy and 10 < z < 15 and 7 <= t < 25:
                        start = -14-max(0, t-16)*0.45
                        end = -6-max(0, t-14)*0.65
                        if start <= x < end:
                            color = WHITE if z >= 13 or t > 22 else DARK
                            if x > end-2 and 11 < z < 14 and t in (17, 18, 20, 21):
                                color = AMBER
                if color:
                    for j in (k, w-1-k):
                        body[i, y, j] = color << 4 | 1
    if tier == 1 and style == "dome" and not uncut:
        mask = (ROOT / "t1/voids.bin").read_bytes()
        if len(mask) != w*h*w:
            raise ValueError("rebuild tower cuts")
        body = {p:v for p,v in body.items() if not mask[p[0]+w*(p[1]+h*p[2])]}
    return body, size


def register(body, size, samples):
    """Keep authored light bands, team identity and continuous racing stripes."""
    w, h, _ = size
    result = {}
    for p, faces in samples.items():
        x, y, z = p
        original = body[p] >> 4
        if w == 36 and z <= 11 and 13 <= x < 23 and 22 <= y <= 26:
            continue
        if original in (AMBER, LIGHT, GLASS, ORANGE) or y == 1 or z >= w//2:
            continue
        # On the sloping studio model the same patch is present in two
        # projections. Only keep substantial marks, preserving team stripes.
        for side, (main, tile) in faces.items():
            if side == 3:
                continue
            if original == WHITE and (y < 13 or (w == 48 and y < 17)):
                continue
            if original == TEAM and (y < 17 or w == 36):
                continue

            def fix(code):
                # Prevent a transverse stripe drifting into the other projection.
                if code in (9, 10) and y >= (13 if h == 30 else 17):
                    return original
                if original == WHITE:
                    if code in (1, 6, 8, 13, 14) or tile.count(code) < 2:
                        return WHITE
                    if side // 2 == 1 and w == 36:
                        return WHITE
                if code == LIGHT:
                    return original
                if original == TEAM and code in (14, 6):
                    return TEAM
                return code
            fixed = tuple(map(fix, tile))
            if original == WHITE and fixed.count(WHITE) >= 3:
                continue
            result.setdefault(p, {})[side] = fix(main), fixed
    result.update(cuboids.mirror_z(result, w))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("style", choices=("dome", "manta", "pair"))
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--paint", action="store_true")
    args = parser.parse_args()
    if args.paint and args.style != "pair":
        parser.error("the saved artwork is registered to pair only")
    if args.out.resolve() == ROOT.resolve() and not args.paint:
        parser.error("choose a separate --out directory for unpainted studies")
    staged = {}
    for tier in (1, 2):
        folder = args.out / f"t{tier}"
        style = ("dome" if tier == 1 else "manta") if args.style == "pair" else args.style
        body, size = sculpt(tier, style, uncut=True)
        staged[folder / "guide.png"] = cuboids.template(body, size)
        samples = {}
        if args.paint:
            path = ROOT / f"t{tier}/art.png"
            samples, _ = cuboids.read_paint(body, size, path, studio["read_rgb"])
            samples = register(body, size, samples)
        volume, micro = cuboids.encode(body, size, samples)
        if args.paint and tier == 1:
            roles = (ROOT / "t1/roles.locked").read_bytes()
            if len(roles)!=len(volume):
                raise ValueError("update protected gameplay roles from studio-volume")
            locked = bytes(v | 2 if r and v else v for v,r in zip(volume,roles))
            voids, info = studio["image_unit"].registered_air(
                ROOT/"t1/cuts.png", studio["read_body_rgb"], size, locked, 13)
            print("ImageGen cuts", info["removed"], "cells", [p["iou"] for p in info["planes"]])
            staged[folder / "voids.bin"] = voids
            volume = bytes(0 if hole else v for v,hole in zip(volume,voids))
        staged[folder / "surface.bin"] = bytes(v >> 4 for v in volume)
        staged[folder / "tiles.txt"] = micro.encode("ascii")
        print(tier, sum(map(bool,volume)), "cells", len(micro)//10, "tiles")
    # Validate both sheets before replacing either tier.
    for path, data in staged.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


if __name__ == "__main__":
    main()
