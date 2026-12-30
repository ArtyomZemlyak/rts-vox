"""Compile ground, cover and illumination fields for any authored range.

    cargo build --profile sim-test -p sim-cli --bin landscape-sample
    python -B scripts/world_survey.py data/range-alpine-pass.ron out/alpine.bin --report out/alpine

Read actual generator columns after road cuts and leveling. Keep the pack
separate from the physical layout. Use --verify to check a clean rebuild.
"""
from argparse import ArgumentParser
from dataclasses import dataclass
from hashlib import sha256
import json
import math
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

import numpy as np
from scipy.ndimage import distance_transform_edt, gaussian_filter as blur, map_coordinates

if __package__:
    from .world_files import publish
    from . import terrain_light, terrain_belt, terrain_horizon, terrain_crags, terrain_scree
    from . import terrain_relief_v6 as relief
else:
    from world_files import publish
    import terrain_light, terrain_belt, terrain_horizon, terrain_crags, terrain_scree
    import terrain_relief_v6 as relief

ROOT = Path(__file__).resolve().parents[1]
HEADER = struct.Struct("<8s6I2Q8f")
PITCH = 16
LAYERS = (
    ("normal_x", "normal_z", "height_low", "height_high"),
    ("verge", "road_axis", "drainage", "cavity"),
    ("grass", "bedrock", "moisture", "sky"),
    ("golden", "dusk", "shore", "wash"),
    ("forest_litter", "scree", "water_margin", "leeward"),
    ("traffic", "embankment", "apron", "oxidation"),
    ("extinction_r", "extinction_g", "extinction_b", "mineral"),
    ("through", "turn_right", "turn_left", "junction"),
    ("sky_return_r", "sky_return_g", "sky_return_b", "sky_access"),
    ("golden_return_r", "golden_return_g", "golden_return_b", "sky_direction_x"),
    ("dusk_return_r", "dusk_return_g", "dusk_return_b", "sky_direction_z"),
    ("out_low", "out_high", "out_normal_x", "out_normal_z"),
    ("service_route", "service_spur", "service_fade", "hardstand"),
    ("belt_low", "belt_high", "belt_normal_x", "belt_normal_z"),
)
HORIZON_LAYERS = LAYERS + terrain_horizon.FIELDS
RETURN_LAYERS = HORIZON_LAYERS + terrain_horizon.RETURN_FIELDS
RIDGE_LAYERS = RETURN_LAYERS + terrain_crags.FIELDS
FLOODPLAIN_LAYERS = RIDGE_LAYERS + (("woodland", "seep", "shingle", "sage"),)
ALL_LAYERS = FLOODPLAIN_LAYERS + (terrain_scree.FIELDS,)
VERSIONS = {len(LAYERS): b"RTSVGS05", len(HORIZON_LAYERS): b"RTSVGS06",
            len(RETURN_LAYERS): b"RTSVGS07", len(RIDGE_LAYERS): b"RTSVGS08",
            len(FLOODPLAIN_LAYERS): b"RTSVGS09", len(ALL_LAYERS): b"RTSVGS10"}
NO_APRON = (0., 0., 0., 0.)
SUNS = ((.42, -2.24), (.19, -2.60))
EDITABLE = ("grass", "bedrock", "moisture", "wash", "shore", "forest_litter",
            "scree", "leeward", "traffic", "embankment", "oxidation", *LAYERS[6], "hardstand")
# RGB extinction in inverse metres, and a unitless mineral scattering mix.
# Keep these fields under dry land too so a shifting waterline samples a
# continuous medium without changing a single cell of simulated water.
CLEAR_WATER = (1.40, .55, .42, 0.)
EXTINCTION_MAX = 8.


def clip(a):
    return np.clip(a, 0., 1.)


def checksum(*chunks):
    # Same key as modding::ground_survey, excluding the checksum slot itself.
    value = 0xcbf29ce484222325
    for part in chunks:
        for b in part:
            value = (value ^ b) * 0x100000001b3 & 0xffffffffffffffff
    return value


