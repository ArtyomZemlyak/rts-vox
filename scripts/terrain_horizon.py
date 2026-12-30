"""Directional occlusion and sky access on the exterior relief grids.

All elevation sources are sampled in world decimetres. Light rays can
cross a strip seam, the playable area, and the transition to the 5x grid.
The GPU still owns local tree shadows, dynamic cloud shadows and exposure.
"""
import math
import numpy as np
from scipy.ndimage import map_coordinates

if __package__:
    from . import terrain_belt, terrain_crags
    from .terrain_light import projected_angle, diffuse_proxy
else:
    import terrain_belt, terrain_crags
    from terrain_light import projected_angle, diffuse_proxy


FIELDS = (
    ("ridge_golden", "ridge_dusk", "ridge_sky", "ridge_crest"),
    ("belt_golden", "belt_dusk", "belt_sky", "belt_crest"),
)


def smooth(t):
    t = np.clip(t, 0., 1.)
    return t*t*(3.-2.*t)


def sample(field, x, z, *, fill=None):
    if fill is None:
        return map_coordinates(field, (z, x), order=1, mode="nearest")
    return map_coordinates(field, (z, x), order=1, mode="constant", cval=fill)


class Relief:
    """Continuous query in units of one fine survey cell, centred at i+0.5."""
    def __init__(self, inside, outer, belt, ridge=None):
        self.inside, self.outer, self.belt = (np.asarray(h, dtype="f") for h in (inside, outer, belt))
        self.nz, self.nx = inside.shape
        self.n = max(self.nz, self.nx)
        self.rings = terrain_belt.rings(self.nz)
        self.ridge = ridge
        if ridge is not None and (ridge.shape != (2*self.nz-1,2*self.nx-1)
                                  or not np.isfinite(ridge).all()):
            raise ValueError("Invalid detailed ridge")
        if (min(inside.shape)<2 or inside.shape!=outer.shape or inside.shape!=belt.shape
                or any(not np.isfinite(a).all() for a in (inside, outer, belt))):
            raise ValueError("Invalid exterior height arrays")

    def coarse(self, x, z):
        # The outside edge of the height map is open sky, never a repeated wall.
        a,b = .2*x+.4*self.nx-.5, .2*z+.4*self.nz-.5
        if self.ridge is not None:
            return sample(self.ridge, 2.*a, 2.*b, fill=-1.e6)
        return sample(self.outer, a, b, fill=-1.e6)

    def at(self, x, z):
        u, v = x/self.nx, z/self.nz
        dx = np.maximum(-u, u-1.)
        dz = np.maximum(-v, v-1.)
        r = np.maximum(dx, dz)
        result = self.coarse(x, z)
        middle = r<=0.
        if middle.any():
            result[middle] = sample(self.inside, x[middle]-.5, z[middle]-.5)
        strip = (r>0.) & (r*self.n<self.rings)
        if strip.any():
            lateral = dx[strip]>=dz[strip]
            a, b, q = u[strip], v[strip], r[strip]
            side = np.where(lateral, 2+(a>1.).astype("f"), (b>1.).astype("f"))
            along = (np.where(lateral,b,a)+q)/(1.+2.*q)
            result[strip] = sample(self.belt, along*(self.nx-1), side*(self.rings+1)+q*self.n)
        return result


