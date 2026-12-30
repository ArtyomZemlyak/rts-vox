"""Landscape survey built from final physical columns alone.

No map files, authored masks or copied scenery. Exterior elevations are only
for the backdrop and light transport. Neither changes gameplay geometry.
"""
from pathlib import Path

import numpy as np
from scipy.ndimage import gaussian_filter as blur, map_coordinates

from . import soil
if "." in __package__:
    from .. import world_survey as world, range_floodplain as flood, range_orogeny
else:
    import world_survey as world
    import range_floodplain as flood
    import range_orogeny


RANGE_SUNS = ((.448, -1.18), (.245, -.75))
ease, clip = soil.ease, soil.clip


def recipe(*, lighting=None, alpine=False):
    """The explicit landscape profile works on any sampled RangeLayout."""
    if lighting not in (None, "range", "stock"):
        raise ValueError("Expected range or stock lighting")
    inputs = (Path(__file__), *(Path(module.__file__) for module in (
        soil, soil.drainage, flood, world.terrain_horizon, world.terrain_crags,
        world.terrain_scree)))
    if alpine:
        inputs += (Path(range_orogeny.__file__),)
    return dict(suns=world.SUNS if lighting == "stock" else RANGE_SUNS,
                recipe=alpine_fields if alpine else landscape_fields,
                apron=world.NO_APRON, inputs=inputs)


def _backdrop(height, datum, *, alpine=False):
    """Continue the actual border onto the 5x chart, strips and half-step grid.

    Extend the tangent briefly, let local shoulders merge into the broad edge
    and introduce weathered ridges outside the play area. All three meshes
    share the same continuous function and a single erosion pass.
    """
    h = np.asarray(height, dtype="f")
    nz, nx = h.shape
    pitch = world.PITCH
    extent = min(nx, nz)*pitch
    # A flat steppe has a low horizon. Strong existing relief allows deeper
    # valleys and higher divides, without moving the original boundary.
    p10, p90, p99 = np.percentile(h, [10, 90, 99])
    amplitude = min(.42*extent, .031*extent + 1.9*(p90-p10) + 1.3*(p99-p90))
    shoulder = blur(h, 3.4)
    regional = blur(h, 15.)
    gz, gx = np.gradient(blur(h, 1.45))
    # This stationary lattice only controls off-map folds. The footprint of
    # a local edit cannot shift their phase or the subsequent drainage grid.
    rng = np.random.default_rng(0x745603ad)
    def noise(scale):
        rows, cols = int(np.ceil(nz/scale))+4, int(np.ceil(nx/scale))+4
        values = rng.standard_normal((rows, cols), dtype=np.float32)
        def at(a, b):
            return map_coordinates(values, (1.+b/scale, 1.+a/scale), order=1, mode="reflect")
        return at
    warp, divide, rib, crack, grit = [noise(v) for v in (37., 21., 7.3, 2.6, .92)]

    def relief(a, b):
        u, v = (a+.5)*5.-2.*nx-.5, (b+.5)*5.-2.*nz-.5
        # The physical rim is at -0.5 and n-0.5 in sample-centred coordinates.
        dx = u-np.clip(u, -.5, nx-.5)
        dz = v-np.clip(v, -.5, nz-.5)
        dist = np.hypot(dx, dz)
        sample = lambda data: map_coordinates(data, (v, u), order=1, mode="nearest")
        edge = sample(h)
        slope = np.clip((sample(gx)*dx+sample(gz)*dz)/np.maximum(dist, 1.), -9., 9.)
        edge += slope*dist*np.exp(-dist/4.5)
        ledge = edge+(sample(shoulder)-edge)*ease(.2, 8., dist)
        apron = ledge+(sample(regional)-ledge)*ease(5., 42., dist)
        fade = ease(9., max(38., .41*min(nx, nz)), dist)
        # Bend each smaller rib around its parent divide. A broad, soft foot
        # lets the existing roads and draws run out past the playable boundary.
        bend = warp(a, b)
        wide = divide(a+6.1*bend, b-4.8*bend)
        spur = rib(a-3.2*wide, b+2.8*bend)
        cut = crack(a+.83*spur, b+.69*wide)
        ridge = np.exp(-1.18*np.abs(wide+.24*spur+.08*cut))
        mass = clip(.44+.29*bend+.24*spur+.18*wide)
        folds = (.12+.88*mass)*(.17+.94*ridge) + .054*cut + .017*grit(a, b)
        broad = datum+amplitude*(.12+.24*mass)
        level = apron+(broad-apron)*fade + amplitude*folds*ease(3., max(24., .24*min(nx, nz)), dist)
        return np.clip(level, 1., 65535.).astype("f")

    z, x = np.indices(h.shape, dtype="f")
    outer = relief(x, z)
    erosion = soil.drainage_sculpt(outer, 5*pitch, (nx*pitch, nz*pitch), datum)
    if alpine:
        # Shape a high divide above the existing drainage, outside the last
        # 1.6 m ring. Use the short dimension to scale relief on long maps.
        # Keep an open low saddle between the two upper drainage systems.
        dist = np.maximum(abs(x-(nx-1)*.5)-.1*nx, abs(z-(nz-1)*.5)-.1*nz)*5.
        guard = world.terrain_belt.rings(nz)+8.
        onset = ease(guard, guard+.85*min(nx,nz), dist)
        crest = divide(x+4.*warp(x,z), z-1.8*warp(x,z))
        cross = rib(x+1.7*crest,z-1.9*crest)
        rock = 1.-clip(.67*abs(crest+.29*cross))
        joint = 1.-clip(1.21*abs(cross-.16*crest))
        mass = (.19+.81*rock)*(.57+.43*joint)
        relief_dm = min(6300., .61*extent)
        rise = relief_dm*mass
        # Same outer displacement on all projections. Avoid doubling
        # the high-altitude amplitude on maps with large authored relief.
        base = outer+erosion
        proposed = np.maximum(base,datum+rise)
        shape = range_orogeny.uplift(proposed, 5*pitch, max(nx,nz)*pitch, datum)
        erosion += onset*(proposed-base+shape)
    def detail(a, b):
        change = map_coordinates(erosion, (b, a), order=1, mode="nearest")
        return np.clip(relief(a, b)+change, 1., 65535.)
    return np.clip(outer+erosion, 1., 65535.), detail