def sampler(path=None):
    if path:
        return Path(path).resolve(strict=True)
    name = "landscape-sample" + (".exe" if os.name == "nt" else "")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    exe = target / "sim-test" / name
    if not exe.is_file():
        raise FileNotFoundError(f"{exe}: build with cargo build --profile sim-test -p sim-cli --bin landscape-sample")
    return exe


@dataclass
class Terrain:
    key: int
    height: np.ndarray
    mat: np.ndarray
    water: np.ndarray
    flags: np.ndarray
    roads: list

    @classmethod
    def from_samples(cls, data):
        magic, nx, nz, pitch, count, key = struct.unpack_from("<8s4IQ", data)
        if magic != b"RTSVGSMP" or pitch != PITCH or not (8 <= nx <= 1024 and 8 <= nz <= 1024):
            raise ValueError("unrecognized physical survey")
        off, roads = 32, []
        for _ in range(count):
            width, n = struct.unpack_from("<iI", data, off)
            off += 8
            points = list(struct.iter_unpack("<ii", data[off:off+8*n]))
            roads.append((width, points))
            off += 8*n
        height, mat, water, flags = np.frombuffer(data, "<u2", offset=off).reshape(nz, nx, 4).transpose(2, 0, 1)
        return cls(key, height.astype("f"), mat, water, flags, roads)

    def coordinates(self):
        z, x = np.indices(self.height.shape, dtype="f") * PITCH + PITCH / 2
        return x, z


def sample(scene, exe=None):
    with TemporaryDirectory() as work:
        dest = Path(work) / "physical.bin"
        subprocess.run([sampler(exe), scene, "--samples", dest], check=True)
        return Terrain.from_samples(dest.read_bytes())


