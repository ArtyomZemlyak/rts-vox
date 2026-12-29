"""Finite escarpments and forest habitat for the kilometre proving ground.

The input is the authored physical heightfield, in 100 mm cells. Retain
the mission corridor and the registered high resolution relief patches.
"""

import re
from types import SimpleNamespace

import numpy as np
from scipy.ndimage import distance_transform_edt, gaussian_filter, map_coordinates

if __package__:
    from . import proving_ground as pg, world_survey as ws
else:
    import proving_ground as pg
    import world_survey as ws

SIDE = pg.SIDE // pg.CELL
HEADER = b"// RTS_SEED_V1 "
PACKED = re.compile(rb'\bpacked: "([a-f0-9]+)"')
FOREST = re.compile(rb'\bhabitat: "([a-f0-9]+)"')
PATCH = re.compile(rb"origin: \((\d+),(\d+)\), cell: (\d+), size: \((\d+),(\d+)\), offsets:")


def ramp(lo, hi, x):
    f = np.clip((x - lo) / (hi - lo), 0.0, 1.0)
    return f * f * (3.0 - 2.0 * f)


def from_map(scene):
    (match,) = PACKED.finditer(scene)
    data = np.frombuffer(bytes.fromhex(match[1].decode("ascii")), ">u2")
    return data.reshape(SIDE, SIDE)


