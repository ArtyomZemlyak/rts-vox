"""Capture the same neutral chips in the three opaque rendering paths.

Place the target on a flat 14.4 m wide and 9.6 m deep patch of natural terrain, clear of vegetation
and existing shadows. Numbers are from the game's display-referred PNG after
grading. Add --linear for a second, simultaneous reading before gas, local
exposure and tone mapping. Both are camera measurements. Neither is lux.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys

import numpy as np
from PIL import Image

if __package__:
    from .world_capture import EXE, LINEAR_STAGES, ROOT, capture_scene, path_evidence
else:
    from world_capture import EXE, LINEAR_STAGES, ROOT, capture_scene, path_evidence

LIGHTS = ("golden", "dusk", "overcast")
CHIPS = (.06, .18, .54)
OVERHEAD_CENTRE = (5660, 272, 3220)
# The overhead reference has trees between the player and the lit chips.
# The same road has an open stretch visible from all five gameplay poses.
SWEEP_CENTRE = (6256, 272, 3250)


def play_views(centre):
    """Reuse the angle and eye displacement of the surveyed game camera."""
    if __package__:
        from .range_views import PLAY_VIEWS, at_play_angle
    else:
        from range_views import PLAY_VIEWS, at_play_angle

    def anchor(key, height=None):
        return at_play_angle(key, centre, height=height)

    # Same magnification at two axial distances, then same eye at two
    # magnifications. These pairs distinguish optical depth from footprint.
    return {"close": anchor("playarmy", 128), "playarmy": anchor("playarmy"),
            "bench": anchor("bench"), "playhome": anchor("playhome"),
            "pullback": anchor("scouthome", PLAY_VIEWS["playarmy"][1][6])}


def chip_sampler(rgb, camera, centre):
    """Return original pixel samples from a level orthographic card in world dm."""
    if __package__:
        from .terrain_repeats import projection
    else:
        from terrain_repeats import projection

    h, w, _ = rgb.shape
    if len(camera) != 8 or not camera[6] > 0.:
        raise ValueError("Chips need an orthographic camera")
    x, y, z = centre
    # Project the two axes plus the elevation of the two kinds of mesh.
    # Top faces are 0.12 dm above the plane used by terrain. Never interpolate
    # between adjacent chips or count a pixel twice in the median.
    u = np.array([0., 1., 0., 0.])
    v = np.array([0., 0., 1., 0.])
    r, c = projection(camera, (w, h), x+u, y+np.array([0., 0., 0., .12]), z+v)
    pixels = np.column_stack((r, c))
    basis = pixels[1:3] - pixels[0]
    if abs(np.linalg.det(basis)) < 1.e-6:
        raise ValueError("Card is edge on")
    inverse = np.linalg.inv(basis)
    margin = np.array([4., 6.]) @ np.abs(basis)

    def sample(dx, dz):
        pos = pixels[0 if dx > 0 else 3] + np.array([dx, dz]) @ basis
        lo = np.ceil(pos-margin).astype(int)
        hi = np.floor(pos+margin).astype(int)
        if np.any(lo < 0) or np.any(hi >= (h, w)):
            raise ValueError("Card extends beyond the captured frame")
        j, i = np.mgrid[lo[0]:hi[0]+1, lo[1]:hi[1]+1]
        offsets = (np.stack((j, i), axis=-1)-pos) @ inverse
        inside = (np.abs(offsets) < [4., 6.]).all(axis=-1)
        if inside.sum() < 8:
            raise ValueError("Too few independent chip pixels at this scale")
        return rgb[j[inside], i[inside]].astype(float)

    return sample


def measure(rgb, camera=None, centre=None, *, decimals=2):
    h, w, channels = rgb.shape
    if w * 2 < 3 * h or channels != 3 or h < 256:
        raise ValueError(f"Expected a 3:2 or wider RGB capture at least 256 px high, got {rgb.shape}")

    def target(x, z):
        scale = h / 128
        cx, cy = w / 2 - x * scale, h / 2 - z * scale
        crop = rgb[round(cy-6*scale):round(cy+6*scale), round(cx-4*scale):round(cx+4*scale)]
        return crop.reshape(-1, 3).astype(float)

    if (camera is None) != (centre is None):
        raise ValueError("Provide both a camera and the centre of the card")
    pixels = target if camera is None else chip_sampler(rgb, camera, centre)

    # Rounding an HDR luminance before the logarithm makes the measured
    # energy ratio exposure-dependent, especially in the darkest chips.
    def display(value):
        return float(value) if decimals is None else round(float(value), decimals)

    def sample(x, z):
        a = pixels(x, z)
        colour = np.median(a, axis=0)
        brightness = a @ [.2126, .7152, .0722]
        return dict(pixels=len(a), rgb=colour.tolist(), y=display(np.median(brightness)),
                    spread=display(np.ptp(np.percentile(brightness, [10, 90]))))

    rows = []
    for side, z in (("lit", -24), ("shade", 24)):
        for i, reflectance in enumerate(CHIPS):
            x = i * 16 + 8
            soil, mesh = sample(x, z), sample(-x, z)
            fragment = sample(-48-x, z)
            rows.append(dict(side=side, reflectance=reflectance, terrain=soil, mesh=mesh,
                             fragment=fragment, fragment_delta_y=display(fragment["y"]-mesh["y"]),
                             fragment_delta_rgb=[a-b for a, b in zip(fragment["rgb"], mesh["rgb"])],
                             delta_y=display(soil["y"]-mesh["y"]),
                             delta_rgb=[a-b for a, b in zip(soil["rgb"], mesh["rgb"])]))
    return rows


def linear_card(rgb, camera=None, centre=None):
    """Return full-range medians and a scale-independent inter-surface gap."""
    if not np.isfinite(rgb).all():
        raise ValueError("Nonfinite HDR light card")
    rows = measure(rgb, camera, centre, decimals=None)
    for row in rows:
        y = [row[name]["y"] for name in ("terrain", "mesh", "fragment")]
        if min(y) <= 0.:
            raise ValueError("Cannot compare unlit or missing HDR samples")
        row["gap_ev"] = round(float(np.log2(max(y)/min(y))), 6)
    return dict(rows=rows, max_gap_ev=max(row["gap_ev"] for row in rows))


def linear_report(folder, route, centre, stage):
    """The perspective pose is a visual check, not an orthographic chip ROI."""
    if stage not in LINEAR_STAGES:
        raise ValueError("Expected main or composite light")
    frames, checks = {}, {}
    for key, camera in route.items():
        data = (folder / f"{key}.{stage}.rgba16f").read_bytes()
        if len(data) != 8 * 1280 * 720:
            raise ValueError(f"{key} has the wrong HDR frame size")
        frames[key] = sha256(data).hexdigest()
        rgb = np.frombuffer(data, dtype="<f2").reshape(720, 1280, 4)[:, :, :3]
        if key == "target":
            checks[key] = linear_card(rgb)
        elif key != "perspective":
            checks[key] = linear_card(rgb, camera, centre)
    return dict(frames=frames, cards=checks, stage=stage,
                format="1280x720 RGBA16F LE, top-left, tightly packed",
                units="linear exposed scene RGB, inter-surface log2(max Y / min Y) in stops")


def inspect(rows):
    warnings = []
    for path in ("terrain", "mesh", "fragment"):
        for section in (rows[:3], rows[3:]):
            lum = [row[path]["y"] for row in section]
            if any(row[path]["spread"] > 12 for row in section):
                warnings.append(f"{path} {section[0]['side']} chip may be obstructed")
            if min(np.diff(lum)) < 5:
                warnings.append(f"{path} {section[0]['side']} chip ordering or clipping")
        if rows[1][path]["y"] - rows[4][path]["y"] < 15:
            warnings.append(f"{path} light flag did not shade the target")
    return warnings


def assessment(rows, limit=None):
    """Report the worst spread between renderers for a single matching chip."""
    warnings = inspect(rows)
    def gap(row):
        samples = [row[path]["y"] for path in ("terrain", "mesh", "fragment")]
        return round(max(samples)-min(samples), 2)
    worst = max(rows, key=gap)
    peak = gap(worst)
    if limit is not None and peak > limit:
        warnings.append(f'{worst["side"]} {worst["reflectance"]} luma gap {peak} exceeds {limit}')
    return dict(rows=rows, warnings=warnings, max_gap=peak,
                worst_chip=[worst["side"], worst["reflectance"]])


def options(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scene", type=Path, default=ROOT / "data/range-proving-ground-v2.ron")
    parser.add_argument("--centre", type=int, nargs=3,
                        help="World dm. Defaults to the open road for --sweep, original target otherwise")
    parser.add_argument("--max-gap", type=float, help="Fail above this luma gap on a matched chip (0..255)")
    parser.add_argument("--zone", type=int, default=1)
    parser.add_argument("--survey", type=Path)
    parser.add_argument("--sweep", action="store_true",
                        help="Measure the same card at game pitch with matched eye and zoom pairs")
    parser.add_argument("--linear", action="store_true",
                        help="Measure unclipped chip medians in stops before and after the low dust layer")
    parser.add_argument("--path-tracing", action="store_true",
                        help="Require a live hardware path-lighting pass throughout each still route")
    parser.add_argument("--looks", choices=LIGHTS, nargs="+", default=LIGHTS)
    parser.add_argument("--out", type=Path, default=ROOT / "out/proving-ground-v2/meter")
    parser.add_argument("--exe", type=Path, default=EXE)
    args = parser.parse_args(argv)
    if args.max_gap is not None and not 0 <= args.max_gap <= 255:
        parser.error("--max-gap must be in [0, 255]")
    if args.centre is None:
        args.centre = SWEEP_CENTRE if args.sweep else OVERHEAD_CENTRE
    return args


def main():
    args = options()
    x, y, z = args.centre
    scene, exe = (p.resolve(strict=True) for p in (args.scene, args.exe))
    out = args.out.resolve()
    survey = args.survey.resolve(strict=True) if args.survey else None
    route = {"target": (x, y+220, z-1, x, y, z, 128),
             "perspective": (x+1, y+180, z-131, x, y, z, 0, 32)}
    sweep = play_views(args.centre) if args.sweep else {}
    route.update(sweep)
    report = dict(centre=args.centre, zone=args.zone, cameras=route, looks={}, max_gap_limit=args.max_gap,
                  path_tracing=args.path_tracing,
                  inputs={p.name: sha256(p.read_bytes()).hexdigest() for p in (scene, exe, survey) if p},
                  units="median display RGB and luma code values (0..255), terrain/fragment minus mesh")
    warnings = []
    for look in args.looks:
        capture_scene(scene, exe, out / look, look, route, "1280,720", zone=args.zone,
                      meter=args.centre, survey=survey, path_tracing=args.path_tracing, linear=args.linear)
        png = out / look / "target.png"
        with Image.open(png) as img:
            rows = measure(np.asarray(img.convert("RGB")))
        result = assessment(rows, args.max_gap)
        if args.path_tracing:
            log = (out / look / "capture.log").read_text(encoding="utf-8", errors="replace")
            result["path_lighting"] = path_evidence(log, len(route))
        result["images"] = {name: sha256((out / look / f"{name}.png").read_bytes()).hexdigest()
                            for name in route}
        if args.linear:
            result["linear"] = {}
            for stage in LINEAR_STAGES:
                reading = linear_report(out / look, route, args.centre, stage)
                result["linear"][stage] = reading
                for key, card in reading["cards"].items():
                    print(look, stage, key, "worst linear spread (EV)", card["max_gap_ev"])
        report["looks"][look] = result
        warnings.extend(f"{look} {issue}" for issue in result["warnings"])
        for row in rows:
            print(look, row["side"], row["reflectance"], row["terrain"]["y"],
                  row["mesh"]["y"], row["fragment"]["y"], row["delta_y"], row["fragment_delta_y"])
        for name, camera in sweep.items():
            with Image.open(out / look / f"{name}.png") as img:
                tilted = measure(np.asarray(img.convert("RGB")), camera, args.centre)
            check = assessment(tilted, args.max_gap)
            result.setdefault("sweep", {})[name] = check
            warnings.extend(f"{look} {name} {issue}" for issue in check["warnings"])
            values = [tilted[i][path]["y"] for i in (1, 4)
                      for path in ("terrain", "mesh", "fragment")]
            print(look, name, "18% lit / shade (ground, mesh, fragment)", *values)
        subprocess.run([sys.executable, "-B", str(ROOT / "scripts/image-preview.py"),
                        *(str(out / look / f"{name}.png") for name in route),
                        "--max-dimension", "960"],
                       check=True, stdout=subprocess.DEVNULL)
    (out / "meter.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    if warnings:
        raise SystemExit("\n".join(warnings))


if __name__ == "__main__":
    main()