def _optics(height, water, fines, wash):
    """Measure sediment supply and shallow water, retaining a dry-side fringe."""
    wet = (water > 0).astype("f")
    if not wet.any():
        return dict(zip(world.LAYERS[6], world.CLEAR_WATER))
    depth = np.maximum(0., water.astype("f")-height)
    weight = blur(wet, 2.3)
    # Normalise by the submerged fraction: narrow channels remain optically
    # distinct from deep reservoirs without a hard seam on moving shorelines.
    source = .46*(1.-ease(3., 24., depth))+.34*fines+.20*wash
    mineral = clip(blur(wet*source, 2.3)/np.maximum(weight, .015))
    extinction = [a+(b-a)*mineral for a, b in zip((2.18, 1.33, 1.09), (6.9, 5.1, 3.6))]
    return dict(zip(world.LAYERS[6], (*extinction, mineral)))


def alpine_fields(terrain, x, z, verge):
    return landscape_fields(terrain, x, z, verge, alpine=True)


def landscape_fields(terrain, x, z, verge, *, alpine=False):
    h, mat = terrain.height, terrain.mat
    wet = terrain.water > 0
    pitch = world.PITCH
    datum = float(np.percentile(h, 12.))
    generic = world.ecological_fields(terrain, x, z, verge)
    shore = generic["shore"]
    road = (terrain.flags & 2) != 0
    open_land = (~wet & ~road)*ease(0., 22., verge)
    litter = generic["litter"]*open_land
    smoothed = blur(h, 1.15)
    grade = np.hypot(*np.gradient(smoothed, pitch))
    pocket, runoff = soil.surface_water(h, grade)
    # Wear highlights convex brows. At concave toes loose material grades
    # into fine washed deposits that retain moisture in seasonal swales.
    curvature = (smoothed-blur(h, 4.7))/(10.+45.*grade)
    cliff = ease(.28, 1.05, grade)
    shelf = ease(.09, .54, grade)*ease(.08, .64, curvature)
    wear = clip(.64*cliff+.56*shelf+.21*runoff*grade)*open_land
    hold = (1.-ease(.23, .73, grade))*open_land
    deposit = clip(.67*ease(.01, .72, -curvature)+.52*runoff)*hold
    wash = clip(.73*ease(.23, .84, runoff)+.31*deposit)*hold
    cut = soil.road_cut(h, verge, wet, 0., pitch=pitch, datum=datum)*(~road)
    stone = blur((mat == 6).astype("f"), .95)
    caprock = np.maximum(cut, np.maximum(cliff, shelf)*(.64+.36*stone)*open_land)
    room = hold*ease(15., 54., verge)*(1.-ease(.05, .68, np.maximum(shore, litter)))
    zone = (room, pocket, runoff)
    loam = soil.shelf_soil(h, zone, litter, deposit, pitch=pitch, datum=datum)

    # Reuse the four-channel floodplain transfer, driving it only by real
    # habitat flags, trapped moisture, adjacent shore and exposed material.
    sand = blur((mat == 10).astype("f"), 1.3)
    bar = clip((blur(shore, 1.6)+deposit*.57)*(.42+.31*stone+.27*sand))
    meadow = clip((.59*runoff+.41*pocket-.28)*(.47+.53*deposit))
    scrub = ease(.58, .20, pocket)*blur((mat == 7).astype("f"), 1.15)*.37
    service = np.zeros((*h.shape, 4), dtype="f")
    guides = flood.ground((litter, meadow, bar, scrub), h, datum, pitch, verge,
                          service, shore, wet, litter, pocket)
    guides[road] = 0.

    def finish_grassland(*fields):
        steppe = soil.steppe_fields(zone, *fields)
        turf, rock, moist, lee = flood.meadow(guides, *soil.apply_shelf_soil(loam, *steppe))
        # Prevent shelf and floodplain regrowth on roads, sand, cliffs or water.
        grass = turf*(1.-np.maximum(cut, caprock))*(1.-.91*sand)*open_land
        return clip(grass), np.maximum(rock, cut), moist, lee

    result = dict(shore=shore, litter=litter, wash=wash, wear=wear, deposit=deposit,
                  caprock=caprock, finish_grassland=finish_grassland,
                  oxidation=clip(.19+.42*wear+.36*wash+.22*deposit),
                  **_optics(h, terrain.water, deposit, wash))
    # The engine cannot address an exterior strip below 12 rows per side.
    # Keep the richer interior, optics and grass in the standard V5 layout.
    if world.terrain_belt.rings(h.shape[0]):
        outer, detail = _backdrop(h, datum, alpine=alpine)
        result.update(hinterland=outer, exterior_detail=detail, snow_line=datum+3310.,
                      surroundings=True, bake_horizon=True, bake_return=True, alpine_snow=alpine,
                      detailed_ridge=True, floodplain=guides, scree_transport=True)
    return result
