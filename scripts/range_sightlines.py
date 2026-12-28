"""Audit medium-zoom sightlines on the proving ground without starting the game.

Count each sample only once. The result estimates terrain occlusion, ignoring
buildings, vegetation and water. It does not test the renderer or image quality.
"""
from argparse import ArgumentParser
from hashlib import sha256
import json
from pathlib import Path

import numpy as np

if __package__:
    from . import range_atlas as atlas, range_views, terrain_repeats
else:
    import range_atlas as atlas, range_views, terrain_repeats


def rays(camera, grid, top, bounds=None):
    """Reserve margins for the HUD. Return horizontal reach to the near plane."""
    camera = atlas.framed_camera(camera)
    delta = np.subtract(camera[:3], camera[3:6])
    run = np.hypot(delta[0], delta[2])
    if not camera[6] or run <= 0. or delta[1] <= 0.:
        raise ValueError("Expected an oblique, downward orthographic view")
    # The same azimuth at different zoom levels can share terrain intersections.
    # Poses are recorded to a tenth of a millimetre. Remove only rounding drift.
    axis = tuple(np.round(delta/run, 4))
    row, col, distance = terrain_repeats.projected_pixels(camera, (1920,1080), *grid)
    near = atlas.clip_near(camera, top, 10000., bounds)
    safe = (row >= 72) & (row < 868) & (col >= 40) & (col < 1880)
    return axis, np.where(safe, np.maximum(0.,distance-near)*run/np.linalg.norm(delta), 0.)


def obstruction(terrain, grid, axis, limit, pitch):
    """Distance to the first point over one decimetre above the ray, in dm."""
    x,y,z = grid
    dx,dy,dz = axis
    blocked = np.full(x.shape, np.inf, dtype="f")
    # Short probes resolve notches in the rim, longer ones reach the divide.
    end = int(np.ceil(limit))
    for start,stop,step in ((8,500,8),(500,1620,16),(1620,3200,32),(3200,end,80)):
        for distance in range(start, min(stop,end), step):
            open_rays = np.isinf(blocked)
            if not open_rays.any():
                return blocked
            other = terrain.at((x[open_rays]+distance*dx)/pitch,
                               (z[open_rays]+distance*dz)/pitch)
            above = other > y[open_rays]+distance*dy+1.
            blocked[open_rays] = np.where(above,distance,np.inf)
    return blocked


def visibility(terrain, top, batches, bounds=None):
    """Evaluate cell centres every 4 m. Trace each orbit only once."""
    pitch = atlas.world_survey.PITCH
    samples = np.arange(20.,10000.,40., dtype="f")
    x,z = np.meshgrid(samples, samples)
    grid = (x, terrain.at(x/pitch,z/pitch), z)
    groups = {}
    ranges = {}
    for key, cameras in batches.items():
        by_axis = {}
        for camera in cameras:
            axis, reach = rays(camera, grid, top, bounds)
            by_axis[axis] = np.maximum(by_axis.get(axis, 0.),reach)
            ranges[axis] = max(ranges.get(axis,0.),float(reach.max()))
        groups[key] = by_axis

    blockers = {}
    for axis,limit in ranges.items():
        maximum = float(top-grid[1].min()) / max(axis[1],1.e-6)
        blockers[axis] = obstruction(terrain,grid,axis,min(limit,maximum),pitch)

    result = {}
    for key, group in groups.items():
        framed = np.zeros(x.shape, bool)
        seen = np.zeros_like(framed)
        for axis, reach in group.items():
            framed |= reach > 0.
            seen |= (reach > 0.) & (blockers[axis] >= reach)
        # North first, then west to east on each row.
        gaps = [[int((~seen & (z>=a) & (z<a+2500) & (x>=b) & (x<b+2500)).sum())
                 for b in range(0,10000,2500)] for a in range(7500,-1,-2500)]
        result[key] = dict(views=len(batches[key]), samples=seen.size, in_frame=int(framed.sum()),
                           visible=int(seen.sum()), percent=round(100.*float(seen.mean()),3),
                           missed_by_quarter_xz=gaps)
    return result