class Surroundings:
    """Extra horizon *outside* the finite battlefield, in survey texels.

    Rays start at the rectangle exit. A high peak must cast the same
    shadow on either side of the border. Testing the centre again would
    double count its form factors. At a cliff the actual exit varies per
    receiver, so a held copy of the last row is not a valid continuation.
    """
    def __init__(self, inside, outer, belt, pitch, ridge=None):
        def height(grid):
            code = np.rint(np.asarray(grid[...,:2],"d")*255.).astype("f")
            return code[...,0]+256.*code[...,1]
        self.relief = Relief(inside, height(outer), height(belt), ridge)
        self.pitch = pitch
        z,x = np.indices(inside.shape, dtype='f')
        self.x, self.z = x+.5, z+.5
        self.excluded = np.zeros_like(inside,dtype="f")
        self.visible = []

    def begin(self):
        self.excluded.fill(0.)
        self.visible.clear()

    def slope(self, dx, dz, *, solar=False):
        x,z = self.x, self.z
        terrain = self.relief
        def exit_distance(q, extent, direction):
            if abs(direction)<1.e-6:
                return np.inf
            return ((extent if direction>0 else 0.)-q)/direction
        start = np.minimum(exit_distance(x,terrain.nx,dx), exit_distance(z,terrain.nz,dz))
        best = np.full(x.shape,-1.e6,dtype='f')
        span = np.zeros_like(x)
        # Trace from the exit into the belt, then on through both ridges.
        # Limit the azimuth quadrature for the sky, which is much broader.
        reach = min(2200.,3.55*terrain.n)
        distances = radii(.9,reach) if solar else (
            .75, 2., 4., 7., 12., 20., 33., 53., 88., 140.,
            193., 260., 348., 458., 590., 737., 901., 1084., 1290., 1540., 1810., 2080.)
        bias = self.pitch*(.095 if solar else .05)
        for travel in distances:
            if travel>reach:
                break
            dist = start+travel
            hit = terrain.at(x+dx*dist, z+dz*dist)
            angle = (hit-terrain.inside-bias)/(self.pitch*dist)
            if not solar:
                np.copyto(span,dist,where=angle>best)
            np.maximum(best, angle, out=best)
        return best if solar else (best, span)

    def sun(self, elevation, azimuth):
        dx,dz = math.sin(azimuth), math.cos(azimuth)
        peak = self.slope(dx, dz, solar=True)
        # Compare *actual* cells on the way out. Extending an edge sample
        # along a diagonal creates an invisible wall beyond the battlefield.
        # Both intervals use the angular solar disk of the exterior solver.
        terrain = self.relief
        reach = min(2200., math.hypot(terrain.nx, terrain.nz))
        for distance in radii(1., reach):
            h = sample(terrain.inside, self.x-.5+dx*distance, self.z-.5+dz*distance,
                       fill=-1.e6)
            slope = (h-terrain.inside-.095*self.pitch)/(self.pitch*distance)
            np.maximum(peak, slope, out=peak)
        return smooth(.5+(elevation-np.arctan(peak))/.047)

    def extend(self, ux, uz, a, ny, weight, horizon):
        """Add only the newly covered portion of the projected hemisphere."""
        slope, distance = self.slope(ux,uz)
        after = np.maximum(horizon,slope)
        extra = projected_angle(a,ny,after)-projected_angle(a,ny,horizon)
        new = np.maximum(extra,0.)*np.float32(weight)
        self.excluded += new
        # A single radiance sample represents the exposed interval in
        # this direction. Keep it only if the wall can exchange light.
        i = np.flatnonzero(new>2.e-6).astype("i")
        if i.size:
            self.visible.append((i,ux,uz,distance.ravel()[i],new.ravel()[i]))
        return after

    def reflect(self, planes, suns, *, snow_line=None, alpine=False):
        """One exchange with exterior rock. The locals already contain
        their mutually visible exchanges. No light from behind a nearer
        object and no second albedo on the material receiving this light.
        """
        outer, belt = exterior_emitters(planes,suns,snow_line=snow_line,alpine=alpine)
        h = self.relief.inside
        senders = [Relief(np.zeros_like(h),outer[...,i],belt[...,i]) for i in range(4)]
        bounce = np.zeros((h.size,3,3), dtype="f")
        for idx,dx,dz,dist,weight in self.visible:
            x,z = self.x.ravel()[idx]+dx*dist, self.z.ravel()[idx]+dz*dist
            rgb = np.stack([s.at(x,z) for s in senders],axis=1)
            warmth = np.clip(rgb[:,3]/np.maximum(1.e-6, rgb[:,:3].sum(1)),0.,1.)
            tint = np.array([.94,1.,1.15],dtype='f')+warmth[:,None]*np.array([.54,-.09,-.63],dtype='f')
            tint /= (tint*np.array([.2126,.7152,.0722],dtype='f')).sum(1,keepdims=True)
            fac = weight/self.total.ravel()[idx]
            bounce[idx] += (rgb[:,[2,0,1]]*fac[:,None])[...,None]*tint[:,None,:]
        old = planes[8:11,...,:3].astype("f")/255.
        out = old*old + bounce.transpose(1,0,2).reshape(old.shape)
        if not np.isfinite(out).all() or out.min() < 0. or out.max()>1.:
            raise ValueError("Invalid return flux onto battlefield")
        planes[8:11,...,:3] = np.rint(np.sqrt(out)*255.).astype("u1")


