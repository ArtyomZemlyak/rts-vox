"""Sparse, post-bake LA paint in GroundSurvey coordinates, independent of the scene.

Channel 0 is the target byte, channel 1 the source-over weight. Untouched
samples must stay transparent, including on old imported maps.
"""
from itertools import groupby

import numpy as np
from scipy.ndimage import maximum_filter

if __package__:
    from . import studio_land, studio_map
else:
    import studio_land
    import studio_map


def _ease(a, b, value):
    t = np.clip((value-a)/(b-a), 0., 1.)
    return t*t*(3.-2.*t)


def _groups(rows):
    # Ordered cuts belong to their stamp. A forest command may place many
    # trees far apart, each a contiguous stem followed by crown tiers.
    for _, group in groupby(rows, key=lambda r: r[8]):
        batch = []
        for row in group:
            if row[6] == studio_land.WATER:
                if batch:
                    yield batch
                    batch = []
                yield [row]
            else:
                if row[6] == 5 and row[7] == "pine" and batch:
                    yield batch
                    batch = []
                batch.append(row)
        if batch:
            yield batch


def _editable(project, x, z, pitch):
    """Leave graded roads untouched, even where an outer needle halo reaches."""
    ox, oz = project["origin"]
    x1 = ox+project["cols"]*project["cell"]
    z1 = oz+project["rows"]*project["cell"]
    open_ = ((x >= ox) & (x < x1))[None, :] & ((z >= oz) & (z < z1))[:, None]
    for road in project.get("roads", ()):
        radius = .5*(road["width"]+pitch)
        for (a, b), (u, w) in zip(road["points"], road["points"][1:]):
            i = slice(*x.searchsorted([min(a, u)-radius, max(a, u)+radius+1]))
            j = slice(*z.searchsorted([min(b, w)-radius, max(b, w)+radius+1]))
            dx, dz = u-a, w-b
            px, pz = x[None, i]-a, z[j, None]-b
            t = np.clip((px*dx+pz*dz)/max(1, dx*dx+dz*dz), 0., 1.)
            open_[j, i] &= (px-dx*t)**2+(pz-dz*t)**2 > radius**2
    return open_


