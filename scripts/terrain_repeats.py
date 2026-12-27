"""Look for tiling in a clear, visible patch of a native map capture.

Positions and distances are world decimetres. Rectify the image to the survey
surface before testing offsets. Overhangs, trees, water and hidden ground are
NOT covered by this model. Use the same clear rectangle in both captures.
For an outlying cliff, --wall uses screen pixels, with no reprojection.
For a visible map edge, --edge z0 4160 5072 compares SDR luma in 2 m spans.
The camera is eye XYZ, aim XYZ, orthographic height (0 for perspective), FOV.
"""
import argparse
import hashlib
import json
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter, map_coordinates
from scipy.signal import fftconvolve

if __package__:
    from . import world_survey as survey
else:
    import world_survey as survey


def unpack(raw):
    if len(raw) < survey.HEADER.size:
        raise ValueError("Truncated header")
    magic, width, length, pitch, count, rx, rz, _, digest, *_ = survey.HEADER.unpack_from(raw)
    if (magic, count) not in ((b"RTSVGS05", 14), (b"RTSVGS06", 16), (b"RTSVGS07", 18), (b"RTSVGS08", 22), (b"RTSVGS09", 23)) or rx or rz:
        raise ValueError("Expected an unshifted V05, V06, V07, V08 or V09 survey")
    if pitch != survey.PITCH or min(width, length) < pitch or width % pitch or length % pitch:
        raise ValueError("Invalid survey grid")
    shape = count, length // pitch, width // pitch, 4
    if len(raw) != survey.HEADER.size + count * shape[1] * shape[2] * 4:
        raise ValueError("Survey dimensions disagree with payload")
    if survey.checksum(raw[:40], raw[48:]) != digest:
        raise ValueError("Survey checksum mismatch")
    return np.frombuffer(raw, "u1", offset=survey.HEADER.size).reshape(shape)


def projected_pixels(camera, size, x, y, z):
    """Project unbounded points. The caller clips depth and pixel coordinates."""
    if len(camera) != 8 or not np.isfinite(camera).all():
        raise ValueError("Expected eight finite camera parameters")
    eye = np.array(camera[:3], dtype=float)
    view = np.asarray(camera[3:6]) - eye
    height, fov = camera[6:]
    if height < 0 or not 0 < fov < 180 or np.hypot(view[0], view[2]) < 1.e-6:
        raise ValueError("Invalid projection or ambiguous camera up vector")
    view /= np.linalg.norm(view)
    right = np.cross(view, [0., 1., 0.])
    right /= np.linalg.norm(right)
    up = np.cross(right, view)
    delta = (x-eye[0], y-eye[1], z-eye[2])

    def dot(v):
        return sum(a*b for a, b in zip(delta, v))

    depth = dot(view)
    pixels = (size[1] / height if height else
              .5*size[1] / np.tan(.5*np.deg2rad(fov)) / np.where(depth > 0, depth, 1.))
    row = .5*(size[1]-1) - pixels*dot(up)
    col = .5*(size[0]-1) + pixels*dot(right)
    return row, col, depth


def projection(camera, size, x, y, z):
    row, col, depth = projected_pixels(camera, size, x, y, z)
    if np.any(depth <= 0):
        raise ValueError("Patch behind camera")
    if np.any((row < 0) | (col < 0) | (row > size[1]-1) | (col > size[0]-1)):
        raise ValueError("Rectangle extends beyond the captured frame")
    return row, col


