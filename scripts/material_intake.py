"""Audit one five-map dielectric surface and bake an isolated PG candidate.

Accept the Comfy Tatami image-to-material names or plain basecolor.png,
normal.png, height.png, roughness.png and ao.png. All work is offline.
Never install or edit a material in the game from this tool.
"""
import argparse
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import re
import struct

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter
import zstandard as zstd

if __package__:
    from . import range_materials as earth, world_pbr_pack as codec, world_files
else:
    import range_materials as earth
    import world_pbr_pack as codec
    import world_files

MAPS = ("basecolor", "normal", "height", "roughness", "ao")
CONVENTIONS = ("auto", "opengl", "directx")


def digest(raw):
    return sha256(raw).hexdigest()


def sources(folder):
    result = {}
    for kind in MAPS:
        pattern = re.compile(rf"(?:tatami_)?{kind}(?:_[0-9]+_?)?\.png", re.I)
        found = [f for f in folder.iterdir() if f.is_file() and pattern.fullmatch(f.name)]
        if len(found) != 1:
            raise ValueError(f"Expected one {kind} PNG in {folder}, got {len(found)}")
        result[kind] = found[0]
    return result


def plane(raw, name):
    """Retain the native UNORM range of 16-bit single-channel height."""
    with Image.open(BytesIO(raw)) as im:
        if im.format != "PNG" or im.width != im.height or not 64 <= im.width <= 4096:
            raise ValueError(f"Need square PNG, 64..4096, for {name}")
        depth = raw[24]  # PNG IHDR. Pillow can silently truncate RGB16.
        if im.mode == "RGB" and depth == 8:
            pixels = np.asarray(im, dtype="f") / 255.
        elif im.mode == "L" and depth == 8:
            pixels = np.asarray(im, dtype="f") / 255.
        elif im.mode in ("I;16", "I;16B", "I") and depth == 16:
            pixels = np.asarray(im, dtype="f") / 65535.
        else:
            raise ValueError(f"Unsupported channel layout for {name}: {im.mode} at {depth} bits")
    if name in MAPS[:2]:
        if pixels.ndim != 3:
            raise ValueError(f"{name} must be RGB")
    elif pixels.ndim == 3:
        if np.ptp(pixels, axis=2).max() > .005:
            raise ValueError(f"Expected grayscale {name}")
        pixels = pixels.mean(2)
    return pixels, depth


def read(folder):
    planes, records = [], {}
    for name, file in sources(folder).items():
        raw = file.read_bytes()
        field, depth = plane(raw, name)
        if planes and field.shape[:2] != planes[0].shape[:2]:
            raise ValueError(f"Unregistered dimensions for {name}")
        planes.append(field)
        records[name] = dict(file=file.name, sha256=digest(raw), depth=depth)
    return planes, records


def correlation(a, b):
    a = a - a.mean(dtype="d")
    b = b - b.mean(dtype="d")
    product = np.sqrt((a*a).mean(dtype="d") * (b*b).mean(dtype="d"))
    return round(float((a*b).mean(dtype="d") / product), 5) if product > 1e-10 else 0.


def agreement(normal, height):
    """Image rows go down. Compare interior slopes on several physical bands.

    Exclude a possible edge seam and resample coarser bands before smoothing.
    A slope that is constant across the image has no registration evidence.
    """
    n = 2*normal-1
    lengths = np.linalg.norm(n, axis=2)
    error = float(np.quantile(np.abs(lengths-1), .99))
    back = float((n[..., 2] < 0.).mean())
    if error > .13 or back > .01:
        raise ValueError(f"Invalid tangent normals: p99 length error={error:.4f}, reversed={back:.5f}")
    slopes = n[..., :2]/np.maximum(.25, n[..., 2:])
    scores = []
    for stride in (1, 2, 4):
        size = len(height)//stride
        def pool(a):
            if stride == 1:
                return a
            dim = size*stride
            return a[:dim, :dim].reshape(size, stride, size, stride).mean(axis=(1, 3))

        def smooth(a):
            return gaussian_filter(pool(a), 1.1, mode="reflect")

        dy, dx = np.gradient(smooth(height))
        zone = np.s_[4:-4, 4:-4]
        scores.append([correlation(-dx[zone], smooth(slopes[..., 0])[zone]),
                       correlation(dy[zone], smooth(slopes[..., 1])[zone])])
    x, y = np.median(scores, axis=0)
    return dict(scales_px=[1, 2, 4], xy=scores, x=float(x), y=float(y),
                normal_length_p99=round(error, 6), back_fraction=round(back, 6))


