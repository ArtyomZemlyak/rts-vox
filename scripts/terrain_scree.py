"""Source and deposition of scree on surveyed playable ground, in decimetres.

The two sediment classes follow the same downhill graph. Each class keeps
its mass at every step. This models *appearance* of undisturbed ground.
It never grades the playable surface, creates an obstacle or moves water.
"""
import numpy as np
from scipy.ndimage import gaussian_filter
from scipy.sparse import csr_matrix


FIELDS = ("scarp", "fresh_break", "block_fan", "silt_fan")


def ramp(lo, hi, v):
    t = np.clip((v-lo)/(hi-lo), 0., 1.)
    return t*t*(3.-2.*t)


def falls(h, pitch):
    """Split across lower neighbours. Steeper slopes focus the fall line."""
    h = np.asarray(h, dtype='f')
    if (h.ndim != 2 or min(h.shape) < 3 or not np.isfinite(h).all()
            or not np.isfinite(pitch) or pitch <= 0):
        raise ValueError("Invalid surface for hillslope transport")
    top = np.zeros_like(h)
    ids = np.arange(h.size, dtype=np.int32).reshape(h.shape)
    edges = []

    def window(n):
        return slice(max(0, -n), min(0, -n) or None)

    for dz, dx in ((0,1),(1,0),(1,1),(1,-1)):
        a = (window(dz), window(dx))
        b = (window(-dz), window(-dx))
        grade = (h[a]-h[b]) / (pitch*float(np.hypot(dz, dx)))
        np.maximum(top[a], grade, out=top[a])
        np.maximum(top[b], -grade, out=top[b])
        nz = grade != 0.
        inc = grade[nz] > 0.
        i, j = ids[a][nz], ids[b][nz]
        edges.append((np.where(inc, i, j), np.where(inc, j, i), np.abs(grade[nz])))
    send, recv, downhill = (np.concatenate(part) for part in zip(*edges))
    # Divide by the local maximum *before* exponentiation. A very small
    # positive descent still has at least one well-conditioned weight.
    grade = top.ravel()[send]
    w = (downhill/grade)**(1.37+3.46*ramp(.15, .81, grade))
    total = np.bincount(send, weights=w, minlength=h.size)
    m = csr_matrix(((w/total[send]).astype('f'), (recv, send)), shape=(h.size, h.size))
    return m, top


def settle(h, pitch, source, steps=48):
    """Return coarse and fine deposits, including the final residual."""
    graph, slope = falls(h, pitch)
    if (source.shape != slope.shape or not np.isfinite(source).all()
            or np.min(source) < 0 or steps < 1):
        raise ValueError("Invalid scree charge")
    # Stopping probability rises at the first shelf. The coarse fraction
    # settles at a steeper break than grains carried on by water.
    keep_going = np.stack((.965*ramp(.145, .70, slope), .986*ramp(.014, .31, slope)), axis=-1)
    cargo = source.astype('f')[...,None]*np.array([.56,.44], dtype='f')
    deposit = np.zeros_like(cargo)
    for _ in range(steps):
        outgoing = cargo*keep_going
        deposit += cargo-outgoing
        cargo = (graph@outgoing.reshape(-1,2)).reshape(cargo.shape)
    return deposit+cargo


def materials(field, pitch):
    """Read only the existing planes, preserving every input byte."""
    if (field.ndim != 4 or len(field) != 23 or field.shape[-1] != 4
            or field.dtype != np.uint8 or not np.isfinite(pitch) or pitch <= 0):
        raise ValueError("Expected the 23 measured planes through the floodplain")

    def read(layer, index):
        return field[layer,:,:,index].astype('f')/255.

    h = field[0,:,:,2].astype('f') + 256.*field[0,:,:,3].astype('f')
    h -= h.min()
    def blurred(width):
        return gaussian_filter(h, width/pitch, mode='reflect')
    def steep(y):
        return np.hypot(*np.gradient(y, pitch))

    # Intrinsic curvatures at three scales. The wide shoulder survives
    # small crossing gullies. A broad planar slope does not grow false ribs.
    inner, middle, outer = blurred(13.), blurred(46.), blurred(120.)
    fast = steep(inner)
    stable = steep(middle)
    spine = (inner-middle)/28. + (middle-outer)/86.
    crest = ramp(-.24,.39,spine)
    relief = ramp(.21,.76,fast*.67+stable*.33)
    steepness = ramp(.38,1.08,fast)
    shelf = ramp(.12,.49,stable)*ramp(.03,.44,spine)
    cuts = read(2,1)
    face = np.maximum(relief, .86*shelf) * (.69+.31*cuts)
    fresh = ramp(.29,.83,.57*crest+.37*steepness+.13*cuts-.24*read(1,2))
    road = ramp(1.,27.,read(1,0)*144.-64.)
    lane = np.maximum(read(12,0),read(12,1)) * read(12,2)
    access = (1.-np.maximum(lane,read(12,3)))*(1.-read(5,2))
    margin = (1.-read(3,2)) * (1.-read(4,2))
    clear = np.clip(road*access*margin*(1.-read(5,1)),0.,1.)
    face *= clear
    charge = face*(.26+.74*steepness)*(.29+.71*fresh)
    coarse, fine = np.moveaxis(settle(h, pitch, charge),-1,0)

    def mix(depth, width, gain):
        # Carry the apron out over the shelf. Feather only after routing.
        layer = .64*depth+.36*gaussian_filter(depth, width/pitch)
        return (1.-np.exp(-gain*layer))*clear

    blocks = mix(coarse, 25., 3.25)
    silt = mix(fine, 46., 4.30)
    return np.stack((face, fresh*face, blocks, silt), axis=-1)