def repeat(field, step, radius):
    """High-pass then measure normalized correlation only over real overlap."""
    if (field.ndim != 2 or not np.isfinite(field).all() or step not in (1, 2, 3, 4)
            or not np.isfinite(radius) or radius <= 0):
        raise ValueError("Expected a finite field and positive distances")
    m, n = field.shape
    lag = min(min(m, n)//3, int(200/step))
    if lag * step < 24:
        raise ValueError("Insufficient independent samples")
    if max(m, n) > 1024:
        raise ValueError('Reduce the rectangle to at most 1024 samples per axis')
    signal = np.asarray(field, dtype=np.float64)
    signal = signal - gaussian_filter(signal, radius/step)
    rms = float(np.sqrt(np.mean(signal**2)))
    if rms < 1.e-5:
        return dict(rms=0., axes={}, peaks=[], shingle={})

    numerator = fftconvolve(signal, signal[::-1, ::-1], mode="full")
    integral = np.pad((signal*signal).cumsum(0).cumsum(1), ((1, 0), (1, 0)))
    dz, dx = np.mgrid[-lag:lag+1, -lag:lag+1]
    aa, bb = np.maximum(0, dz), np.maximum(0, dx)
    cc, dd = np.minimum(m, m+dz), np.minimum(n, n+dx)
    energy = integral[cc, dd] - integral[aa, dd] - integral[cc, bb] + integral[aa, bb]
    norm = np.sqrt(np.maximum(0., energy*energy[::-1, ::-1]))
    values = numerator[m-1+dz, n-1+dx]/np.maximum(norm, 1.e-12)
    values = np.clip(values, -1., 1.)

    # Nominal world periods (rotated or displaced layers can have off-axis peaks).
    axes = {}
    for period in (20, 22, 33, 40, 101, 132, 150):
        off = period/step
        if off <= lag and off.is_integer():
            i = lag+int(off)
            axes[period] = [round(float(values[a, b]), 4) for a, b in [(lag, i), (i, lag)]]
    x, z = step*dx, step*dz
    dist = np.hypot(x, z)
    valid = (dist >= max(18, radius)) & (dist <= lag*step) & ((x > 0) | ((x == 0) & (z > 0)))
    # A pure rotation can hide an axial repeat. Also report the strongest
    # translation at any angle around the two nominal shingle periods in dm.
    shingle = {}
    for period, half_width in ((20, 2), (33, 3)):
        if period + half_width > lag*step or period - half_width < radius:
            continue
        band = valid & (np.abs(dist - period) <= half_width)
        if band.any():
            j, i = np.unravel_index(np.argmax(np.where(band, values, -np.inf)), valid.shape)
            shingle[period] = [int(x[j, i]), int(z[j, i]), round(float(values[j, i]), 4)]
    peaks = []
    for _ in range(4):
        if not valid.any():
            break
        j, i = np.unravel_index(np.argmax(np.where(valid, values, -np.inf)), valid.shape)
        peaks.append([int(x[j, i]), int(z[j, i]), round(float(values[j, i]), 4)])
        valid &= np.hypot(x-x[j, i], z-z[j, i]) > max(7., radius*.65)
    return dict(rms=round(rms, 4), axes=axes, peaks=peaks, shingle=shingle)


def analyze(image, layers, camera, rect, step=2):
    x0, z0, x1, z1 = rect
    cell = survey.PITCH
    n, m = layers.shape[1:3]
    if not (1 <= step <= 4 and 0 <= x0 < x1 <= m*cell and 0 <= z0 < z1 <= n*cell):
        raise ValueError("Check rectangle and sampling pitch")
    if max(x1-x0, z1-z0) > 1024*step:
        raise ValueError("Select a smaller area (1024 samples per axis maximum)")
    z, x = np.mgrid[z0:z1:step, x0:x1:step].astype("f")

    def surface(a):
        return map_coordinates(a, (z/cell-.5, x/cell-.5), order=1, mode="nearest", output="f")

    heights = layers[0, :, :, 2].astype("f") + 256*layers[0, :, :, 3].astype("f")
    uv = projection(camera, image.size, x, surface(heights), z)
    rgb = np.asarray(image.convert("RGB")).transpose(2, 0, 1)
    r, g, b = [map_coordinates(c, uv, order=1, output="f") for c in rgb]
    fields = dict(brightness=.24*r+.68*g+.08*b, green_minus_red=g-r,
                  grass=surface(layers[2, :, :, 0]), stone=surface(layers[2, :, :, 1]),
                  moisture=surface(layers[2, :, :, 2]), elevation=surface(heights))
    result = {k: {"fine": repeat(a, step, 10), "broad": repeat(a, step, 32)}
              for k, a in fields.items()}
    # A shorter high-pass is sensitive to individual pebbles. It provides
    # a contrast control alongside the annular peaks at 2 and 3.3 metres.
    result["brightness"]["micro"] = repeat(fields["brightness"], step, 5)
    return result


def band_profile(samples, radius=8):
    """High-pass each column, measure repeating bands in image pixels.

    Average over available neighbours only. Cropped borders never see the
    opposite end of the wall. Normalize using the two overlapping windows.
    """
    a = np.asarray(samples, dtype=np.float64)
    if a.ndim != 2 or not (32 <= min(a.shape) <= max(a.shape) <= 1024):
        raise ValueError("Select 32 to 1024 pixels per wall axis")
    rows = a.shape[0]
    y = np.arange(rows)
    low = np.maximum(0, y-radius)
    high = np.minimum(rows, y+radius+1)
    sums = np.vstack((np.zeros((1, a.shape[1])), a.cumsum(axis=0)))
    signal = a - (sums[high]-sums[low]) / (high-low)[:, None]
    energy = np.r_[0., np.sum(signal*signal, axis=1).cumsum()]
    rms = np.sqrt(energy[-1]/signal.size)
    if rms < 1.e-6:
        return dict(rms=0., peaks=[])
    # Sum per-column correlations, zero-padded to prevent circular shifts.
    # A row mean alone can cancel a real repeating bed with a variable dip.
    spectrum = np.fft.rfft(signal, n=2*rows, axis=0)
    power = np.sum(spectrum.real**2 + spectrum.imag**2, axis=1)
    cov = np.fft.irfft(power, n=2*rows)
    k = np.arange(rows//2)
    denom = np.sqrt(energy[rows-k] * (energy[-1]-energy[k]))
    profile = np.divide(cov[k], denom, out=np.zeros_like(denom), where=denom > 1.e-8)
    peaks = sorted((i for i in range(4, len(k)-1)
                    if profile[i] > 1.e-6 and profile[i-1] < profile[i] > profile[i+1]),
                   key=lambda i: -profile[i])
    return dict(rms=round(float(rms), 4),
                peaks=[dict(period_px=i, correlation=round(float(profile[i]), 4))
                       for i in peaks[:5]])


def texture_axes(samples, steps=(1, 3, 7)):
    """Screen-space structure tensor, using centred differences inside the crop.

    Coherence is dimensionless. The long axis follows a stripe, not its
    gradient. A constant or isotropic patch has no preferred direction.
    Perspective and cast shadows also align edges, so compare matched views.
    """
    a = np.asarray(samples, dtype=np.float64)
    if a.ndim != 2 or not a.size or not np.isfinite(a).all():
        raise ValueError("Expected finite brightness samples")
    result = []
    for k in steps:
        if not isinstance(k, (int, np.integer)) or k < 1 or 2*k >= min(a.shape):
            raise ValueError("Difference kernel exceeds the crop")
        dx = a[k:-k, 2*k:] - a[k:-k, :-2*k]
        dy = a[2*k:, k:-k] - a[:-2*k, k:-k]
        x, y = np.mean(dx*dx), np.mean(dy*dy)
        cross = 2*np.mean(dx*dy)
        total = x+y
        anisotropy = 0. if total < 1.e-10 else min(1., np.hypot(x-y, cross)/total)
        angle = None
        if anisotropy >= 1.e-4:
            angle = round(float(90. + .5*np.degrees(np.arctan2(cross, x-y))), 2) % 180.
        result.append(dict(radius_px=int(k), coherence=round(float(anisotropy), 4),
                           axis_degrees=angle, contrast=round(float(np.sqrt(total/2)), 3)))
    return result


def wall_bands(image, rect):
    """Use a screen-space rectangle for a cliff outside the playable survey."""
    x0, y0, x1, y1 = rect
    if not (0 <= x0 < x1 <= image.width and 0 <= y0 < y1 <= image.height
            and 32 <= x1-x0 <= 1024 and 32 <= y1-y0 <= 1024):
        raise ValueError("Check screen rectangle and select 32 to 1024 pixels per axis")
    r, g, b = np.asarray(image.crop(rect).convert("RGB"), dtype=np.float64).transpose(2, 0, 1)
    brightness = .24*r+.68*g+.08*b
    return dict(texture_axes=texture_axes(brightness),
                vertical_shift=band_profile(brightness),
                horizontal_shift=band_profile(brightness.T))


def edge_samples(layers, side, start, stop, step):
    """Paired transects in dm. Positive distances point into the field.

    Use the same height grids as the light baker. Like --rect this models
    bare ground, with bilinear (not depth-buffer) heights. Users must check
    the chosen strip visually for occluders.
    """
    if __package__:
        from .terrain_horizon import Relief
    else:
        from terrain_horizon import Relief
    if side not in ("x0", "x1", "z0", "z1"):
        raise ValueError("Select x0, x1, z0 or z1")
    n, m = layers.shape[1:3]
    if n < 48 or m < 2 or layers.shape[0] < 14:
        raise ValueError("The exterior survey strip is missing")
    width, length = m*survey.PITCH, n*survey.PITCH
    along, depth = (width, length) if side.startswith("z") else (length, width)
    if not (1 <= step <= 4 and 0 <= start < stop <= along and 16*step <= stop-start <= 1024*step):
        raise ValueError("Pick a visible interval of 16 to 1024 samples")
    tangent = np.arange(start, stop, step, dtype=float)
    distance = np.arange(-50., 51., 20.)[:, None]
    run = distance if side.endswith("0") else depth-distance
    a, b = np.broadcast_arrays(tangent, run)
    x, z = (a, b) if side.startswith("z") else (b, a)

    def decode(index, low):
        plane = layers[index].astype("f")
        return plane[:, :, low] + 256*plane[:, :, low+1]

    outer = decode(11, 0)
    ridge = survey.terrain_crags.decode(layers[18:22], outer) if len(layers) >= 22 else None
    relief = Relief(decode(0, 2), outer, decode(13, 0), ridge)
    y = relief.at(x/survey.PITCH, z/survey.PITCH)
    return x, y, z


def edge_metrics(luma):
    """Compare the jump across the join to four equal adjacent spans."""
    if (luma.ndim != 2 or luma.shape[0] != 6 or luma.shape[1] < 16
            or not np.isfinite(luma).all()):
        raise ValueError("Expected six finite samples along each of at least 16 transects")
    delta = np.diff(luma.astype(float), axis=0)
    centre = delta[2]
    flank = delta[[0, 1, 3, 4]]
    return dict(transects=int(len(centre)), offsets_dm=[-50, -30, -10, 10, 30, 50],
                luma_medians=np.round(np.median(luma, axis=1), 2).tolist(),
                signed_jump=round(float(np.median(centre)), 3),
                flank_jump=round(float(np.median(flank)), 3),
                abs_jump=round(float(np.median(np.abs(centre))), 3),
                abs_flank=round(float(np.median(np.abs(flank))), 3),
                residual=round(float(np.median(centre-np.median(flank, axis=0))), 3))


def edge_profile(image, layers, camera, side, start, stop, step=4):
    if camera[6] != 0:
        raise ValueError("The orthographic view deliberately marks the playable edge")
    xyz = edge_samples(layers, side, start, stop, step)
    uv = projection(camera, image.size, *xyz)
    # Do not silently include transects that fold back on screen or whose
    # centre pair falls inside one pixel. Record the retained sample count.
    diff = np.diff(np.asarray(uv), axis=1)
    chord = diff.sum(axis=1, keepdims=True)
    visible = ((diff*chord).sum(axis=0) > 0).all(axis=0) & ((diff[:, 2]**2).sum(axis=0) >= 1.)
    if np.count_nonzero(visible) < max(16, .75*len(visible)):
        raise ValueError("Choose a steeper or closer camera to see both sides of the strip")
    rgb = np.asarray(image.convert("RGB"))
    luma = sum(w*map_coordinates(rgb[:, :, i], uv, output="f", order=1)
               for i, w in enumerate((.2126, .7152, .0722)))
    return dict(candidates=int(len(visible)), **edge_metrics(luma[:, visible]))


def checked_camera(image, survey_hash, image_hash, manual=None):
    """Read an unambiguous pose, rejecting stale neighbours and mismatched packs."""
    path = image.with_suffix(".view.json")
    if path.is_file():
        record = json.loads(path.read_bytes())
        if record["image_sha256"] != image_hash or record["survey_sha256"] != survey_hash:
            raise ValueError("Capture and survey do not match the recorded hashes")
        saved = record["camera"]
        if saved is not None:
            if manual is not None and list(manual) != saved:
                raise ValueError("Manual camera conflicts with the capture record")
            return saved
    if manual is None:
        raise ValueError("No fixed pose found. Supply --camera or use world_build with --views or --camera")
    return manual


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("survey", type=Path)
    parser.add_argument("--camera", type=float, nargs=8)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--rect", type=int, nargs=4, metavar=("X0", "Z0", "X1", "Z1"))
    mode.add_argument("--wall", type=int, nargs=4, metavar=("LEFT", "TOP", "RIGHT", "BOTTOM"))
    mode.add_argument("--edge", nargs=3, metavar=("SIDE", "START", "STOP"),
                      help="Perspective join, SIDE in x0, x1, z0, z1 and interval along that edge in dm")
    parser.add_argument("--step", type=int, choices=(1, 2, 3, 4), help="Sampling pitch in dm (rect 2, edge 4)")
    a = parser.parse_args()
    if a.wall is not None and a.step is not None:
        parser.error("--step is a world-space pitch for --rect or --edge")
    raw = a.survey.read_bytes()
    survey_hash = hashlib.sha256(raw).hexdigest()
    image_hash = hashlib.sha256(a.image.read_bytes()).hexdigest()
    camera = checked_camera(a.image, survey_hash, image_hash, a.camera)
    layers = unpack(raw)
    with Image.open(a.image) as image:
        if a.wall is not None:
            result = dict(rect_px=a.wall, size_px=image.size, results=wall_bands(image, a.wall))
        elif a.edge is not None:
            side, lo, hi = a.edge
            try:
                lo, hi = int(lo), int(hi)
            except ValueError:
                parser.error("--edge START and STOP must be integers in dm")
            step = a.step or 4
            profile = edge_profile(image, layers, camera, side, lo, hi, step)
            result = dict(edge=side, interval_dm=[lo, hi], size_px=image.size, step_dm=step, results=profile)
        else:
            step = a.step or 2
            result = dict(rect_dm=a.rect, step_dm=step, results=analyze(image, layers, camera, a.rect, step))
    print(json.dumps(dict(**result, camera=camera, image_sha256=image_hash,
                          survey_sha256=survey_hash), indent=2))


if __name__ == "__main__":
    main()