def choose(axes, convention):
    if convention not in CONVENTIONS:
        raise ValueError("Unknown normal convention")
    if axes["x"] < -.2:
        raise ValueError("Normal X opposes height. Check height polarity and X orientation")
    y = axes["y"]
    if convention == "auto":
        if axes["x"] < .16 or abs(y) < .16:
            raise ValueError(f"Weak height support. Inspect relief and specify --normal-y: {axes}")
        return "opengl" if y > 0 else "directx"
    if abs(y) > .25 and (y < 0) != (convention == "directx"):
        raise ValueError(f"Declared normal Y conflicts with height: {axes}")
    return convention

def resample(field, side):
    if len(field) == side:
        return field
    if field.ndim == 3:
        return np.stack([resample(v, side) for v in np.moveaxis(field, 2, 0)], -1)
    if len(field) == side*2:
        return field.reshape(side, 2, side, 2).mean((1, 3))
    return np.asarray(Image.fromarray(field.astype("f")).resize(
        (side, side), Image.Resampling.BOX if len(field) > side else Image.Resampling.BILINEAR))


def prepare(maps, normal_y, white_low, wrap):
    rgb, encoded, height, rough, ao = maps
    if white_low:
        height = 1.-height
    axes = agreement(encoded, height)
    convention = choose(axes, normal_y)
    normals = codec.unit(2*encoded-1)
    if convention == "directx":
        normals[..., 1] *= -1
    # Average *linear* colour and unit vectors. Keep the high-frequency
    # variance as extra specular roughness, as in the production mip chain.
    side = earth.SIDE
    rgb = codec.srgb(resample(codec.linear(rgb), side).clip(0, 1))
    v = resample(normals, side)
    length = np.linalg.norm(v, axis=2)
    variance = np.maximum(0, 1-length) / np.maximum(length, 1.e-6)
    rough = np.minimum(1, resample(rough**4, side) + .35*variance)**.25
    planes = (rgb, .5+.5*codec.unit(v), resample(height, side), rough, resample(ao, side))
    if wrap:
        # Apply the same cut to every channel, including the scalar maps.
        m = earth.close_edges(np.dstack(planes))
        planes = m[..., :3], m[..., 3:6], m[..., 6], m[..., 7], m[..., 8]
    return planes, dict(axes=axes, normal_y=convention, inverted_green=convention == "directx",
                        white_low=white_low, wrap=wrap, resolution=len(height), target=side)