def radii(start, end):
    d = start
    while d < end:
        yield d
        d += max(start, .115*d)


def integrate(relief, x, z, h, stride, pitch, suns, *, senders=None):
    """Cosine-weighted sky and a separate, biased sun occlusion per light.

    The tangent plane is the lower integration limit, so an unobstructed
    inclined plane is not occluded by its own uphill side. No normal map or
    albedo is included in the visibility pass. For the optional second pass,
    integrate light from successive visible intervals using that exact horizon.
    No contribution from the receiver's albedo is baked into the result.
    """
    def ray(dx, dz, distance):
        return relief.at(x+dx*distance, z+dz*distance)

    def diff(a, b):
        return (np.where(a>-1.e5,a,h)-np.where(b>-1.e5,b,h))/(2.*pitch*stride)

    gx = diff(ray(1,0,stride),ray(-1,0,stride))
    gz = diff(ray(0,1,stride),ray(0,-1,stride))
    ny = 1./np.sqrt(1.+gx*gx+gz*gz)
    reach = min(1100., 4.*relief.n)
    sky = np.zeros_like(h)
    total = np.zeros_like(h)
    crest = np.zeros_like(h)
    returned = np.zeros((*h.shape,4),dtype="f") if senders is not None else None
    for i in range(12):
        dx, dz = math.sin(i*math.pi/6), math.cos(i*math.pi/6)
        slope = gx*dx+gz*dz
        a = -slope*ny
        limit = slope
        pm = ny+a*(math.pi/2)
        total += pm-projected_angle(a,ny,slope)
        for radius in (1, 2, 3, 5, 8, 12, 18, 27, 40, 60, 90, 135, 200):
            distance = stride*radius
            if distance>reach:
                break
            hit = ray(dx, dz, distance)
            angle = (hit-h-.05*pitch*stride)/(pitch*distance)
            if returned is not None:
                # The band below the previous record slope is occluded.
                # A distant wall behind a closer lip cannot send twice.
                s = np.nonzero(angle>limit)
                if s[0].size:
                    delta = (projected_angle(a[s],ny[s],angle[s])
                             - projected_angle(a[s],ny[s],limit[s]))
                    values = senders(x[s]+dx*distance, z[s]+dz*distance)
                    returned[s] += np.maximum(delta,0.)[:,None]*values
            limit = np.maximum(limit, angle)
            if returned is None and radius in (3,12):
                crest += np.where(hit>-1.e5, np.clip((h-hit)/(pitch*distance),-1.,1.), 0.)
        if returned is None:
            sky += pm-projected_angle(a,ny,limit)
    if returned is not None:
        return returned/np.maximum(total[...,None],1.e-6)
    result = np.empty((*h.shape,4),dtype="f")
    result[...,2] = np.clip(sky/np.maximum(total,1.e-6),0.,1.)
    result[...,3] = np.clip(.5+1.6*crest/24.,0.,1.)
    for index, (elevation, azimuth) in enumerate(suns):
        dx, dz = math.sin(azimuth), math.cos(azimuth)
        horizon = np.full_like(h, -1.e6)
        for distance in radii(stride,reach):
            hit = ray(dx, dz, distance)
            horizon = np.maximum(horizon, (hit-h-.095*pitch*stride)/(pitch*distance))
        # Smooth angular transmission, filtered at runtime on the same
        # footprint as the height. Offset avoids self-shadow on flat tops.
        result[..., index] = smooth(.5+(elevation-np.arctan(horizon))/.047)
    return result


