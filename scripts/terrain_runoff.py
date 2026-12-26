"""Split seasonal runoff between neighbouring downhill samples.

This is an offline terrain guide. The simulation owns water volume. A cell
receives one unit of rain, passes some of it down every descending slope
and keeps the rest in the soil. Local minima, including flats, are sinks.
"""
import numpy as np


def contributing_area(height, transmit=1.):
    """Return rainfall plus inflow in cell equivalents at every sample.

    Relative weight is slope to the power 1.5. Diagonals are longer both
    for the slope and for transmission. Visit cells only after all of
    their higher neighbours have contributed. Strict descent rules out
    cycles. No water wraps from one edge of the survey to the other.
    """
    h = np.asarray(height, dtype=np.float64)
    if (h.ndim != 2 or not h.size or not np.isfinite(h).all()
            or not np.isscalar(transmit) or not 0. <= transmit <= 1.):
        raise ValueError("Invalid runoff field or transmission")
    rows, cols = h.shape
    border = np.pad(h,1,mode="edge")
    slopes = np.zeros((h.size,8),dtype=np.float64)
    uphill = np.zeros(h.size,dtype=np.int8)
    steps = np.array([(-1,0),(0,1),(1,0),(0,-1),(-1,-1),(-1,1),(1,1),(1,-1)])
    offset = steps[:,0]*cols+steps[:,1]
    length = np.hypot(*steps.T)
    for k,(dz,dx) in enumerate(steps):
        diff = h - border[1+dz:1+rows+dz,1+dx:1+cols+dx]
        # Clamping a diagonal to the edge would count the cardinal twice.
        if dz:
            diff[0 if dz<0 else -1,:] = 0.
        if dx:
            diff[:,0 if dx<0 else -1] = 0.
        uphill += diff.ravel() < 0.
        fall = np.maximum(0.,diff.ravel())/length[k]
        slopes[:,k] = fall*np.sqrt(fall)
    weights = slopes.sum(axis=1)
    weights[weights == 0.] = 1.
    slopes /= weights[:,None]
    slopes *= np.power(float(transmit),length)
    area = np.ones(h.size,dtype=np.float64)
    if transmit == 0.:
        return area.reshape(h.shape)
    frontier = np.flatnonzero(uphill == 0)
    while frontier.size:
        parents,edges = np.nonzero(slopes[frontier])
        src = frontier[parents]
        dst = src+offset[edges]
        np.add.at(area, dst, area[src]*slopes[src,edges])
        np.subtract.at(uphill,dst,1)
        frontier = np.unique(dst[uphill[dst] == 0])
    return area.reshape(h.shape)