def blend_detail(maps, guide, width_m):
    """Keep the original grain without inheriting broad baked illumination.

    Both sources must already share the same crop, scale and normal basis.
    Filter tangent slopes, never signed image bytes or normalized RGB colours.
    """
    base, normal, height, roughness, ao = maps
    original, bump, relief, _, _ = guide
    sigma = .038*len(height) / width_m

    def blur(a):
        return gaussian_filter(a, (sigma, sigma)+(0,)*(a.ndim-2), mode="wrap")

    def slope(a):
        v = 2*a-1
        return v[..., :2]/np.maximum(.35, v[..., 2:])

    def lightness(rgb):
        return np.log(.01 + codec.linear(rgb)@codec.LUMA)

    raw_y, new_y = lightness(original), lightness(base)
    raw_s, new_s = slope(bump), slope(normal)
    a, b = blur(raw_s), blur(new_s)
    # Verify that high-frequency registration survived both image conversions.
    hi, candidate = raw_y-blur(raw_y), new_y-blur(new_y)
    match = correlation(hi,candidate)
    alignment = correlation(a,b)
    if match < .42 or alignment < .35:
        raise ValueError(f"Unregistered material pair: grain {match}, slopes {alignment}")
    # Attenuate directional lighting in the detail image using local slopes.
    grain = hi-candidate
    edges = raw_s-a
    for axis in (0, 1):
        q = edges[..., axis]
        grain -= q*((q*grain).mean(dtype="d") / max(1e-8, (q*q).mean(dtype="d")))
    ratio = np.exp(.66*np.clip(grain, -1.1, 1.1))
    colour = codec.srgb(np.clip(codec.linear(base)*ratio[...,None], 0, 1))
    # Match broad relief at the original physical scale. Cap the gain so a
    # low-energy estimate cannot be turned into strong invented relief.
    gain = float(np.clip(np.linalg.norm(a)/max(np.linalg.norm(b),1e-6), .65, 2.5))
    wide = .65*gain*b + .35*a
    combined = wide + .18*(new_s-b) + .89*edges
    n = codec.unit(np.dstack((combined, np.ones_like(height))))
    # Centre the guide's high band and retain measured height, AO and roughness.
    fine = relief-blur(relief)
    micro = height-blur(height)
    factor = float(np.clip(micro.std()/max(fine.std(),1e-6), .33, 1.8))
    h = np.clip(height + .72*(factor*fine-micro), 0,1)
    return (colour,.5+.5*n,h,roughness,ao), dict(radius_px=round(sigma,4),
            slope_gain=round(gain,5), height_gain=round(factor,5), grain_corr=match, slope_corr=alignment)


def registered_guide(folder, records, entry):
    """Only combine the two estimates when the input and outputs are pinned."""
    if entry is None:
        raise ValueError("Source detail requires a layer with a registered original")
    path = folder.parent/"result.json"
    if not path.is_file():
        raise ValueError("Source detail requires the job result next to maps/")
    raw = path.read_bytes()
    job = json.loads(raw)
    if entry["image_sha256"] != job["input_sha256"] or any(
        job["maps"].get(k, {}).get("sha256") != v["sha256"] for k, v in records.items()
    ):
        raise ValueError("The material job and original or exported channels do not match")
    return earth.author_maps(entry), dict(job=digest(raw), colour=entry["image_sha256"],
                                          normal=entry["normal_sha256"])


def levels(blob, fmt, side, count):
    """Read only the exact checksummed KTX2 array profile used by earth.bake."""
    mips = side.bit_length()
    off = 80 + 24*mips
    dfd = codec.bc._expected_dfd(fmt, fmt == 141)
    header = codec.bc.MAGIC + struct.pack("<13I2Q", fmt, 1, side, side, 0, count, 1, mips,
                                         2, off, len(dfd), 0, 0, 0, 0)
    if blob[:80] != header or blob[off:off+len(dfd)] != dfd:
        raise ValueError("Unexpected terrain KTX header")
    data = []
    at = off + len(dfd)
    for mip in reversed(range(mips)):
        pos, size, raw = struct.unpack_from("<3Q", blob, 80 + mip*24)
        if pos != at or raw != count * max(4, side >> mip)**2 or pos + size > len(blob):
            raise ValueError("Damaged terrain mip directory")
        frame = blob[pos:pos+size]
        try:
            info = zstd.get_frame_parameters(frame)
            if info.content_size != raw or not info.has_checksum or info.dict_id:
                raise ValueError("Damaged terrain frame")
            data.append(zstd.ZstdDecompressor().decompress(frame, allow_extra_data=False))
        except zstd.ZstdError as e:
            raise ValueError("Damaged terrain content") from e
        at += size
    if at != len(blob):
        raise ValueError("Trailing terrain data")
    return data[::-1]