def _footprint(project, heights, offset, bounds, batch):
    """Replay the two voxels straddling the local ground surface.

    An air operation at grade removes a wall, but leaves the recessed deck
    immediately below it. Buried ore and overhanging balconies cast no pad.
    Water seed cuboids may reach into dry ground; only submerged columns count.
    """
    x, z, u, w = bounds
    ox, oz = project["origin"]
    cell = project["cell"]
    if project.get("interpolated", True):
        callback = None
        if offset is not None:
            for patch in project["relief"]:
                a, b = patch["origin"]
                nx, nz = patch["size"]
                c = patch["cell"]
                if a < u and b < w and x < a+(nx-1)*c and z < b+(nz-1)*c:
                    callback = offset
                    break
        ground = studio_land.ground_window(heights, cell, x-ox, z-oz, u-ox, w-oz, offset=callback)
    else:
        ground = heights[np.ix_((np.arange(z, w)-oz)//cell, (np.arange(x, u)-ox)//cell)]
    if batch[0][6] == studio_land.WATER:
        return ground < batch[0][4]
    top = np.zeros_like(ground, bool)
    floor = top.copy()
    for a, y, b, c, v, d, mat, *_ in batch:
        if a >= u or c <= x or b >= w or d <= z:
            continue
        at = np.s_[max(b-z, 0):min(d, w)-z, max(a-x, 0):min(c, u)-x]
        h = ground[at]
        top[at][(y <= h) & (h < v)] = bool(mat)
        floor[at][(y < h) & (h <= v)] = bool(mat)
    return top | floor


def _canopy(batch, x, z, pitch, litter, shade):
    stem = batch[0]
    if stem[6] != 5 or stem[7] != "pine":
        return
    tiers = [r for r in batch if r[6] == 4 and r[7] == "pine"]
    if not tiers:
        return
    cx, cz = .5*(stem[0]+stem[3]), .5*(stem[2]+stem[5])
    rx = .5*max(r[3]-r[0] for r in tiers)
    rz = .5*max(r[5]-r[2] for r in tiers)
    # Real crown extents plus scattering across the drip line. Even a crown
    # narrower than one survey pixel has a fractional footprint.
    spread = .48*pitch + min(10., .095*(max(r[4] for r in tiers)-stem[1]))
    i = slice(*x.searchsorted([cx-rx-spread, cx+rx+spread+1]))
    j = slice(*z.searchsorted([cz-rz-spread, cz+rz+spread+1]))
    q = np.hypot((x[None, i]-cx)/(rx+spread), (z[j, None]-cz)/(rz+spread))
    density = min(1., 2.*np.sqrt(rx*rz)/pitch)
    needles = .91*density*(1.-_ease(.14, 1., q))
    roots = .92*density*(1.-_ease(.11, .78, q))
    np.maximum(litter[j, i], needles, out=litter[j, i])
    np.maximum(shade[j, i], roots, out=shade[j, i])


def layers(project, rows, grass, pitch):
    """Return sparse paint arrays for world_build.apply_masks, in absolute dm.

    project['heights'] is the final packed grid after all brushes, either flat
    or [z,x]. originalCount disambiguates new water rows without command IDs.
    Existing geometry and generated forest are already represented upstream.
    """
    width, _, depth = project["size"]
    if type(pitch) is not int or pitch <= 0 or width % pitch or depth % pitch:
        raise ValueError("Map must contain complete GroundSurvey pixels")
    cell = project["cell"]
    shape = project["rows"], project["cols"]
    if grass.shape != shape or grass.dtype != np.uint8 or ((grass > 100) & (grass != 255)).any():
        raise ValueError("Invalid grass override grid")
    old = project.get("originalCount")
    if old is not None and (type(old) is not int or not 0 <= old <= len(rows)):
        raise ValueError("Invalid count of original blocks")
    added = rows[old:] if old is not None else [r for r in rows if r[8] >= 0]
    authored = grass.any()
    if not added and not authored:
        return {}
    ox, oz = project["origin"]
    x = np.arange(width//pitch)*pitch+pitch//2
    z = np.arange(depth//pitch)*pitch+pitch//2
    valid = _editable(project, x, z, pitch)
    density = grass[np.ix_(((z-oz)//cell).clip(0, shape[0]-1),
                           ((x-ox)//cell).clip(0, shape[1]-1))]
    live = (density != 0) & valid
    if authored and not live.any():
        raise ValueError("The grass stroke covers no editable survey sample. Increase its radius.")
    # The source plan already protects existing footprints. Do not bake
    # a second copy of pre-existing procedural cover or trees during replay.
    cover = np.zeros(valid.shape, "f")
    hard, shade, litter = cover.copy(), cover.copy(), cover.copy()
    if added:
        if "heights" not in project:
            raise ValueError("Final height samples are required for object contact")
        heights = np.asarray(project["heights"], np.int32).reshape(shape)
        offset = studio_map.residual(project)
        # Keep temporary dm grids bounded even for a single large water box.
        tile = max(1, 512//pitch)*pitch
        for group in _groups(added):
            l = max(ox, min(a[0] for a in group))
            t = max(oz, min(a[2] for a in group))
            r = min(width, ox+shape[1]*cell, max(a[3] for a in group))
            b = min(depth, oz+shape[0]*cell, max(a[5] for a in group))
            active = False
            for j in range(t//pitch*pitch, b, tile):
                for i in range(l//pitch*pitch, r, tile):
                    u, w = min(r, i+tile), min(b, j+tile)
                    a, c = max(i, l), max(j, t)
                    if a >= u or c >= w:
                        continue
                    footprint = _footprint(project, heights, offset, (a, c, u, w), group)
                    if not footprint.any():
                        continue
                    active = True
                    nz, nx = (w-j+pitch-1)//pitch, (u-i+pitch-1)//pitch
                    patch = np.zeros((nz*pitch, nx*pitch), bool)
                    patch[c-j:w-j, a-i:u-i] = footprint
                    fraction = patch.reshape(nz, pitch, nx, pitch).mean(axis=(1, 3))
                    inside = patch[pitch//2::pitch, pitch//2::pitch]
                    # A thin root may miss every centre. Integrate its occupied
                    # area too, while forcing the exact contact to bare soil.
                    amount = np.maximum(inside, _ease(0., .48, fraction))
                    at = np.s_[j//pitch:j//pitch+nz, i//pitch:i//pitch+nx]
                    np.maximum(cover[at], amount, out=cover[at])
                    if group[0][7] != "pine":
                        np.maximum(hard[at], amount, out=hard[at])
            if active:
                _canopy(group, x, z, pitch, litter, shade)
    # A soft, single-pixel contact margin is weaker than explicit paint.
    # In the actual footprint, collision and wetness win over any brush.
    edge = .16*maximum_filter(cover, 3, mode="constant", cval=0.)
    attenuation = np.maximum(cover, np.maximum(shade, edge))
    lum = np.where(density == 255, 0, (density.astype(np.uint16)*255+50)//100)
    result = {}
    weight = np.where(live, 255, np.rint(255*attenuation))*valid
    if weight.any():
        value = np.where(live, np.rint(lum*(1.-cover)), 0)
        result["grass"] = np.stack((value, weight), axis=-1).astype("u1")
    needles = np.rint(255*litter*(1.-hard))*valid
    if needles.any():
        # White with finite alpha increases litter monotonically. Existing
        # dark and light details survive, adjacent crowns never double count.
        result["forest_litter"] = np.stack((np.where(needles > 0, 255, 0), needles), axis=-1).astype("u1")
    return result
