"""Move a paused native camera at subpixel speed to measure temporal instability.

Use the same geometry, animation clock and route in both runs. These are
display-space differences and detail proxies. No step here measures FPS.
"""
import argparse
from hashlib import sha256
import json
import math
from pathlib import Path
import subprocess
import sys

import numpy as np
from PIL import Image

if __package__:
    from .world_capture import EXE, ROOT, capture_scene, control_evidence, path_evidence
    from .range_views import VIEWS, SCENE, LOOKS, PLAY_VIEWS, CUT_VIEWS
else:
    from world_capture import EXE, ROOT, capture_scene, control_evidence, path_evidence
    from range_views import VIEWS, SCENE, LOOKS, PLAY_VIEWS, CUT_VIEWS


def track(pose, height, samples, step):
    """Truck right. An orthographic scene translates left by exactly step pixels."""
    if len(pose) != 8 or not all(math.isfinite(x) for x in pose):
        raise ValueError("Expected finite eye, aim, ortho height and vertical FOV")
    a, b, c, x, y, z, span, fov = pose
    flat = math.hypot(x-a, z-c)
    if (flat < .02 or height <= 0 or span < 0 or not 20 <= fov <= 90
            or samples < 3 or not 0 < step <= 8):
        raise ValueError("Invalid pose or travel")
    # Perspective pixel distances are specified at the aim point only.
    width = span or 2 * math.hypot(flat, y-b) * math.tan(math.radians(fov/2))
    dx, dz = (c-z)/flat * width/height*step, (x-a)/flat * width/height*step
    return {f"f{i:03}": (a+i*dx, b, c+i*dz, x+i*dx, y, z+i*dz, span, fov)
            for i in range(samples)}


def metrics(frames, step, ortho):
    """Keep 3 frames resident. Compare one-pixel offsets without resampling."""
    first = prev = older = None
    residual, large, detail, drift, wrong = [], [], [], [], []
    for i, current in enumerate(frames):
        cur = np.asarray(current, dtype=np.float32)
        if cur.ndim != 2 or not np.isfinite(cur).all():
            raise ValueError("Expected finite luma frames")
        if first is None:
            first = cur
        if cur.shape != first.shape:
            raise ValueError("Different capture sizes")
        # A low temporal residual alone is easy to achieve by blurring.
        detail.append(np.abs(cur[:,1:-1] - .5*(cur[:,2:]+cur[:,:-2])).mean())
        if older is not None:
            error = np.abs(prev - .5*(older+cur))
            residual.append(error.mean())
            large.append((error > 12.).mean())
        offset = round(step*i)
        if ortho and 0 < offset < cur.shape[1]//2 and abs(offset-step*i) < 1e-6:
            drift.append(np.abs(first[:,offset:] - cur[:,:-offset]).mean())
            wrong.append(np.abs(first[:,:-offset] - cur[:,offset:]).mean())
        older, prev = prev, cur
    if not residual:
        raise ValueError("Need at least three samples")
    mean = lambda values: round(float(np.mean(values)), 5) if values else None
    if drift and mean(wrong) <= mean(drift):
        raise ValueError("No verifiable leftward displacement of the scene")
    return dict(frames=len(detail), temporal_error=mean(residual), fraction_above_12=mean(large),
                horizontal_detail=mean(detail), aligned_error=mean(drift))


def read_luma(path):
    with Image.open(path) as im:
        rgb = np.asarray(im.convert("RGB"), dtype=np.float32)
    return rgb @ np.array([.2126, .7152, .0722], dtype=np.float32)


