"""Bake the registered ImageGen passes into an authored Voxel Studio map."""

from array import array
import json
import math
from pathlib import Path
import runpy
import struct
import sys
import zlib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
STUDIO = runpy.run_path(str(ROOT / "scripts/asset-studio.py"))
N = 1250  # one elevation sample per 0.8 metres
GROUND = 256
PALETTE = {6: (73, 81, 93), 7: (67, 110, 53), 8: (202, 117, 54), 10: (226, 200, 145)}


def decode(name):
    source = HERE / f"{name}-concept.png"
    return STUDIO["read_rgb"](source, N)


def luma(rgb):
    return bytes((54 * r + 183 * g + 19 * b + 128) // 256 for r, g, b in rgb)


def blur(src):
    """Separable three-tap filter. Keep sublevel precision until R16 export."""
    tmp = array("H", [0]) * len(src)
    for row in range(0, len(src), N):
        for x in range(N):
            i = row + x
            tmp[i] = src[row + max(x - 1, 0)] + 2 * src[i] + src[row + min(x + 1, N - 1)]
    return array("H", (
        tmp[max(0, i - N) if i >= N else i] + 2 * value
        + tmp[i + N if i < len(src) - N else i]
        for i, value in enumerate(tmp)
    ))


def fade(distance, half_width, shoulder):
    t = max(0., min(1., (half_width + shoulder - distance) / shoulder))
    return t * t * (3 - 2 * t)


def foundation(terrain, surfaces, cx, cz, rx, rz, h, shoulder):
    cx, cz, rx, rz, shoulder = (round(v * N / 1000) for v in (cx, cz, rx, rz, shoulder))
    for z in range(max(0, cz-rz-shoulder), min(N, cz+rz+shoulder+1)):
        for x in range(max(0, cx-rx-shoulder), min(N, cx+rx+shoulder+1)):
            distance = max(abs(x - cx) - rx, abs(z - cz) - rz)
            weight = fade(distance, 0, shoulder)
            i = x + z * N
            terrain[i] += (h - terrain[i]) * weight
            if distance <= 0:
                surfaces[i] = 7 if rx > 25 else 10


def road(terrain, surfaces, points, width, material):
    # One nearest segment per column gives a single grade at joins.
    points = [(round(x*N/1000), round(z*N/1000), y) for x,z,y in points]
    width = round(width*N/1000)
    pending = {}
    shoulder = width + 15
    for (x0, z0, h0), (x1, z1, h1) in zip(points, points[1:]):
        dx, dz = x1-x0, z1-z0
        length = dx*dx + dz*dz
        for z in range(max(0, min(z0,z1)-shoulder), min(N, max(z0,z1)+shoulder+1)):
            for x in range(max(0, min(x0,x1)-shoulder), min(N, max(x0,x1)+shoulder+1)):
                t = max(0., min(1., ((x-x0)*dx + (z-z0)*dz) / length))
                d = math.hypot(x-x0-t*dx, z-z0-t*dz)
                if d >= shoulder:
                    continue
                i = x + z*N
                if i not in pending or d < pending[i][0]:
                    pending[i] = (d, h0 + t*(h1-h0))
    for i, (distance, height) in pending.items():
        terrain[i] += (height - terrain[i]) * fade(distance, width, shoulder-width)
        if distance <= width:
            surfaces[i] = material


def city_blocks():
    filename = HERE.parent / "kamenets" / "kamenets.json"
    for asset in json.loads(filename.read_text(encoding="utf-8"))["assets"]:
        name, scale, parts = asset["id"], asset["scale"], asset["parts"]
        if name.startswith(("west-quarry", "east-quarry")):
            continue
        city_surface = name.endswith("-avenue") or name == "civic-square"
        xy_gain = 5 if city_surface else 3
        y_gain = .83 if name == "bell-tower-and-town-hall" else 1 if city_surface else 1.65
        span = [max(p["max"][axis] for p in parts) * scale for axis in (0, 2)]
        x, z = (5000 + (coord - 512) * 5 + width * (5 - xy_gain) // 2
                for coord, width in zip(asset["at"], span))

        def world(p):
            return [x + p[0] * scale * xy_gain, GROUND + round(p[1] * scale * y_gain),
                    z + p[2] * scale * xy_gain]

        for part in parts:
            lo, hi = world(part["min"]), world(part["max"])
            hi[1] = max(lo[1]+1, hi[1])
            yield {"min": lo, "max": hi, "material": part["material"]}


def quarry_blocks():
    for x, z, y in [(2500,6440,170),(7150,4100,176)]:
        yield {"min":[x-35,y,z-52],"max":[x+40,y+3,z+52],"material":"concrete"}
        for xx in (x-32,x+26):
            for zz in (z-35,z+29):
                yield {"min":[xx,y+3,zz],"max":[xx+6,y+57,zz+6],"material":"steel"}
        for lo, hi, material in [
            ((-32,55,-35),(34,61,35),"steel"), ((-30,61,-8),(104,66,8),"steel"),
            ((87,22,-3),(90,62,3),"steel"), ((81,18,-8),(97,27,8),"ore"),
        ]:
            a,b = ([p[0]+x, p[1]+y, p[2]+z] for p in (lo,hi))
            yield {"min":a,"max":b,"material":material}


def png(path, data, channels):
    def chunk(tag, payload):
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", zlib.crc32(tag+payload))

    color_type = 0 if channels == 1 else 2
    stride = N * channels
    rows = b"".join(b"\0" + data[i:i+stride] for i in range(0, len(data), stride))
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB",N,N,8,color_type,0,0,0))
                     + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def main():
    master, detail = (luma(decode(name)) for name in ("elevation", "detail"))
    paint = decode("material")
    base, secondary = blur(master), blur(detail)
    delta = [abs(base[i] - secondary[i]) / 16 for i in range(0, len(base), 19)]
    mean_delta = sum(delta) / len(delta)
    p95 = sorted(delta)[int(.95 * len(delta))]
    colors = list(PALETTE.items())
    elevation = array("f")
    surfaces = bytearray()
    accepted = 0
    for i, level in enumerate(base):
        # Broad geometry is always from the master. The edit can contribute only
        # a small, spatially registered residual on existing mountain faces.
        mapped = GROUND + (level / 16 - 72) * 2.64
        if level > 103 * 16 and N*3+3 <= i < len(base)-N*3-3 and 3 <= i % N < N-3:
            checks = (i, i-3, i+3, i-3*N, i+3*N)
            mismatch = sum(abs(secondary[j] - base[j]) for j in checks) / (5*16)
            weight = fade(mismatch, 2, 4)
            residual = max(-3., min(3., detail[i] - secondary[i]/16))
            mapped += weight * residual * 1.5
            accepted += weight > 0
        elevation.append(max(100, min(786, mapped)))
        pixel = paint[i]
        best = min(colors, key=lambda p: sum((a-b)**2 for a,b in zip(p[1], pixel)))[0]
        surfaces.append(best)

    foundation(elevation, surfaces, 500, 500, 92, 92, GROUND, 25)
    foundation(elevation, surfaces, 250, 644, 13, 9, 170, 10)
    foundation(elevation, surfaces, 715, 410, 13, 9, 176, 10)
    road(elevation, surfaces, [(414,500,256),(401,517,256),(369,544,250),(333,563,245),
                              (302,572,228),(285,593,200),(280,624,180),(250,644,170)], 4, 10)
    road(elevation, surfaces, [(585,500,256),(608,483,256),(624,456,253),(659,436,232),
                              (683,443,206),(712,435,188),(715,410,176)], 4, 10)
    road(elevation, surfaces, [(500,586,256),(505,654,258),(496,710,270),
                              (484,777,258),(500,841,252),(492,918,258),(482,999,265)], 5, 10)
    road(elevation, surfaces, [(501,415,256),(507,357,254),(488,303,260),(495,262,267),
                              (503,209,279),(513,160,301),(507,122,326),(520,84,345)], 4, 10)
    heights = array("H", (round(value) for value in elevation))
    if sys.byteorder == "big":
        heights.byteswap()
    (HERE / "elevation.r16").write_bytes(heights.tobytes())
    (HERE / "material-ids.u8").write_bytes(surfaces)
    png(HERE / "elevation-baked.png", bytes((h - 100)*255 // 686 for h in heights), 1)
    png(HERE / "materials-baked.png", b"".join(bytes(PALETTE[m]) for m in surfaces), 3)
    recipe = {
        "version": 2, "prompt": "Каменец, 1×1 км. Горы, утёсы, два карьера и центральный город.",
        "ground": GROUND, "ceiling": 832, "focus": [5000,5000], "subsoil": "rock",
        "terrain": {"cell": 8, "samples": N, "elevation": "elevation.r16", "materials": "material-ids.u8"},
        "blocks": [*city_blocks(), *quarry_blocks()],
    }
    (HERE / "kamenets-km.json").write_text(json.dumps(recipe, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"Detail registration | mean {mean_delta:.2f} | p95 {p95:.2f} | accepted {accepted} samples")
    print(f"Baked {N}×{N} samples | elevation {min(heights)}..{max(heights)} cells | {len(recipe['blocks'])} blocks")


if __name__ == "__main__":
    main()