def encode(base, pitch, suns, *, senders=None, ridge=None):
    """Append two RGBA8 planes to an already quantised fourteen-plane survey."""
    if (base.ndim!=4 or base.shape[0]!=14 or base.shape[3]!=4 or base.dtype!=np.uint8
            or not math.isfinite(pitch) or pitch<=0 or len(suns)!=2
            or not np.isfinite(suns).all()):
        raise ValueError("Invalid horizon inputs")

    def height(layer, k):
        a = base[layer]
        return a[..., k].astype("f")+256.*a[..., k+1].astype("f")

    relief = Relief(height(0,2),height(11,0),height(13,0),ridge)
    nz, nx = relief.outer.shape
    if not relief.rings or not np.any(relief.outer):
        raise ValueError("Cannot bake an absent exterior")
    z, x = np.indices((nz,nx), dtype="f")
    far = integrate(relief,(x+.5)*5.-2.*nx,(z+.5)*5.-2.*nz,relief.outer,5.,pitch,suns,senders=senders)
    count = 4*(relief.rings+1)
    u, v = terrain_belt.coordinates(z[:count].astype("i"),x[:count],nz,nx)
    u, v = u.astype("f"), v.astype("f")
    detail = integrate(relief,u*nx,v*nz,relief.belt[:count],1.,pitch,suns,senders=senders)
    if senders is not None:
        # The GPU bilinearly interpolates encoded texels, so reconcile edges
        # only after the square root to match the far field at sub-texel UVs.
        for value in (far,detail):
            if not np.isfinite(value).all() or value.min()<0. or value.max()>1.:
                raise ValueError("Invalid exterior one-bounce response")
            np.sqrt(value,out=value)
    # Match the distant triangle ring exactly at the join and at all four
    # corners, even if a bilinear sample falls between coarse texels.
    fraction = smooth((relief.rings-z[:count]%(relief.rings+1))/min(18.,.25*relief.rings))
    near = np.zeros_like(far)
    for k in range(4):
        distant = sample(far[...,k], (.4+.2*u)*nx-.5, (.4+.2*v)*nz-.5)
        near[:count,:,k] = distant+(detail[...,k]-distant)*fraction
    sides = near[:count].reshape(4,-1,nx,4)
    for i,a,j,b in [(0,0,2,0),(0,-1,3,0),(1,0,2,-1),(1,-1,3,-1)]:
        sides[i,:,a] = sides[j,:,b] = .5*(sides[i,:,a]+sides[j,:,b])
    return np.rint(np.clip(np.stack([far,near]),0.,1.)*255.).astype("u1")


RETURN_FIELDS = (
    ("ridge_return_golden", "ridge_return_dusk", "ridge_return_sky", "ridge_return_warm"),
    ("belt_return_golden", "belt_return_dusk", "belt_return_sky", "belt_return_warm"),
)