def open_ground(scene, h, x, z):
    """Distance to a protected cell, including a full bilinear sampling margin."""
    verge, _ = ws.roads(SimpleNamespace(roads=pg.ROADS), x, z)
    reserve = (verge <= 124) | (h < pg.GROUND + 13)
    reserve |= np.minimum.reduce([x, z, pg.SIDE - x, pg.SIDE - z]) < 94
    reserve |= (np.maximum(x, z) < 2560) | (np.minimum(x, z) > 7440)
    reserve |= (np.abs(x - z) < 485) & (x >= 1320) & (x <= 8780)
    reserve |= (x >= 4380) & (z >= 2760) & (x <= 6500) & (z <= 4384)
    reserve |= (x >= 2900) & (z >= 3952) & (x <= 4032) & (z <= 4784)
    reserve |= np.hypot(x - 3380, z - 5540) < 730

    def rectangle(x0, z0, x1, z1, pad):
        a, b = max(0, (x0 - pad) // pg.CELL), max(0, (z0 - pad) // pg.CELL)
        reserve[b : (z1 + pad) // pg.CELL + 1, a : (x1 + pad) // pg.CELL + 1] = True

    for x0, _, z0, x1, _, z1, _ in pg.kit.blocks(scene):
        rectangle(x0, z0, x1, z1, 80)
    patches = PATCH.findall(scene)
    if not patches:
        raise ValueError("Unrecognised relief patch table")
    for record in patches:
        a, b, p, w, d = map(int, record)
        rectangle(a, b, a + (w - 1) * p, b + (d - 1) * p, 3 * pg.CELL)
    return ramp(2.0 * pg.CELL, 312.0, distance_transform_edt(~reserve) * pg.CELL)


def sculpt(scene, seed, biome):
    if type(seed) is not int or not 0 <= seed < 2**32:
        raise ValueError("Seed must be an unsigned 32-bit integer")
    rng = np.random.Generator(np.random.PCG64(seed))
    old = from_map(scene)
    h = (old >> 4).astype(np.float64)
    z, x = np.indices(h.shape, dtype="f") * pg.CELL + pg.CELL // 2
    weight = open_ground(scene, h, x, z)

    def field(period):
        size = int(np.ceil(pg.SIDE / period)) + 4
        knots = rng.integers(-1024, 1025, size=(size, size)) / 1024.0
        return map_coordinates(knots, [1 + z / period, 1 + x / period], order=3, mode="nearest")

    break_up = field(139.0)
    fine = field(44.0)
    strike = rng.integers(0, 2048) * np.pi / 2048.0
    normal = x * np.cos(strike) + z * np.sin(strike) + 92 * field(625.0) + 26 * break_up
    tangent = z * np.cos(strike) - x * np.sin(strike) + 73 * field(402.0)
    rock = field(897.0)
    mask = ramp(-0.24 - biome.cliffs * 0.7, 0.52, rock + 0.33 * break_up)
    shift = np.zeros_like(h)
    fracture = np.zeros_like(h)
    # A headwall tapers along strike and has a short scarp and broad back slope.
    # Zones can overlap, producing arêtes and notches rather than isolated caps.
    for _ in range(14):
        i, j = rng.integers(0, SIDE, 2)
        length = rng.integers(580, 1880)
        along = tangent - tangent[i, j]
        across = (normal - normal[i, j] + rng.integers(-54, 55) * 0.01 * along) * rng.choice(
            (-1, 1)
        )
        taper = ramp(0.0, 0.68, 1.0 - np.abs(along) / length)
        face = ramp(-22.0, 54.0 + (1.0 - biome.cliffs) * 68.0, across)
        plane = taper * face * (1.0 - ramp(58.0, length * 0.68, across))
        shift += plane
        fracture += taper * 4.0 * face * (1.0 - face)
    # Give the regional drainage pattern priority over small ledges. Add a
    # down-dip joint set only in exposed rock, preserving flatter meadows.
    drift = field(1520.0) * 0.17 + 0.59 * np.tanh(shift) - 0.18 * field(436.0)
    rough = h + weight * biome.relief_m * 10.0 * drift
    thickness = biome.steps_m * 10.0
    bed = (rough - 0.091 * normal - 0.029 * tangent + 7.0 * break_up + 2.0 * fine) / thickness
    phase = bed - np.floor(bed)
    ledge = ramp(0.36, 0.64, phase) - phase
    split = np.abs(np.remainder((tangent + 8.0 * fine) / 192.0, 1.0) - 0.5)
    cut = (1.0 - ramp(0.02, 0.19, split)) * ramp(-0.4, 0.6, break_up + rock)
    edge = np.clip(biome.exposure * mask + fracture * 0.33, 0.0, 1.0)
    step = weight * edge * thickness * (ledge * 0.84 - 0.38 * cut + 0.036 * fine)
    rough += step
    basin = gaussian_filter(rough, 1.0)
    drainage = ramp(1.8, 4.4, np.log1p(ws.relief.flow_accumulation(basin)))
    channel = gaussian_filter(drainage, 0.76) * biome.wash
    slope = np.hypot(*np.gradient(basin, pg.CELL))
    spoil = ws.scree_deposition(basin, ramp(0.49, 1.38, slope) * edge * weight)
    fill = np.minimum(1.0, np.log1p(spoil))
    delta = rough - h + weight * (8.5 * fill - 28.0 * channel)
    # Leave the same headroom for the production tree and weapon bounds.
    room = np.where(delta >= 0, 925.0 - h, h - pg.GROUND - 12.0).clip(min=0.0)
    delta = np.rint(room * np.tanh(delta / np.maximum(1.0, room)))
    terrain = h + delta
    gradient = np.hypot(*np.gradient(terrain, pg.CELL))
    bare = ramp(0.44, 0.99, gradient)
    mat = old & 15
    exposed = (edge + bare > 1.05) & (weight > 0.24) & (mat == 0) & (delta != 0)
    painted = np.where(exposed, 6, mat)
    result = (terrain.astype(np.uint16) << 4) | painted
    if np.any(old[weight == 0] != result[weight == 0]) or not np.any(delta):
        raise ValueError("Invalid seed projection")
    growth = np.clip(0.26 + biome.groves * 1.08 + field(413.0) * 0.21 + channel * 0.34, 0.22, 1.30)
    growth *= 1.0 - ramp(0.49, 1.11, gradient)
    return result, dict(
        weight=weight, growth=growth, exposure=edge, bank=fill, wash=channel, bare=bare
    )


def replant(scene, fields):
    """Only change the habitat at existing candidates. Preserve hard exclusions."""
    changed = 0
    blocks = list(FOREST.finditer(scene))
    output = bytearray(scene)
    for match, (x0, z0, x1, z1, _) in zip(blocks, pg.WOODS, strict=True):
        a = x0 // 28
        b = z0 // 28
        count = (x1 + 27) // 28 - a
        values = match[1]
        if len(values) != count * ((z1 + 27) // 28 - b):
            raise ValueError("Unexpected forest extent")
        sites = [
            (i, pg.tree_position(a + i % count, b + i // count))
            for i, n in enumerate(values)
            if n != 48
        ]
        if not sites:
            continue
        indices, coords = zip(*sites)
        x, z = np.asarray(coords).T

        def read(name, x=x, z=z):
            return map_coordinates(
                fields[name], [z / pg.CELL - 0.5, x / pg.CELL - 0.5], order=1, mode="nearest"
            )

        weight = read("weight")
        gain = 1.0 + weight * (read("growth") - 1.0)
        old = np.array([int(values[i : i + 1], 16) for i in indices])
        new = np.rint(old * gain).clip(0, 15).astype(int)
        changed += int(np.count_nonzero(old != new))
        for i, n in zip(indices, new):
            output[match.start(1) + i] = b"0123456789abcdef"[n]
    return bytes(output), changed


def generate(scene, seed, biome):
    data, fields = sculpt(scene, seed, biome)
    out, trees = replant(scene, fields)
    (match,) = PACKED.finditer(out)
    packed = data.astype(">u2").tobytes().hex().encode("ascii")
    line = HEADER + biome.name.encode("ascii") + b" " + str(seed).encode("ascii") + b"\n"
    generated = line + out[: match.start(1)] + packed + out[match.end(1) :]
    if pg.kit.blocks(generated) != pg.kit.blocks(scene):
        raise ValueError("Unexpected change to authored scenery")
    heights = (data >> 4).astype(int)
    old = (from_map(scene) >> 4).astype(int)

    def steep(values):
        return int((np.hypot(*np.gradient(values, pg.CELL)) > 1.25).sum())

    metrics = dict(
        schema="range-seed/1",
        seed=seed,
        biome=biome.name,
        zone=biome.zone,
        changed_samples=int((heights != old).sum()),
        protected_samples=int((fields["weight"] == 0).sum()),
        changed_habitat=trees,
        min_delta_dm=int((heights - old).min()),
        max_delta_dm=int((heights - old).max()),
        steep_before=steep(old),
        steep_after=steep(heights),
    )
    return generated, fields, metrics