def phase_bias(frame, period, tile=192):
    """Range of mean luma among interleaved pixel groups, in display levels.

    A missed upsample can be severe on a tree yet be nearly invisible in a
    frame-wide average. Also report full tiles at a common absolute phase.
    The values include real fine detail and gradients. Compare the same shot
    with another sampling period before attributing a peak to the renderer.
    """
    if frame.ndim != 2 or period < 2 or tile < period or tile % period:
        raise ValueError("Expected luma and a tile divisible by the sampling period")
    h, w = frame.shape
    rows, cols = h // period, w // period
    if not rows or not cols:
        raise ValueError("Image too small for this period")
    a = frame[:rows*period, :cols*period].reshape(rows, period, cols, period)
    means = a.mean(axis=(0, 2), dtype=np.float64)
    stats = dict(mean_span=float(np.ptp(means)), tile_px=tile)
    ny, nx = h // tile, w // tile
    if ny and nx:
        b = frame[:ny*tile, :nx*tile].reshape(ny, tile//period, period, nx, tile//period, period)
        spans = np.ptp(b.mean(axis=(1, 4), dtype=np.float64), axis=(1, 3))
        y, x = np.unravel_index(spans.argmax(), spans.shape)
        stats.update(p95_span=float(np.percentile(spans, 95)), peak_span=float(spans[y, x]),
                     peak_xy=[int(x)*tile, int(y)*tile])
    return stats


def sampling_grid(frame):
    return {str(n): phase_bias(frame, n) for n in (2, 3)}


def inner(frame):
    # Exclude two-percent margins (vignette and edge filtering).
    h, w = (max(1, n//50) for n in frame.shape)
    return frame[h:-h, w:-w]


def luma(folder, names):
    for name in names:
        yield inner(read_luma(folder / f"{name}.png"))


def fidelity(frame, high):
    """Compare native image to a 2x2 box average at the same camera pose.

    Both inputs are post-tonemap luma. A large Laplacian alone may simply
    indicate noise. Report its alignment to actual high-res edges as well.
    """
    h, w = frame.shape
    if high.shape != (2*h, 2*w) or min(h, w) < 8:
        raise ValueError("Reference must have exactly double the width and height")
    target = inner(high.reshape(h, 2, w, 2).mean(axis=(1,3)))
    frame = inner(frame)

    def detail(img):
        return (img[1:-1,1:-1] - .25*(img[1:-1,2:] + img[1:-1,:-2] +
                                      img[2:,1:-1] + img[:-2,1:-1]))

    def rms(img):
        return math.sqrt(float(np.mean(img*img, dtype=np.float64)))

    a, b = detail(frame), detail(target)
    scale, norm = rms(a), rms(b)
    return dict(luma_error=round(float(np.abs(frame - target).mean()), 5),
                detail_error=round(rms(a - b), 5),
                detail_ratio=round(scale/norm, 5) if norm > 1e-6 else None,
                detail_cosine=round(float(np.mean(a*b, dtype=np.float64)) / (scale*norm), 5)
                if scale*norm > 1e-6 else None)


def stopped_metrics(frames):
    """Include the transition from the last moving pose to its first repeat.

    Compare absolute luma differences both per pixel and after taking signed
    averages over 4x4 and 16x16 areas. Rapid local noise and coherent pulses
    need different fixes. No motion compensation is valid in this section.
    """
    previous = None
    samples = []

    def area(delta, edge):
        h, w = (n // edge for n in delta.shape)
        cells = delta[:h*edge, :w*edge].reshape(h, edge, w, edge)
        return float(np.abs(cells.mean(axis=(1, 3))).mean())

    for frame in frames:
        y = np.asarray(frame, dtype=np.float32)
        if y.ndim != 2 or min(y.shape) < 16 or not np.isfinite(y).all():
            raise ValueError("Expected finite 2D luma at least 16x16")
        if previous is not None:
            if y.shape != previous.shape:
                raise ValueError("Different capture sizes")
            delta = y - previous
            change = np.abs(delta)
            samples.append(dict(mean=float(change.mean()), p95=float(np.percentile(change, 95)),
                                fraction_ge8=float((change >= 8.).mean()),
                                area4=area(delta, 4), area16=area(delta, 16)))
        previous = y
    if not samples:
        raise ValueError("Stopping requires repeated poses")
    return dict(pairs=len(samples), first=samples[0],
                median={k: float(np.median([s[k] for s in samples])) for k in samples[0]},
                worst={k: max(s[k] for s in samples) for k in samples[0]})


def sweep(pose, height, samples, step, hold):
    moving = track(pose, height, samples, step)
    last = next(reversed(moving))
    shutter = {f"h{i:03}": moving[last] for i in range(hold)}
    return {**moving, **shutter}, list(moving), [last, *shutter]


def verified_route(folder, count, paths):
    log = (folder/"capture.log").read_text(encoding="utf-8", errors="replace")
    check = path_evidence if paths else control_evidence
    return check(log, count)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT / "out/proving-ground-v2/motion")
    parser.add_argument("--scene", type=Path, default=SCENE)
    parser.add_argument("--survey", type=Path)
    parser.add_argument("--exe", type=Path, default=EXE)
    parser.add_argument("--look", choices=LOOKS, default="golden")
    parser.add_argument("--zone", type=int, default=1)
    parser.add_argument("--dimensions", default="1920,1080")
    parser.add_argument("--samples", type=int, choices=range(5, 65), default=17, metavar="5..64")
    parser.add_argument("--step", type=float, default=.25)
    parser.add_argument("--with-reference", action="store_true",
                        help="Also capture the initial frame at twice the width and height")
    views = {**CUT_VIEWS, **PLAY_VIEWS, **VIEWS}
    parser.add_argument("--view", choices=views, default="basin")
    parser.add_argument("--hold", type=int, choices=range(65), default=0, metavar="0..64",
                        help="Measure the stationary tail separately, including the first repeat")
    parser.add_argument("--path-tracing", action="store_true",
                        help="Require a verified hybrid lighting pass throughout every capture")
    parser.add_argument("--pose", type=float, nargs=8, help="Override the named view for another map")
    parser.add_argument("--aa", nargs="+", choices=("spatial", "temporal"), default=["spatial", "temporal"])
    args = parser.parse_args(argv)
    out = args.out.resolve()
    scene, exe = (p.resolve(strict=True) for p in (args.scene, args.exe))
    survey = args.survey.resolve(strict=True) if args.survey else None
    pose = args.pose or views[args.view][1]
    w, h = map(int, args.dimensions.split(","))
    if not (320 <= w <= 8192 and 180 <= h <= 8192):
        parser.error("Expected WIDTH,HEIGHT")
    route, moving, stopped = sweep(pose, h, args.samples, args.step, args.hold)
    report = dict(cameras=route, dimensions=[w,h], step_px=args.step, ortho=pose[6]>0, look=args.look,
                  zone=args.zone, hold=args.hold, path_tracing=args.path_tracing,
                  inputs={p.name: sha256(p.read_bytes()).hexdigest()
                                          for p in (scene, exe, survey) if p}, measurements={})
    high = None
    if args.with_reference:
        if w > 4096 or h > 4096:
            parser.error("Reference would exceed 8192 pixels per axis")
        # Settle the same view for the same 32 frames as the first travel sample.
        capture_scene(scene, exe, out/"reference", args.look, {"first":pose, "hold":pose},
                      f"{2*w},{2*h}", zone=args.zone, survey=survey, interval=1,
                      path_tracing=args.path_tracing)
        if args.hold or args.path_tracing:
            verified_route(out/"reference", 2, args.path_tracing)
        high = read_luma(out/"reference"/"first.png")
        report["reference"] = dict(aa="spatial", dimensions=[2*w,2*h], grid=sampling_grid(high))
    for aa in dict.fromkeys(args.aa):
        folder = out / aa
        capture_scene(scene, exe, folder, args.look, route, args.dimensions,
                      zone=args.zone, survey=survey, interval=1, aa=aa,
                      path_tracing=args.path_tracing)
        result = metrics(luma(folder, moving), args.step, pose[6]>0)
        if args.hold:
            result["stopped"] = stopped_metrics(luma(folder, stopped))
        if args.hold or args.path_tracing:
            proof = verified_route(folder, len(route), args.path_tracing)
            result["terrain_views"] = len(route)
            if args.path_tracing:
                result["path_pass"] = proof
        first = read_luma(folder/"f000.png")
        result["grid"] = sampling_grid(first)
        if high is not None:
            result.update(fidelity(first, high))
        report["measurements"][aa] = result
        print(aa, result, flush=True)
        subprocess.run([sys.executable, "-B", str(ROOT / "scripts/image-preview.py"),
                        *(str(folder / f"{key}.png") for key in route),
                        "--max-dimension", "1100"], check=True, stdout=subprocess.DEVNULL)
    (out/"motion.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