def roads(terrain, x, z):
    """Signed distance to carriageway and unsigned distance to nearest axis."""
    verge = np.full(x.shape, 128., dtype="f")
    centre = verge.copy()
    for width, points in terrain.roads:
        pad = math.ceil(width / 2) + 128
        for (u, v), (a, b) in zip(points, points[1:]):
            roi = np.s_[max(0, (min(v,b)-pad)//PITCH):(max(v,b)+pad)//PITCH+1,
                        max(0, (min(u,a)-pad)//PITCH):(max(u,a)+pad)//PITCH+1]
            dx, dz = a-u, b-v
            px, pz = x[roi]-u, z[roi]-v
            t = clip((px*dx+pz*dz) / max(1, dx*dx+dz*dz))
            d = np.hypot(px-dx*t, pz-dz*t)
            verge[roi] = np.minimum(verge[roi], d - width/2)
            centre[roi] = np.minimum(centre[roi], d)
    return verge, centre


def road_ends(roads):
    """Match a branch at its unsnapped tip to the closest graded segment.

    A pair of facing dead ends is not a junction. Never clamp the longitudinal
    coordinate when projecting the tip. Adjacent spans use a shared tangent.
    """
    for index, (_, path) in enumerate(roads):
        if len(path) < 2 or path[0] == path[-1]:
            continue
        for tip, neighbour in ((path[0], path[1]), (path[-1], path[-2])):
            u, v = tip
            best, join = float("inf"), None
            for other, (width, points) in enumerate(roads):
                if other == index:
                    continue
                for i, ((x, z), (end_x, end_z)) in enumerate(zip(points, points[1:])):
                    dx, dz = end_x - x, end_z - z
                    length2 = dx*dx + dz*dz
                    along = (u-x)*dx + (v-z)*dz
                    across = (u-x)*dz - (v-z)*dx
                    if not length2 or not (0 <= along <= length2 and 4*across**2 <= width**2 * length2):
                        continue
                    if across**2/length2 >= best:
                        continue
                    best = across**2/length2
                    p = (x + dx*along/length2, z + dz*along/length2)
                    tangent = (dx, dz)
                    # Preserve a two-way elbow with no artificial third arm.
                    if along in (0, length2):
                        j = i + int(along > 0)
                        if j in (0, len(points)-1):
                            tangent = None
                        else:
                            a, b = points[j-1], points[j+1]
                            tangent = (b[0]-a[0], b[1]-a[1])
                    join = p, tangent
            yield tip, neighbour, join


def open_road_ends(roads):
    for tip, _, join in road_ends(roads):
        if join is None:
            yield tip


def fillet_distance(x, z, a, b):
    """Signed distance to two outgoing rays joined by a tangent circular arc.

    Working in dm, bake the *axis* rather than two thin ruts. Taking abs and
    offsetting after bilinear interpolation keeps both tracks resolved even
    when their width is less than one survey texel.
    """
    dot = float(a @ b)
    if dot > .88 or dot < -.997:
        return np.full_like(x, 64.)
    tan_half = math.sqrt((1-dot)/(1+dot))
    lead = min(84., 68./tan_half)
    centre = (a+b) * (lead/(1+dot))
    turn = lead*tan_half - np.hypot(x-centre[0], z-centre[1])
    u = a[0]*x + a[1]*z
    v = b[0]*x + b[1]*z
    d = np.minimum(v-dot*u, u-dot*v) / math.sqrt(1.-dot*dot)
    return np.where((u < lead) & (v < lead), turn, d)


def junctions(roads, x, z):
    """Through, right, left axis distances in ±64 dm, plus support weight."""
    data = np.zeros((*x.shape, 4), dtype="f")
    for tip, neighbour, join in road_ends(roads):
        if join is None or join[1] is None or tip == neighbour:
            continue
        (u, v), tangent = join
        h = np.array(tangent, dtype=float)
        b = np.subtract(neighbour, tip, dtype=float)
        if not h.any():
            continue
        h /= np.linalg.norm(h)
        b /= np.linalg.norm(b)
        if abs(h @ b) > .88:
            continue
        if h[0]*b[1] < h[1]*b[0]:
            h *= -1.
        # Keep valid extrapolated distances beyond the fade, so filtering
        # on a border cannot mix a real centreline with a zero-filled cell.
        halo = 160
        roi = np.s_[max(0, int(v-halo)//PITCH):max(0, int(v+halo)//PITCH+1),
                    max(0, int(u-halo)//PITCH):max(0, int(u+halo)//PITCH+1)]
        q, r = x[roi]-u, z[roi]-v
        fade = clip((130.-np.hypot(q, r))/45.)
        local = data[roi]
        use = (fade >= local[..., 3]) & (np.hypot(q,r) < halo)
        axes = np.stack([r*h[0]-q*h[1], fillet_distance(q,r,h,b),
                         fillet_distance(q,r,-h,b)], axis=-1)
        local[use,:3] = clip(.5+axes[use]/128.)
        local[use,3] = fade[use]
    return data


def exposure(h, suns, *, sky_only=False):
    """Sky access from 12 horizon directions and two directional visibilities."""
    z, x = np.indices(h.shape, dtype=np.float32)
    nz, nx = h.shape
    horizon = np.zeros_like(h)
    for i in range(12):
        angle = math.pi * i / 6
        tangent = np.zeros_like(h)
        for radius in (2, 4, 8, 16, 32, 64):
            u = np.clip(np.arange(nx) + round(math.sin(angle)*radius), 0, nx-1)
            v = np.clip(np.arange(nz) + round(math.cos(angle)*radius), 0, nz-1)
            rise = h[np.ix_(v, u)] - h
            tangent = np.maximum(tangent, rise / (radius*PITCH))
        horizon += (1-1/np.hypot(1., tangent))/12

    def sun(elevation, azimuth):
        obstruction = np.full(h.shape, -2., dtype=np.float32)
        for radius in (1, 2, 3, 4, 5, 6, 8, 10, 12, 15, 18, 21, 24, 28, 32, 38, 44, 52, 62, 75, 90, 110, 135, 165):
            q = (z+math.cos(azimuth)*radius, x+math.sin(azimuth)*radius)
            rise = map_coordinates(h, q, order=1, mode="nearest") - h
            obstruction = np.maximum(obstruction, (rise-1)/(radius*PITCH)-math.tan(elevation))
        return clip(.52-obstruction*6)

    if sky_only:
        return 1-horizon, None, None
    return 1-horizon, *(sun(*angles) for angles in suns)


def scree_deposition(height, supply, pitch=PITCH, steps=14):
    """Route a finite visual sediment budget downhill, without changing collision.

    A steep face transmits almost all its debris. The share that stops rises
    as the ground levels. Multiple downhill receivers produce a fan instead
    of a D8 drainage line. Never wrap between opposite map edges.
    """
    mobile = np.array(supply, dtype="f", copy=True)
    total = np.zeros_like(mobile)
    weights = []
    norm = np.zeros_like(mobile)
    steepest = np.zeros_like(mobile)
    for dz, dx in ((0, 1), (0, -1), (1, 0), (-1, 0),
                   (-1, 1), (1, -1), (-1, -1), (1, 1)):
        src = np.s_[max(-dz, 0):height.shape[0]-max(dz, 0),
                    max(-dx, 0):height.shape[1]-max(dx, 0)]
        dst = np.s_[max(dz, 0):height.shape[0]+min(dz, 0),
                    max(dx, 0):height.shape[1]+min(dx, 0)]
        drop = np.maximum(0., height[src] - height[dst]) / (pitch*math.hypot(dx, dz))
        np.maximum(steepest[src], drop, out=steepest[src])
        weight = drop*drop
        norm[src] += weight
        weights.append((src, dst, weight))
    run = clip((steepest - .025)/.65)
    advance = np.where(norm > 0, .13 + .84*run*(2-run), 0.)
    for src, _, weight in weights:
        np.divide(weight, norm[src], out=weight, where=norm[src] > 0)
    for _ in range(steps):
        carried = mobile*advance
        total += mobile - carried
        mobile.fill(0.)
        for src, dst, weight in weights:
            mobile[dst] += carried[src]*weight
    return total + mobile


def ecological_fields(terrain, x, z, verge):
    # Nearest wet plane is constrained by both elevation and horizontal reach.
    shore = np.zeros_like(terrain.height)
    if terrain.water.any():
        dist, indices = distance_transform_edt(terrain.water == 0, return_indices=True)
        difference = abs(terrain.height - terrain.water[tuple(indices)])
        shore = clip(1 - difference/9) * clip(1 - dist*PITCH/64)
    forest = blur((terrain.flags & 1).astype("f"), 1.45)
    return dict(shore=shore, litter=clip(forest * 1.6) * clip((verge-4)/31))


def meadow_cover(turf, moist, leeward, verge, wet):
    """Fractional cover shared by distant ground and the near herb geometry.

    Two continuous seed distributions (roughly 6 and 21 m diameter) give
    wide open patches even on entirely grass-bearing soil. A fixed world
    lattice keeps every other patch still when editing a single drainage fan.
    """
    z, x = np.indices(turf.shape, dtype=np.uint32)

    def seeds(salt, width):
        n = (x*374761393 + z*668265263) ^ np.uint32(salt)
        n = (n ^ (n >> 13))*1274126177
        u = ((n ^ (n >> 16)) & 65535).astype("f")/65535.
        # Scale the filtered variance, without normalising over this map.
        return blur(u-.5, width, mode="reflect") * (width*12.28)

    vigour = .55 + .17*seeds(0x5c6367d3, 3.25) + .13*seeds(0x31a70bea, .94)
    vigour += .41*moist + .31*(leeward-.4)
    colony = clip(vigour)
    canopy = colony*colony*(3.-2.*colony)
    bare = clip((verge+4.)/26.)
    return clip(turf*(.23+.82*canopy)*(.17+.83*bare))*(~wet)


def outer_relief(height, shape):
    """Pack a colour-only hinterland at five times the survey pitch."""
    if height is None:
        return np.zeros((*shape,4),dtype='f')
    if (height.shape!=shape or not np.isfinite(height).all()
            or height.min()<0. or height.max()>65535.):
        raise ValueError("Invalid outline heightfield")
    y = np.rint(height).astype('f')
    gz,gx = np.gradient(y,PITCH*5)
    inv = 1./np.sqrt(1.+gx*gx+gz*gz)
    return np.stack([(y%256)/255.,np.floor(y/256.)/255.,
                     .5-.5*gx*inv,.5-.5*gz*inv],axis=2)


def unorm_bytes(data):
    """Keep single-layer rebakes identical to a stack of mixed precision.

    Multiplication in float32 can round a number just above or below the
    half-step to an exact tie. Round only once, after scaling in float64.
    """
    scaled = np.multiply(clip(data), 255., dtype=np.float64)
    return np.rint(scaled, out=scaled).astype("u1")


def compile_layers(terrain, *, suns=SUNS, recipe=ecological_fields):
    x, z = terrain.coordinates()
    height, mat = terrain.height, terrain.mat
    verge, centre = roads(terrain, x, z)
    extra = recipe(terrain, x, z, verge)
    shore, litter = extra["shore"], extra["litter"]
    wear, deposit, wash = (extra.get(name, 0.) for name in ("wear", "deposit", "wash"))
    r = blur(height, .62)
    gz, gx = np.gradient(r, PITCH)
    length = np.sqrt(1+gx*gx+gz*gz)
    normal_x, normal_z = -gx/length, -gz/length
    drainage = clip(blur(np.log(relief.flow_accumulation(r)), .8) / 2.8)
    joined = extra.get('surroundings', False)
    access, golden, dusk = exposure(r, suns, sky_only=joined)
    outer = outer_relief(extra.get("hinterland"),height.shape)
    belt = terrain_belt.encode(extra.get('hinterland'),height.shape,PITCH,extra.get('exterior_detail'))
    ridge = quadrants = None
    if extra.get("detailed_ridge", False):
        if not joined:
            raise ValueError("Detailed ridge requires cross-border light")
        quadrants = terrain_crags.encode(extra.get('hinterland'), extra.get('exterior_detail'),
                                          PITCH, terrain_belt.rings(height.shape[0]))
        ridge = terrain_crags.decode(quadrants,extra['hinterland'])
    floodplain = extra.get('floodplain')
    scree = extra.get("scree_transport", False)
    if scree and floodplain is None:
        raise ValueError("Scree transport needs the complete floodplain projection")
    if floodplain is not None:
        if quadrants is None:
            raise ValueError("Floodplain layer requires the four ridge quadrants")
        if (floodplain.shape != (*height.shape,4)
                or not np.all((floodplain>=0.) & (floodplain<=1.))):
            raise ValueError("Expected four bounded ground-space floodplain channels")
    surroundings = None
    if joined:
        if not extra.get("bake_horizon", False) or not extra.get("bake_return", False):
            raise ValueError("Cross-border light requires exterior visibility and return")
        surroundings = terrain_horizon.Surroundings(r,outer,belt,PITCH,ridge)
        golden, dusk = (surroundings.sun(*preset) for preset in suns)
    cavity = clip(.5 + (blur(height, 2.4)-height)*.026)
    moist = clip(np.maximum(shore, wash) + .27*drainage + .12*(cavity-.5))
    turf = blur(np.where(mat == 7, 1., np.where(mat == 0, .58, .04)), 1.02)
    rock = blur((mat == 6).astype("f"), 1.15)
    rock = np.maximum(clip(rock + wear*.38 - deposit*.34), clip(extra.get("caprock", 0.)))
    turf = clip(turf*(1-wear*.7)+deposit*.15)
    cavity = clip(cavity+.17*deposit-.13*wear)
    slope = np.hypot(gx, gz)
    face = clip((slope-.52)*1.9)
    wet = terrain.water > 0
    mass = scree_deposition(r, face*(.46+.54*rock)*(.8+.6*wear))
    fan = clip(np.log1p(blur(mass, .73))*.96)
    foot = clip(.28*blur(face, 2.4) + deposit*.39 + (cavity-.5)*.29 + fan)
    debris = foot*clip((1.1-slope)*1.44)*clip((verge+4)/25)*(~wet)
    turf = turf*(1.-.84*debris)
    # Mature grass prefers the sheltered fine soil past the heavy blocks.
    fines = clip(blur(fan, 2.2)*2.4-fan*1.25)*clip((verge+4)/25)
    moist = clip(moist+.19*fines)
    margin = clip(1-distance_transform_edt(~wet)*PITCH/40.) if wet.any() else np.zeros_like(height)
    leeward = clip(.42+blur(gx*.19-gz*.17, 1.7)+.52*(1-access)+.35*drainage)
    turf = meadow_cover(turf, moist, leeward, verge, wet)
    service = extra.get("service")
    if service is None:
        service = np.zeros((*height.shape,4), dtype=np.float32)
    else:
        if service.shape != (*height.shape,4) or not np.all((service>=0.) & (service<=1.)):
            raise ValueError("Invalid service route or hardstand field")
        regrowth = extra.get("regrowth", 0.)
        cap = .96*(1.-clip((26.-verge)/32.))
        turf = np.maximum(turf, clip(regrowth)*cap*(~wet))
        turf = turf*(1.-clip(extra.get("clearing",0.)))
    if "finish_grassland" in extra:
        turf, rock, moist, leeward = extra["finish_grassland"](turf, rock, moist, leeward)
        for mask in (turf, rock, moist, leeward):
            if mask.shape != height.shape or not np.all((mask >= 0.) & (mask <= 1.)):
                raise ValueError("Invalid grassland field")
    low, high = (height % 256)/255, np.floor(height/256)/255
    # Ordinary roads stop showing parallel tracks before each dead end.
    endpoints = np.zeros_like(height, dtype=bool)
    for u, v in open_road_ends(terrain.roads):
        endpoints[min(max(0, v//PITCH), height.shape[0]-1),
                  min(max(0, u//PITCH), height.shape[1]-1)] = True
    traffic = clip((distance_transform_edt(~endpoints)*PITCH-18)/64) if endpoints.any() else np.ones_like(height)
    surface = [traffic * extra.get("traffic", 1.)]
    surface.extend(np.broadcast_to(extra.get(k, 0.), height.shape) for k in LAYERS[5][1:])
    optics = []
    for k, fallback in zip(LAYERS[6], CLEAR_WATER, strict=True):
        field = np.broadcast_to(extra.get(k, fallback), height.shape)
        maximum = 1. if k == "mineral" else EXTINCTION_MAX
        if not np.all((field>=0) & (field<=maximum)):
            raise ValueError(f"{k} must be in 0..{maximum}")
        optics.append(field / maximum)
    data = np.stack([
        np.stack([normal_x*.5+.5, normal_z*.5+.5, low, high], axis=-1),
        np.stack([clip((verge+64)/144), clip(centre/96), drainage, cavity], axis=-1),
        np.stack([turf, rock, moist, access], axis=-1),
        np.stack([golden, dusk, shore, np.broadcast_to(wash, height.shape)], axis=-1),
        np.stack([litter, debris, margin, leeward], axis=-1),
        np.stack(surface, axis=-1),
        np.stack(optics, axis=-1),
        junctions(terrain.roads, x, z),
        *terrain_light.transfer(r, mat, wet, PITCH, suns, (golden,dusk), surroundings=surroundings),
        outer,
        service,
        belt,
    ])
    if data.shape != (len(LAYERS), *height.shape, 4) or not np.isfinite(data).all():
        raise ValueError("inconsistent or nonfinite ground fields")
    base = unorm_bytes(data)
    if not extra.get("bake_horizon", False):
        if extra.get("bake_return", False):
            raise ValueError("Exterior bounce requires the horizon pass")
        return base
    lit = np.concatenate((base, terrain_horizon.encode(base, PITCH, suns, ridge=ridge)))
    if not extra.get("bake_return", False):
        return lit
    line = extra.get('snow_line')
    alpine = extra.get('alpine_snow', False)
    if surroundings is not None:
        surroundings.reflect(lit,suns,snow_line=line,alpine=alpine)
    bounce = terrain_horizon.bake_return(lit, PITCH, suns, mat, wet, snow_line=line, ridge=ridge, alpine=alpine)
    parts = [lit,bounce]
    if quadrants is not None:
        parts.append(quadrants)
    if floodplain is not None:
        parts.append(unorm_bytes(floodplain)[None])
    measured = np.concatenate(parts)
    if not scree:
        return measured
    # Derive the new layer from the stored bytes. Re-baking the source
    # art or switching GPUs cannot desynchronise the two projections.
    fans = terrain_scree.materials(measured, PITCH)
    return np.concatenate((measured, unorm_bytes(fans)[None]))


def encode(terrain, layers, suns=SUNS, apron=NO_APRON):
    nz, nx = terrain.height.shape
    count = len(layers)
    if (count not in VERSIONS
            or layers.shape != (count,nz,nx,4) or layers.dtype != np.uint8):
        raise ValueError("Invalid byte counts for a ground survey")
    if count >= len(HORIZON_LAYERS):
        terrain_horizon.audit_seams(layers)
    payload = layers.tobytes()
    magic = VERSIONS[count]
    header = HEADER.pack(magic, nx*PITCH, nz*PITCH, PITCH, count,
                         0, 0, terrain.key, 0, *suns[0], *suns[1], *apron)
    integrity = checksum(header[:40], header[48:], payload)
    return header[:40] + struct.pack("<Q", integrity) + header[48:] + payload


def source_name(path):
    path = path.resolve()
    return path.relative_to(ROOT).as_posix() if path.is_relative_to(ROOT) else path.as_posix()


def provenance(scene, inputs):
    sources = [scene, Path(__file__), Path(relief.__file__), Path(terrain_light.__file__), Path(terrain_belt.__file__),
               ROOT / "data/range-editor.ron",
               ROOT / "crates/sim-cli/src/bin/landscape-sample.rs",
               ROOT / "crates/sim-core/src/blast.rs", ROOT / "crates/modding/src/ground_survey.rs",
               ROOT / "crates/render/src/ground_survey.rs",
               Path(__file__).with_suffix(".html"), *inputs]
    return {source_name(f): sha256(f.read_bytes()).hexdigest() for f in sources}


def diagnostics(folder, scene, terrain, data, layers, suns, inputs=()):
    """Channel audit with height, transfer and sky direction decoded as in WGSL."""
    from PIL import Image

    folder.mkdir(parents=True, exist_ok=True)
    stats = {}
    height = terrain.height
    fields = {"height_dm": height, "water_dm": terrain.water, "surface_id": terrain.mat}
    for l, channels in enumerate(ALL_LAYERS[:len(layers)]):
        for k, name in enumerate(channels):
            if name.startswith("belt_") or name in ("height_low", "height_high", "out_low", "out_high"):
                continue
            value = layers[l,:,:,k].astype("f") / 255.
            if "_return_" in name:
                value *= value
            elif name.startswith(("sky_direction_","out_normal_")):
                value = value*2.-1.
            fields[name] = value
    fields["out_height_dm"] = layers[11,:,:,0].astype("f")+256.*layers[11,:,:,1]
    belt = terrain_belt.preview(layers[13],height)
    fields["belt_height_dm"] = np.zeros_like(height) if belt is None else belt
    seams = None
    if len(layers) >= len(HORIZON_LAYERS):
        seams = terrain_horizon.audit_seams(layers)
        # The interior stores its own direct solar fields and tangent-relative
        # sky. The crest channel only describes the exterior; show neutral inside.
        interior = (layers[3,:,:,0], layers[3,:,:,1], layers[8,:,:,3], np.full_like(height, 127.5, dtype="f"))
        for k, key in enumerate(terrain_horizon.FIELDS[1]):
            fields[key] = terrain_belt.preview_field(layers[15,:,:,k].astype("f"), interior[k]) / 255.
    if len(layers) >= len(RETURN_LAYERS):
        for k, key in enumerate(terrain_horizon.RETURN_FIELDS[1]):
            value = terrain_belt.preview_field(layers[17,:,:,k].astype("f"), np.zeros_like(height))
            fields[key] = (value/255.)**2
    for name, field in fields.items():
        low, high = map(float, [field.min(), field.max()])
        stats[name] = {"min": low, "max": high, "mean": float(field.mean()), "nonzero": int(np.count_nonzero(field))}
        if name == "surface_id":
            code = field.astype("u4")
            rgb = np.stack([(code*83+21)%212, (code*113+40)%241, (code*151+58)%179], axis=-1)
        else:
            t = clip((field.astype("f") - low) / (high - low)) if high > low else clip(field)
            rgb = np.stack([np.interp(t, [0., .33, .66, 1.], a) for a in
                            ([16, 29, 128, 255], [29, 91, 178, 226], [42, 114, 147, 153])], axis=-1)
        Image.fromarray(rgb.astype("u1")).save(folder / (name + ".png"))
    pad = terrain_belt.rings(height.shape[0])/max(height.shape)
    manifest = dict(format=data[:8].decode("ascii"),
                    belt_origin_dm=[-pad*v*PITCH for v in reversed(height.shape)],
                    belt_step_dm=(1.+2.*pad)*PITCH, scene=scene.name,
                    out_origin_dm=[-2*v*PITCH for v in reversed(height.shape)], out_step_dm=PITCH*5,
                    ground_key=f"{terrain.key:016x}",
                    size_dm=[v*PITCH for v in reversed(height.shape)], step_dm=PITCH,
                    origin_dm=[0, 0], apron_dm=HEADER.unpack_from(data)[-4:], layer_layout=ALL_LAYERS[:len(layers)], suns_radians=suns, fields=stats,
                    sha256=sha256(data).hexdigest(), editable=EDITABLE,
                    inputs=provenance(scene, inputs))
    if seams is not None:
        manifest["exterior_seams"] = seams
    (folder / "manifest.json").write_text(json.dumps(manifest, indent=2, ensure_ascii=False)+"\n", encoding="utf-8")
    page = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    safe_json = json.dumps(manifest, ensure_ascii=False).replace("<", "\\u003c")
    (folder / "index.html").write_text(page.replace("/*DATA*/", safe_json), encoding="utf-8")


def build(scene, dest, *, exe=None, verify=False, report=None, suns=SUNS,
          recipe=ecological_fields, inputs=(), apron=NO_APRON):
    scene, dest = Path(scene), Path(dest)
    if scene.resolve() == dest.resolve():
        raise ValueError("the scene and output paths must differ")
    terrain = sample(scene, exe)
    layers = compile_layers(terrain, suns=suns, recipe=recipe)
    payload = encode(terrain, layers, suns, apron)
    if verify:
        if payload != dest.read_bytes():
            raise ValueError(f"{dest}: stale ground survey")
        subprocess.run([sampler(exe), scene, "--check", dest], check=True)
    else:
        dest.parent.mkdir(parents=True, exist_ok=True)
        with TemporaryDirectory(dir=dest.parent) as tmp:
            candidate = Path(tmp) / "survey.bin"
            candidate.write_bytes(payload)
            subprocess.run([sampler(exe), scene, "--check", candidate], check=True)
            publish(dest, payload)
    if report:
        diagnostics(Path(report), scene, terrain, payload, layers, suns, inputs)
    print(dest, len(payload), "bytes", sha256(payload).hexdigest()[:16])
    return payload


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path)
    parser.add_argument("dest", type=Path)
    parser.add_argument("--sampler", type=Path)
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    build(args.scene, args.dest, exe=args.sampler, verify=args.verify, report=args.report)


if __name__ == "__main__":
    main()