def near_margin(camera, terrain, top, bounds, resolution=(97,55)):
    """Sample the entire near plane, including the part behind the HUD.

    Negative clearance means the camera starts in the ground. This is
    independent of whether the projected target itself is visible.
    """
    camera = atlas.framed_camera(camera)
    direction = np.subtract(camera[3:6],camera[:3]).astype("d")
    horizontal = np.hypot(direction[0],direction[2])
    if not camera[6] or horizontal <= 0. or direction[1] >= 0. or min(resolution)<2:
        raise ValueError("Expected an oblique, downward orthographic view")
    direction /= np.linalg.norm(direction)
    right = np.cross(direction,[0.,1.,0.])
    right /= np.linalg.norm(right)
    up = np.cross(right,direction)
    near = atlas.clip_near(camera,top,10000.,bounds)
    u,v = np.meshgrid(np.linspace(-8./9.,8./9.,resolution[0]),
                      np.linspace(.5,-.5,resolution[1]))
    origins = camera[:3]+near*direction+camera[6]*(u[...,None]*right+v[...,None]*up)
    x,y,z = origins.transpose(2,0,1)
    pitch = atlas.world_survey.PITCH
    margin = y-terrain.at(x/pitch,z/pitch)
    return dict(near_dm=round(float(near),2), clearance_dm=round(float(margin.min()),2),
                under=int((margin<0.).sum()), samples=margin.size)


def skyline_margin(terrain, angle, ground=272.):
    """Can any distant summit project into the flat battlefield at this pitch?

    Use the shortest ground distance to the 1 km square, so the estimate
    covers every azimuth. The small foreground cliffs are local cover.
    """
    if not 0. < angle < 90.:
        raise ValueError("Expected a downward pitch in degrees")
    ridge = terrain.ridge if terrain.ridge is not None else terrain.outer
    pitch = 5*atlas.world_survey.PITCH
    shape = np.array(terrain.outer.shape)
    # First and last samples coincide in both the 8 m and 4 m grids.
    axis = 5000.+np.linspace(-.5,.5,len(ridge))*(shape[0]-1)*pitch
    edge = np.maximum(0.,abs(axis-5000.)-5000.)
    distance = np.hypot(edge[:,None],edge[None,:])
    # Ignore the first 250 metres. This is the outer end of the apron.
    remote = distance >= 2500.
    excess = (ridge-ground)/np.tan(np.deg2rad(angle))-distance
    return dict(pitch_deg=round(angle,4), datum_dm=ground, samples=int(remote.sum()),
                over_square=int((remote & (excess>0.)).sum()),
                clearance_m=round(-.1*float(excess[remote].max()),2))


def solar_paths(height, pitch, x, z, elevation, azimuth, *, reach=240., hops=32, ratio=1.084):
    """Compare the near sun ray with mountain cover beyond its end.

    Ray lengths, receiver heights and pitch are in dm. This tests bilinear
    terrain within the play area. A live voxel, a canopy and the exterior
    landscape can each change the answer. Count them separately in game.
    """
    from scipy.ndimage import map_coordinates

    if (height.ndim != 2 or not height.size or x.shape != z.shape or not x.size
            or not np.isfinite(height).all() or not np.isfinite((pitch, elevation,
            azimuth, reach, ratio)).all() or not 0.02 <= elevation <= np.pi/2
            or pitch <= 0 or reach < 8 or not 1 <= hops <= 64 or ratio <= 1
            or x.min() < 0 or z.min() < 0 or x.max() >= height.shape[1]
            or z.max() >= height.shape[0]):
        raise ValueError("Invalid solar path sampling")
    h = height.astype(np.float64, copy=False)
    dx = np.cos(elevation)*np.sin(azimuth)/pitch
    dz = np.cos(elevation)*np.cos(azimuth)/pitch
    dy = np.sin(elevation)
    start = h[z, x] + .095*pitch

    def clearance(d):
        y = map_coordinates(h, [z+dz*d, x+dx*d], order=1, mode="constant", cval=-np.inf)
        return y-start-d*dy

    # A regular 0.8 m control walk avoids aliasing two exponential schedules.
    near = np.full(x.shape, -np.inf)
    far, approx = near.copy(), near.copy()
    at = np.zeros(x.shape)
    end = int(np.ceil((h.max()-h.min()+32)/dy)) + 8
    for d in range(8, end+1, 8):
        diff = clearance(d)
        if d <= reach:
            near = np.maximum(near, diff)
        else:
            at = np.where(diff > far, d, at)
            far = np.maximum(far, diff)
    for i in range(hops):
        d = (reach + 4.)*ratio**i
        if d > min(end, 6000.):
            break
        approx = np.maximum(approx, clearance(d))

    result = []
    for altitude in (0, 30, 90):
        clear = near <= altitude
        hidden = clear & (far > altitude)
        certain = clear & (far > altitude+pitch)
        missed = hidden & (approx <= altitude)
        result.append(dict(
            height_dm=altitude, near_clear=int(clear.sum()), distant_shadow=int(hidden.sum()),
            deep_shadow=int(certain.sum()), deep_missed=int((certain & missed).sum()),
            missed=int(missed.sum()),
            false_deep=int((clear & (far <= altitude-pitch) & (approx > altitude)).sum()),
            peak_distance_dm=np.percentile(at[hidden], [10, 50, 90]).tolist() if hidden.any() else [],
        ))
    return result


