"""Build the proving ground water study from the actual tick-zero liquid cells.

The game does not load this experiment. Run landscape-sample --water once
per physical scene. A stored export can be reused with --cells if unchanged.
"""
import argparse
import base64
from hashlib import sha256
import json
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
import zlib

import numpy as np
from scipy.ndimage import distance_transform_edt, gaussian_filter

if __package__:
    from . import material_intake, proving_ground as pg, world_files, world_survey as ws
else:
    import material_intake
    import proving_ground as pg
    import world_files
    import world_survey as ws

OUT = pg.OUTPUT / "water"
TITLES = ["Восточный пруд", "Карьер", "Заводь", "Дождевая лужа", "Верхняя лужа"]


def pack(values):
    return base64.b64encode(zlib.compress(values.tobytes(), level=6)).decode("ascii")


def water(raw, key):
    if len(raw) < 32 or (len(raw)-32)%16:
        raise ValueError("Truncated liquid cells")
    magic, source, sx, sy, sz, units = struct.unpack_from("<8sQ4I", raw)
    if magic != b"RTSWATR1" or source != key or not units:
        raise ValueError("Unknown format or another scene")
    data = np.frombuffer(raw, "<u4", offset=32).reshape(-1,4)
    if not len(data) or np.any(data[:, :3] >= [sx,sy,sz]) or np.any(data[:, 3] != units):
        raise ValueError("Need full cells at authored positions")
    if len(np.unique(data[:, :3], axis=0)) != len(data):
        raise ValueError("Duplicate liquid cell")
    return data[:, :3].astype("i")


def sample_basins(field, cells):
    x,y,z = cells.T
    covered = np.zeros(len(x), bool)
    for title, basin in zip(TITLES, pg.BASINS, strict=True):
        (l,t,r,b), plane, cuts = basin
        owned = (x>=l) & (x<r) & (z>=t) & (z<b)
        if np.any(covered & owned) or not owned.any():
            raise ValueError(f"{title} missing or duplicated")
        covered |= owned
        # Include a collar of land for shadows and transient wetness.
        pad = 14
        l,t,r,b = l-pad,t-pad,r+pad,b+pad
        relief = np.asarray([[pg.surface_y(field,px,pz)-plane for px in range(l,r)]
                             for pz in range(t,b)], dtype="i")
        depth = np.zeros_like(relief)
        zz,xx = z[owned]-t, x[owned]-l
        np.add.at(depth, (zz, xx), 1)
        if np.any(y[owned] >= plane) or np.any(y[owned] < plane-depth[zz, xx]):
            raise ValueError(f"{title} must have continuous columns below the surface")
        inside = np.s_[pad:-pad,pad:-pad]
        if not np.array_equal(depth[inside], np.maximum(-relief[inside],0)) or depth.max()!=cuts[-1]:
            raise ValueError(f"Native depth disagrees with terrain at {title}")
        # A constant fill plane and an unambiguous footprint are necessary
        # for the study. Only the displayed soil profile is smoothed.
        if depth.max() > 255:
            raise ValueError("Study expects shallow water under 25.6 metres")
        deep = np.unravel_index(depth.argmax(),depth.shape)
        margin = distance_transform_edt(depth>0)
        iz, ix = np.indices(depth.shape)
        distance = np.hypot(iz-deep[0], ix-deep[1])
        band = (margin>=3) & (margin<=6)
        q = np.where(band if band.any() else depth>0, distance / (1.+depth), -1)
        rim = np.unravel_index(np.argmax(q), q.shape)
        height = gaussian_filter(relief.astype("f"), 1.65)
        land = (height*10.).round().clip(-32767,32767).astype("<i2")
        grid = dict(nx=r-l, nz=b-t, x=l, z=t, level=plane, wet=int(np.count_nonzero(depth)),
                    litres=int(depth.sum()), max_dm=int(depth.max()),
                    deep=[int(v) for v in deep[::-1]], rim=[int(v) for v in rim[::-1]])
        yield dict(title=title, **grid, depth=pack(depth.astype("u1")), land=pack(land))
    if not covered.all():
        raise ValueError("Unaccounted native liquid cells")

