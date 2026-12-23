"""Publish a self-contained side-by-side inspection of decoded KTX2 layers."""
import argparse
import base64
from hashlib import sha256
import json
from pathlib import Path
import zlib

import numpy as np

if __package__:
    from . import material_intake as intake, world_files
else:
    import material_intake as intake
    import world_files

earth, codec = intake.earth, intake.codec
TITLES = {"ochre-soil":"Охристый грунт", "sandstone-beds":"Песчаник",
          "aerial_grass_rock":"Горная трава", "rocky_terrain":"Осыпь",
          "cliff_side":"Обрыв", "marble_cliff_02":"Мраморная скала",
          "withered_grass":"Сухая трава", "dry_river_pebbles":"Речная галька"}
OUT = codec.ROOT/"out/proving-ground-v2/materials/index.html"


def layer_files(folder):
    return [folder/f"range-earth-{channel}.ktx2" for channel in earth.CHANNELS]


def check(layers, expected):
    if layers != expected:
        raise ValueError("Material bundle does not match the candidate record")


def measure(fields):
    """Report the uploaded channels in texture space, after BC quantization.

    The slope correlation checks alignment only. High correlation is expected
    when height was integrated from the normals and says little about fidelity.
    """
    base, xy, props = fields
    colour = codec.linear(base[..., :3].astype("f")/255)
    y = colour @ codec.LUMA
    h = base[..., 3].astype("f")/255
    v = xy.astype("f")/127.5-1.
    z = np.sqrt(np.maximum(0., 1.-(v*v).sum(axis=2)))
    n = codec.unit(np.dstack((v, z)))
    axes = intake.agreement(.5+.5*n, h)
    degrees = np.rad2deg(np.arccos(n[..., 2].clip(0, 1)))
    rough, ao = (props[..., i].astype("f")/255 for i in (0, 1))

    def band(channel):
        return [round(float(x), 5) for x in np.percentile(channel, (5, 50, 95))]

    seams = [codec.seam_ratio(m) for m in (base[..., :3], base[..., 3], xy, props)]
    return dict(side=len(h), normal_height_xy=[axes["x"], axes["y"]],
                tilt_degrees=band(degrees), reflectance=band(y), height=band(h),
                roughness=band(rough), ao=band(ao),
                seam_max=round(float(max(seams)), 5),
                mean_y=round(float(y.mean(dtype="d")), 6),
                colour_x=intake.correlation(y, n[..., 0]),
                colour_y=intake.correlation(y, n[..., 1]))


def bundle(root, names, expected=None, *, stats=None):
    """Keep alpha and normal channels unpremultiplied and byte-exact."""
    planes = {name:[[] for _ in range(4)] for name in names}
    hashes = {}
    for i, file in enumerate(layer_files(root)):
        raw = file.read_bytes()
        hashes[file.name] = sha256(raw).hexdigest()
        fmt = codec.PROFILES[i][0]
        chain = intake.levels(raw, fmt, earth.SIDE, len(earth.GRADES))
        for name in names:
            k = list(earth.GRADES).index(name)
            for level, fields in enumerate(planes[name]):
                n = earth.SIDE >> level
                start = n*n*k
                pixels = codec.decode(chain[level][start:start+n*n], n, fmt)
                fields.append(pixels[..., :3] if i == 2 else pixels)
    if expected is not None:
        check(hashes, expected)

    if stats is not None:
        stats.update({name: [measure(f) for f in levels] for name, levels in planes.items()})

    def packet(fields):
        image = np.dstack(fields)
        if image.dtype != np.uint8 or image.shape[-1] != 9:
            raise ValueError("Expected 4 + 2 + 3 UNORM channels")
        return base64.b64encode(zlib.compress(image.tobytes(), level=4)).decode("ascii")

    return hashes, {name:[packet(fields) for fields in planes[name]] for name in names}


def build(dest, candidates, *, label, names, verify):
    entries = json.loads((earth.SOURCES/"sources.json").read_bytes())["materials"]
    scale = {r["id"]:r["width_m"] for r in entries}
    stock, proposed = {}, {}
    original, data = bundle(earth.DEST, names, stats=stock)
    choices = {}
    for root in candidates:
        meta = json.loads((root/"candidate.json").read_bytes())
        key = meta["layer"]
        if meta["schema"] != "earth-candidate/1" or key in choices or key not in data:
            raise ValueError(f"Unknown, unrequested or duplicate material {key}")
        check(meta["original"], original)
        _, altered = bundle(root, [key], meta["outputs"], stats=proposed)
        choices[key] = altered[key]
        scale[key] = meta["width_m"]
    sources = [dict(key=name, title=TITLES[name], width=scale.get(name),
                    stock=data[name], candidate=choices.get(name)) for name in names]
    raw = json.dumps(dict(label=label, layers=sources), ensure_ascii=False, allow_nan=False,
                     separators=(",", ":")).replace("<","\\u003c")
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    if template.count("/*DATA*/null") != 1:
        raise ValueError("Missing or repeated texture payload")
    page = template.replace("/*DATA*/null",raw).encode()
    report = dict(original=original, layers=list(names), candidates=list(choices),
                  percentiles=[5, 50, 95], stock=stock, proposed=proposed,
                  page=sha256(page).hexdigest())
    meta = (json.dumps(report, sort_keys=True, indent=2)+"\n").encode()
    if not verify:
        dest.parent.mkdir(parents=True, exist_ok=True)
    world_files.finish([(dest, page), (dest.with_suffix(".json"), meta)], verify=verify)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--out", type=Path, default=OUT)
    cli.add_argument("--layers", nargs="+", choices=list(earth.GRADES),
                     default=["sandstone-beds", "ochre-soil"])
    cli.add_argument("--candidate", nargs="+", type=Path, default=[])
    cli.add_argument("--label", default="Вариант")
    cli.add_argument("--verify", action="store_true")
    args = cli.parse_args()
    build(args.out, args.candidate, label=args.label, names=args.layers, verify=args.verify)
