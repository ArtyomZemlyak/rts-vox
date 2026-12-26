"""Bake diffuse light exchanged by visible slopes of a static heightfield.

This is a receiver-space angular integral over a single-valued surface.
No camera, exposure, game state, fine material normals or time enter the bake.
Light intensities stay separate so the runtime can reuse its own atmosphere.
"""
import math

import numpy as np
from scipy.sparse import csr_matrix


# Directions in (x,z) pairs. Step along the major axis with interpolation
# across the other axis. Half-angle quadrature corrects unequal spacing.
DIRECTIONS = ((1,0),(2,1),(1,1),(1,2),(0,1),(-1,2),(-1,1),(-2,1),
              (-1,0),(-2,-1),(-1,-1),(-1,-2),(0,-1),(1,-2),(1,-1),(2,-1))
RADII = (1,2,3,4,5,6,8,11,15,20,27,36,48,64)


def projected_angle(a, b, slope):
    """Twice the primitive of (a*cos(e) + b*sin(e))*cos(e), t = tan(e).

    e is elevation above the horizontal. a is the horizontal component
    of the unit receiver normal along this azimuth, b its vertical one.
    """
    t = slope
    return a*np.arctan(t) + (a*t + b*t*t)/(1.+t*t)


def form_factors(height, pitch, reach=64, bias=.35, *, surroundings=None):
    """Return a sparse cosine-weighted matrix, sky fraction, normals and bent sky directions.

    At each azimuth, intervals between successive *record* slopes are
    visible, assigned to the nearer terrain when a distant sample is behind
    the current horizon. Crop rays at the map edge, never repeat a border.
    """
    h = np.asarray(height, dtype=np.float32)
    if (h.ndim != 2 or min(h.shape)<2 or max(h.shape)>1024 or not np.isfinite(h).all()
            or not math.isfinite(pitch) or pitch <= 0 or not math.isfinite(bias) or bias < 0
            or not 1 <= reach <= RADII[-1]):
        raise ValueError("Invalid physical heightfield or horizon range")
    dz,dx = np.gradient(h, pitch)
    inv = 1./np.sqrt(1.+dx*dx+dz*dz)
    nx,ny,nz = -dx*inv,inv,-dz*inv
    headings = np.unwrap([math.atan2(z,x) for x,z in DIRECTIONS])
    widths = np.diff(np.r_[headings[-1]-math.tau,headings,headings[0]+math.tau])
    width = (widths[1:]+widths[:-1])/(2*math.tau)
    total = np.zeros_like(h)
    moment = np.zeros((3,*h.shape),dtype=np.float32)
    rows,cols,data = [],[],[]
    depth, stride = h.shape
    if surroundings is not None:
        surroundings.begin()
    for (ux,uz), weight in zip(DIRECTIONS, width, strict=True):
        step = math.hypot(ux,uz)
        a = (nx*ux+nz*uz)/step
        horizon = -a/ny
        integral = projected_angle(a,ny,horizon)
        total += (ny+a*(math.pi/2)-integral)*weight
        major = max(abs(ux),abs(uz))
        for radius in RADII:
            distance = radius*step/major
            fx,fz = ux*radius/major,uz*radius/major
            sx,sz = math.floor(fx),math.floor(fz)
            ex,ez = math.ceil(fx),math.ceil(fz)
            if abs(fx)>stride-1 or abs(fz)>depth-1 or distance>reach:
                break
            left, right = max(-sx,0), min(stride-ex,stride)
            top, bottom = max(-sz,0), min(depth-ez,depth)
            p = np.s_[top:bottom,left:right]
            sample = h[top+sz:bottom+sz,left+sx:right+sx]
            between = (ex,ez)!=(sx,sz)
            if between:
                # The only fractional offsets in these directions are
                # half cells. Interpolate the sender's radiance as well.
                sample = (sample+h[top+ez:bottom+ez,left+ex:right+ex])*.5
            t = (sample-h[p]-bias)/(pitch*distance)
            active = t>horizon[p]
            if not np.any(active):
                continue
            if between:
                # A lower endpoint under the previous horizon must not bleed
                # colour through its higher neighbour. Only the newly visible
                # part of either endpoint participates in the return.
                threshold = h[p]+bias+horizon[p]*(pitch*distance)
            np.maximum(horizon[p],t,out=horizon[p])
            now = projected_angle(a[p],ny[p],horizon[p])
            delta = (now-integral[p])*np.float32(weight)
            integral[p] = now
            y,x = np.nonzero(active & (delta>2e-6))
            idx = ((y+top)*stride+x+left).astype(np.int32)
            f = delta[y,x]
            if between:
                lo = h[top+sz:bottom+sz,left+sx:right+sx][y,x]
                hi = h[top+ez:bottom+ez,left+ex:right+ex][y,x]
                level = threshold[y,x]
                a0 = np.maximum(0.,lo-level)
                a1 = np.maximum(0.,hi-level)
                share = np.divide(a1, a0+a1, out=np.full_like(f,.5), where=(a0+a1)>0.)
                rows.append(idx)
                cols.append(idx+ez*stride+ex)
                data.append(f*share)
                f *= 1.-share
            rows.append(idx)
            cols.append(idx+sz*stride+sx)
            data.append(f)
        # Cosine-weighted first moment of the remaining visible sky. The
        # horizontal and vertical integrals use sin(e) and cos(e) at the
        # final horizon. No terrain samples beyond the silhouette contribute.
        if surroundings is not None:
            horizon = surroundings.extend(ux/step,uz/step,a,ny,weight,horizon)
        ce = 1./np.hypot(1.,horizon)
        se = ce*horizon
        horizontal = a*(2.-3.*se+se**3) + ny*ce**3
        moment[0] += horizontal*(ux*weight/step)
        moment[2] += horizontal*(uz*weight/step)
        moment[1] += (a*ce**3+ny*(1.-se**3))*weight
    transport = csr_matrix((h.size,h.size),dtype=np.float32)
    if data:
        i = np.concatenate(rows)
        j = np.concatenate(cols)
        f = np.concatenate(data) / total.ravel()[i]
        rows.clear()
        cols.clear()
        data.clear()
        transport = csr_matrix((f,(i,j)),shape=transport.shape)
        transport.eliminate_zeros()
    sky = (1.-transport.sum(axis=1).A1).reshape(h.shape)
    if surroundings is not None:
        surroundings.total = total
        sky -= surroundings.excluded/total
    if sky.min() < -1e-4 or not np.isfinite(sky).all():
        raise ValueError("Terrain transfer exceeds the incident hemisphere")
    moment[1] = np.maximum(1e-6,moment[1])
    bent = moment / np.sqrt((moment**2).sum(axis=0))
    return transport, np.clip(sky,0.,1.), (nx,ny,nz), bent