def replace(blob, chain, index, fmt, side, count):
    if not 0 <= index < count:
        raise ValueError("Unknown layer")
    original = levels(blob, fmt, side, count)
    changed = []
    for src, dst in zip(original, chain, strict=True):
        if len(src) != len(dst)*count:
            raise ValueError("Unexpected replacement extent")
        start = index*len(dst)
        changed.append(src[:start] + dst + src[start+len(dst):])
    result = codec.ktx((fmt, side, count), changed)
    if levels(result, fmt, side, count) != changed:
        raise ValueError("Compressed candidate does not round-trip")
    return result

def build(folder, target, *, layer, width_m, source, normal_y="auto", white_low=False,
          wrap=False, verify=False, base=earth.DEST, source_detail=False):
    if layer not in earth.GRADES or not np.isfinite(width_m) or width_m <= 0 or not source.strip():
        raise ValueError("Provide a known surface, positive width and source description")
    known = json.loads((earth.SOURCES/"sources.json").read_bytes())["materials"]
    for entry in known:
        if layer == entry["id"] and abs(width_m - entry["width_m"]) > 1e-5:
            raise ValueError(f"{layer} requires {entry['width_m']} metres per repeat")
    target, base, folder = target.resolve(), base.resolve(), folder.resolve(strict=True)
    if target in (folder, base, earth.DEST.resolve()) or target.is_relative_to(earth.DEST.resolve()):
        raise ValueError("Choose a separate output directory outside game data")
    maps, records = read(folder)
    # The studio guide is cropped through close_edges. The predicted
    # channels need the identical coordinate transform for detail transfer.
    planes, transforms = prepare(maps, normal_y, white_low, wrap or source_detail)
    if source_detail:
        original = next((entry for entry in known if entry["id"] == layer), None)
        guide, record = registered_guide(folder, records, original)
        planes, detail = blend_detail(planes, guide, width_m)
        transforms["source_detail"] = {**record, **detail}
    chains, rating = earth.encode_layer(layer, planes)
    products, original = {}, {}
    idx = list(earth.GRADES).index(layer)
    for i, channel in enumerate(earth.CHANNELS):
        filename = f"range-earth-{channel}.ktx2"
        blob = (base/filename).read_bytes()
        original[filename] = digest(blob)
        products[target/filename] = replace(blob, chains[i], idx, codec.PROFILES[i][0],
                                            earth.SIDE, len(earth.GRADES))
    report = dict(schema="earth-candidate/1", layer=layer, width_m=width_m, source=source,
                  inputs=records, conversion=transforms, original=original,
                  decoded=rating, outputs={p.name: digest(b) for p, b in products.items()},
                  tools={p.name: digest(p.read_bytes()) for p in
                         (Path(__file__), Path(earth.__file__), Path(codec.__file__))})
    products[target/"candidate.json"] = (json.dumps(report, indent=2, allow_nan=False,
                                                     sort_keys=True, ensure_ascii=False)+"\n").encode()
    if not verify:
        target.mkdir(exist_ok=True, parents=True)
        for file, raw in products.items():
            if file.exists() and file.read_bytes() != raw:
                raise ValueError(f"Different content at {file}. Choose a fresh directory")
    world_files.finish(products.items(), verify=verify)
    return report


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("folder", type=Path)
    cli.add_argument("target", type=Path)
    cli.add_argument("--layer", required=True, choices=list(earth.GRADES))
    cli.add_argument("--width-m", required=True, type=float, help="Authored metres per repeat")
    cli.add_argument("--source", required=True, help="Input provenance and rights")
    cli.add_argument("--normal-y", default="auto", choices=CONVENTIONS)
    cli.add_argument("--white-low", action="store_true", help="Invert a dark-high height field")
    cli.add_argument("--wrap", action="store_true", help="Blend matching edge strips on all maps")
    cli.add_argument("--source-detail", action="store_true",
                     help="Retain fine detail from the matching registered source. Implies --wrap")
    cli.add_argument("--base", type=Path, default=earth.DEST, help="Optional preceding candidate")
    cli.add_argument("--verify", action="store_true")
    build(**vars(cli.parse_args()))


if __name__ == "__main__":
    main()