def solar_review(path):
    raw = Path(path).read_bytes()
    _, terrain, _ = atlas.read_relief(raw)
    header = atlas.world_survey.HEADER.unpack_from(raw)
    pitch = atlas.world_survey.PITCH
    field = terrain.inside
    x, z = np.meshgrid(np.arange(4, field.shape[1]-1, 4), np.arange(4, field.shape[0]-1, 4))
    return dict(survey=sha256(raw).hexdigest(), samples_per_sun=x.size, spacing_dm=pitch*4,
                reference_step_dm=8, interior_only=True, reach_dm=240, hops=32, ratio=1.084,
                solar=[dict(elevation=e, azimuth=a,
                            receivers=solar_paths(field, pitch, x, z, e, a))
                       for e, a in (header[9:11], header[11:13])])


def review(path):
    raw = Path(path).read_bytes()
    _, terrain, top = atlas.read_relief(raw)
    bounds = atlas.clip_tiles(terrain)
    sectors = range_views.SECTOR_VIEWS
    original = [c for _,c in range_views.PLAY_VIEWS.values()
                if 0. < c[6] <= 3306 and c[0] > c[3] and c[2] < c[5] and
                abs((c[0]-c[3])/(c[5]-c[2])-162/1110) < .001]
    routes = dict(gameplay_front=original, sectors_front=[c for k,(_,c) in sectors.items()
                                                        if k.startswith("p")],
                  sectors=[c for _,c in sectors.values()])
    extra = range_views.RETURN_VIEWS
    routes['sectors_oblique'] = routes['sectors']+[c for k,(_,c) in extra.items() if k != 'mapdown']
    routes['overhead'] = [extra['mapdown'][1]]
    routes['combined'] = routes['sectors_oblique']+routes['overhead']
    pitch = np.degrees(np.arctan2(692.,np.hypot(162.,1110.)))
    # Close-ups check clipping independently of the fixed whole-map
    # coverage sample. Revisiting a landmark must not inflate coverage.
    def margins(route):
        return {key: near_margin(range_views.STUDY_VIEWS[key][1], terrain, top, bounds)
                for key in range_views.ROUTES[route]}

    return dict(survey=sha256(raw).hexdigest(), pitch_m=4, resolution=[1920,1080],
                terrain_only=True, coverage=visibility(terrain,top,routes,bounds),
                sector_near={k:near_margin(c,terrain,top,bounds) for k,(_,c) in {**sectors,**extra}.items()},
                forest_near={k:near_margin(c,terrain,top,bounds) for k,(_,c) in
                             {**range_views.FOREST_VIEWS, **range_views.SPRUCE_VIEWS}.items()},
                cuts_near=margins("cuts"), heads_near=margins("headland"),
                distant=skyline_margin(terrain,float(pitch)))


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("survey", type=Path)
    parser.add_argument("--sun", action="store_true", help="Audit solar reach for indirect light")
    args = parser.parse_args()
    print(json.dumps((solar_review if args.sun else review)(args.survey), indent=2))