# Linear, diffuse proxies only. Use physical surface IDs. The artist's
# appearance masks and view-dependent PBR details do not feed back into
# the transport calculation.
def diffuse_proxy(material, wet):
    albedo = np.empty((*material.shape,3), dtype=np.float32)
    albedo[:] = (.194,.130,.083)
    for code, rgb in (
        (2, (.244,.224,.200)), (6, (.216,.160,.120)),
        (7, (.146,.149,.063)), (8, (.176,.121,.083)),
        (10, (.084,.055,.036)), (12, (.236,.212,.176)),
    ):
        albedo[material==code] = rgb
    albedo[wet] = (.022,.031,.034)
    return albedo


def propagate(matrix, reflectance, incoming, bounces=2):
    """Irradiance received due to diffuse reflections only.

    The game multiplies the receiver's albedo exactly once, in its PBR
    shader. Here only the previous sender contributes reflectance.
    """
    cells = matrix.shape[0]
    rho = reflectance.reshape(cells,1,3)
    if not 1 <= bounces <= 4 or np.any((rho<0.)|(rho>1.)):
        raise ValueError("Invalid diffuse reflectance or bounce count")
    source = incoming.reshape(cells,-1,1)
    result = 0.
    for _ in range(bounces):
        source = (matrix @ (rho*source).reshape(cells,-1)).reshape(cells,-1,3)
        result = result + source
    return result.reshape(*reflectance.shape[:2],-1,3)


def transfer(height, material, wet, pitch, suns, shadows, *, surroundings=None):
    """Three RGBA maps. RGB stores sqrt(response to unit incident light).

    Sky alpha is sky access. The two sunlight alphas hold the horizontal
    components of the sky direction. This keeps all lighting in one array.
    """
    matrix, sky, (nx,ny,nz), bent = form_factors(height,pitch,surroundings=surroundings)
    incident = [sky]
    for (elevation,azimuth), visibility in zip(suns,shadows,strict=True):
        cos_sun = (nx*math.sin(azimuth)+nz*math.cos(azimuth))*math.cos(elevation)
        cos_sun += ny*math.sin(elevation)
        incident.append(np.maximum(0.,cos_sun)*visibility)
    rho = diffuse_proxy(material,wet)
    response = propagate(matrix,rho,np.stack(incident,axis=2))
    if response.shape[2:]!=(3,3) or not np.isfinite(response).all() or response.max()>1.:
        raise ValueError("Invalid transfer for the sky and two sun directions")
    coefficients = np.moveaxis(np.sqrt(response),2,0)
    aux = np.stack((sky,.5+.5*bent[0],.5+.5*bent[2]))
    return np.concatenate((coefficients,aux[...,None]),axis=3)