def gravel():
    earth = material_intake.earth
    names = ("dry_river_pebbles", "ochre-soil", "withered_grass")
    maps = {}
    level = 1
    n = earth.SIDE >> level
    for i, key in enumerate(("color", "normal")):
        blob = (earth.DEST/f"range-earth-{key}.ktx2").read_bytes()
        fmt = earth.codec.PROFILES[i][0]
        chain = material_intake.levels(blob, fmt, earth.SIDE, len(earth.GRADES))
        images = []
        for name in names:
            k = list(earth.GRADES).index(name)
            images.append(earth.codec.decode(chain[level][n*n*k:n*n*(k+1)], n, fmt))
        maps[key] = pack(np.stack(images))
    return dict(size=n, **maps)


def sky():
    # The same Kloofendal sky the game samples for this map. Filter out
    # sub-degree highlights, leaving the sun to the interactive light.
    raw = (material_intake.earth.DEST/"range-sky.bin").read_bytes()
    rg = np.frombuffer(raw, "u1").reshape(256, 4, 1024, 4, 2)
    return pack(np.rint(rg.mean((1, 3))).astype("u1"))


def build(dest, path, *, verify=False, exe=None):
    key = ws.sample(pg.MAP, exe).key
    scene = pg.MAP.read_bytes()
    field = scene.split(b'packed: "',1)[1].split(b'"',1)[0].decode("ascii")
    if len(field) != 4*(pg.SIDE//pg.CELL)**2:
        raise ValueError("Unexpected terrain dimensions")
    with TemporaryDirectory() as work:
        if path is None:
            path = Path(work)/"water.bin"
            subprocess.run([ws.sampler(exe), pg.MAP, "--water", path], check=True)
        raw = path.read_bytes()
    cells = water(raw, key)
    basins = list(sample_basins(field, cells))
    assets = material_intake.earth.DEST
    sources = [Path(__file__).with_suffix(suffix) for suffix in (".html", ".frag")]
    sources += [Path(__file__).with_name("water_waves.js")]
    sources += [assets/name for name in ("range-earth-color.ktx2", "range-earth-normal.ktx2", "range-sky.bin")]
    inputs = {p.name: sha256(p.read_bytes()).hexdigest() for p in sources}
    meta = dict(scene=sha256(scene).hexdigest(), key=f"{key:016x}", water=sha256(raw).hexdigest(),
                inputs=inputs,
                cells=len(cells), basins=[{k:v for k,v in b.items() if k not in ("land","depth")}
                                          for b in basins])
    html = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    sim = Path(__file__).with_name("water_waves.js").read_text(encoding="utf-8")
    frag = Path(__file__).with_suffix(".frag").read_text(encoding="utf-8")
    if any(html.count(tag) != 1 for tag in ("/*MODEL*/", "/*DATA*/null", "/*FRAGMENT*/")):
        raise ValueError("Water lab template mismatch")
    content = json.dumps(dict(basins=basins, gravel=gravel(), sky=sky()), separators=(",",":"),
                         ensure_ascii=False).replace("<","\\u003c")
    page = (html.replace("/*MODEL*/", sim).replace("/*FRAGMENT*/", frag)
            .replace("/*DATA*/null", content).encode())
    meta["page"] = sha256(page).hexdigest()
    if not verify:
        dest.mkdir(parents=True,exist_ok=True)
    report = (json.dumps(meta, ensure_ascii=False, sort_keys=True, indent=2)+"\n").encode()
    world_files.finish([(dest/"index.html", page), (dest/"water.json", report)], verify=verify)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--out", type=Path, default=OUT)
    cli.add_argument("--sampler", type=Path)
    cli.add_argument("--cells", type=Path)
    cli.add_argument("--verify", action="store_true")
    args = cli.parse_args()
    build(args.out, args.cells, verify=args.verify, exe=args.sampler)
