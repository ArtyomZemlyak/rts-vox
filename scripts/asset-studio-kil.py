"""Adapt the registered KIL livery to the four physical factories.

Usage: python scripts/asset-studio-kil.py out/kil
The directory must contain t1..t4.jsonl from the stock-surface example.
"""
import json
import runpy
import sys
from pathlib import Path


ART = Path(__file__).resolve().parents[1] / "data/asset-studio/kil"


def surfaces(path):
    with path.open(encoding="utf-8") as lines:
        return {tuple(key): finish for key, finish, *_ in map(json.loads, lines)}


def project(source, target, ink):
    # Roof heights change but the module spacing and the world axes do not.
    # Only the outermost ivory sheet is eligible; newly exposed cuts stay bare.
    roof = {}
    for (_, x, y, z, side) in target:
        if side == 2:
            roof[x, z] = max(y, roof.get((x, z), -1))
    result = {}
    for key, colors in ink.items():
        _, x, y, z, side = key
        finish = source[key]
        if side == 2 and finish == 8:
            y = roof.get((x, z))
            key = (0, x, y, z, side)
        elif side not in (4, 5) or finish != 1 or y > 11:
            continue
        if target.get(key) == finish:
            result[key] = colors
    if len(result) < 800:
        raise ValueError("KIL livery no longer aligned to roof panels")
    return result


def service_band(target, paint, tier):
    # The tall halls expose an extra row of panels above the three fans.
    # Pin all marks to intact, outward-facing team plate on the two flanks.
    if tier < 3:
        return
    for key, finish in target.items():
        _, x, y, z, side = key
        if finish != 1 or (z, side) not in ((4, 5), (55, 4)):
            continue
        row = y - (16 if tier == 3 else 18)
        if not (0 <= row < 6 and 18 <= x <= 66):
            continue
        dx = min(x - 18, 66 - x)
        if dx in (0, 14):
            color = 6 if row in (0, 5) else 2
        elif dx < 14:
            color = (2, 6, 11, 6, 11, 2)[row]
        else:
            stripe = x - row // 2 - (35 if tier == 4 else 37)
            if not (0 <= stripe < 3 * tier and stripe % 3 < 2):
                continue
            color = 8 if stripe < 3 else 9
        paint[key] = bytes([color] * 4)


def main(work):
    skin = runpy.run_path(str(Path(__file__).with_name("asset-studio-skin.py")))
    source = surfaces(work / "t1.jsonl")
    ink = skin["decode"]((work / "base.bin").read_bytes(), source)
    for tier in range(1, 5):
        target = surfaces(work / f"t{tier}.jsonl")
        paint = project(source, target, ink)
        service_band(target, paint, tier)
        data = skin["pack"](paint)
        assert skin["decode"](data, target) == paint
        (ART / f"t{tier}.bin").write_bytes(data)
        print(f"T{tier}: {len(paint)} painted faces")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