def outgoing(normal, visibility, high, suns, *, material=None, wet=None, ice=None):
    """First reflected irradiance of the *sender*, before the form factor.

    Two chromatic bases (sandstone and upper grey ridges) share one
    energy-weighted warm fraction. Four channels suffice for a diffuse
    sky and two independent sun positions. No captured lighting or view.
    """
    nx, nz = np.moveaxis(normal.astype("f")*(2./255.)-1., 2, 0)
    ny = np.sqrt(np.maximum(0., 1.-nx*nx-nz*nz))
    # Keep a nearly horizontal decoded normal unit-length despite the
    # last half-step of a UNORM8 component at a cliff.
    inv = 1./np.sqrt(np.maximum(1., nx*nx+ny*ny+nz*nz))
    nx, nz = nx*inv, nz*inv
    if material is None:
        rho = .127 + .033*high - .028*(1.-ny)
        warm = 1.-high
        if ice is not None:
            rho += (.728-rho)*ice
            warm *= 1.-ice
    else:
        albedo = diffuse_proxy(material, wet)
        rho = albedo[...,0]*.2126 + albedo[...,1]*.7152 + albedo[...,2]*.0722
        warm = np.clip((albedo[...,0]-albedo[...,2])/.105, 0., 1.)
    out = np.empty((*ny.shape,4),dtype="f")
    for k,(elevation,azimuth) in enumerate(suns):
        ndl = (nx*math.sin(azimuth)+nz*math.cos(azimuth))*math.cos(elevation)+ny*math.sin(elevation)
        out[...,k] = rho*np.maximum(0.,ndl)*visibility[...,k]
    out[...,2] = rho*visibility[...,2]*(.58+.42*ny)
    out[...,3] = out[...,:3].sum(axis=2)*warm
    return out


def ice_share(normal, horizon, above, *, alpine=False):
    """Late snow for diffuse transfer. Fine wind streaks belong to the shader."""
    nx, nz = np.moveaxis(normal.astype("f")*(2./255.)-1., 2, 0)
    up = np.sqrt(np.maximum(0.,1.-nx*nx-nz*nz))
    shelter = 1.-horizon[...,2].astype("f")/255.
    crest = horizon[...,3].astype("f")/255.-.5
    lee = nx*.73-nz*.68
    drift = np.clip(.92*shelter-1.11*crest,-.33,.6)
    packed = above+369.*lee+890.*drift
    winter = smooth((packed+860.)/1830.)
    # Wind scours high aspects down to rock. Preserve snow on the
    # floor of sheltered bowls below the regional snow line. The small
    # exposed discontinuities are evaluated when shading the actual face.
    foot = up+.055*lee+.116*drift+.024*winter
    if alpine:
        # Same broad snow lobes as gas_draw. The static diffuse pass
        # omits surface-map drift and the normal map's fine scour marks.
        high = smooth((above-170.)/1890.)
        bed = foot+.13*drift-.09*crest
        firn = smooth((bed+.107*high-.335)/.315)
        load = smooth((winter+.39*bed+.16*drift-.706)/.346)
        return firn*load*smooth((up-.18)/.235)*smooth((above+1570.)/1020.)
    base = smooth((foot-.539)/.329)
    return base*smooth((winter+.52*foot-.845)/.472)*smooth((above+1570.)/1020.)


def exterior_emitters(planes, suns, *, snow_line=None, alpine=False):
    if snow_line is not None and not np.isfinite(snow_line):
        raise ValueError("Provide a finite snow line in decimetres")
    base_y = float(np.median(planes[0,...,2].astype("f")+256.*planes[0,...,3].astype("f")))
    def emitter(grid, horizon):
        height = planes[grid,...,0].astype("f")+256.*planes[grid,...,1].astype("f")
        normal, light = planes[grid,...,2:], planes[horizon]
        high = smooth((height-base_y-710.)/1200.)
        ice = None if snow_line is None else ice_share(normal,light,height-snow_line,alpine=alpine)
        return outgoing(normal,light[...,:3].astype("f")/255.,high,suns,ice=ice)
    return emitter(11,14), emitter(13,15)


def bake_return(planes, pitch, suns, material, wet, *, snow_line=None, ridge=None, alpine=False):
    """Cosine-weighted light from static rock and earth, one diffuse bounce.

    Use the same coordinate transforms, interpolation and outgoing areas
    for all channels, including shadowed and submerged interior senders.
    """
    if planes.ndim!=4 or len(planes)!=16 or planes.dtype!=np.uint8 or planes.shape[-1]!=4:
        raise ValueError("First bake both horizons")
    if material.shape!=planes.shape[1:3] or wet.shape!=material.shape:
        raise ValueError("Mismatched ground material or water fields")

    sky = planes[8,...,3:4]
    incident = np.concatenate((planes[3,...,:2],sky),axis=-1).astype("f")/255.
    centre = outgoing(planes[0,...,:2], incident, None, suns, material=material, wet=wet)
    outer, belt = exterior_emitters(planes,suns,snow_line=snow_line,alpine=alpine)
    charts = [Relief(centre[...,k],outer[...,k],belt[...,k]) for k in range(4)]

    def senders(x,z):
        return np.stack([c.at(x,z) for c in charts],axis=-1)

    return encode(planes[:14],pitch,suns,senders=senders,ridge=ridge)


def audit_seams(planes):
    """Trace every corner pair and the outer rim independently of the baker.

    WGSL switches from expanding rows to the 5x grid at the final vertex.
    Integer heights are decimetres and light is linear UNORM8. A single
    broken vertex must fail even when the average over the route is fine.
    """
    if planes.ndim != 4 or planes.shape[0] not in (16,18,22,23,24) or planes.shape[-1] != 4 or planes.dtype != np.uint8:
        raise ValueError("Expected a horizon or reflected-light RGBA8 survey")
    nz, nx = planes.shape[1:3]
    rows = terrain_belt.rings(nz) + 1
    if rows < 12 or nx < 2:
        raise ValueError("Missing fine exterior strips")

    def strip(i):
        return planes[i, :4*rows].reshape(4, rows, nx, 4)

    h, light = strip(13), strip(15)
    fields = [("height or normal", h), ("irradiance", light)]
    if len(planes)>=18:
        fields.append(("diffuse return", strip(17)))
    for i, a, j, b in ((0, 0, 2, 0), (0, -1, 3, 0), (1, 0, 2, -1), (1, -1, 3, -1)):
        for name, field in fields:
            bad = np.flatnonzero((field[i, :, a] != field[j, :, b]).any(axis=1))
            if bad.size:
                raise ValueError(f"{name} mismatch at corner {i}/{j}, ring {bad[0]}")

    r = (rows - 1) / max(nx, nz)
    along = np.linspace(-r, 1 + r, nx)
    lo, hi = np.full(nx, -r), np.full(nx, 1 + r)
    u = np.stack((along, along, lo, hi))
    v = np.stack((lo, hi, along, along))
    x, z = (u*.2 + .4)*nx - .5, (v*.2 + .4)*nz - .5

    def residual(name, edge, coarse, budget):
        delta = np.abs(edge - sample(coarse.astype("f"), x, z))
        side, col = np.unravel_index(delta.argmax(), delta.shape)
        peak = float(delta[side, col])
        if peak > budget:
            raise ValueError(f"{name} mismatch at outer rim, side {side}, vertex {col}, error {peak:.4f}")
        return peak

    def height(a):
        return a[..., 0].astype("f") + a[..., 1].astype("f")*256.

    if len(planes) >= 22:
        dense = terrain_crags.decode(planes[18:22], height(planes[11]))
        # Integer midpoints may differ by 5 cm after the second rounding.
        if np.max(np.abs(sample(dense,2*x,2*z)-sample(height(planes[11]),x,z))) > .511:
            raise ValueError("Detailed ridge misses perimeter")
    peak = residual("height", height(h[:, -1]), height(planes[11]), .51)
    values = {name: residual(name, light[:, -1, :, k].astype("f"), planes[14, ..., k], 1.01)
              for k, name in enumerate(FIELDS[0])}
    if len(planes)>=18:
        reflect = strip(17)
        for k,name in enumerate(RETURN_FIELDS[0]):
            values[name] = residual(name, reflect[:, -1, :, k].astype("f"), planes[16, ..., k], 1.01)
    return dict(corner_pairs=4*rows, rim_vertices=4*nx,
                max_height_error_dm=peak, max_channel_error_unorm8=values)
