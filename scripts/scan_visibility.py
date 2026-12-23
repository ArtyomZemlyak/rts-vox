"""Bake sky access for a dense, unwrapped rock scan in a unit cube.

This is for the offline WKM3 source, before reduction. All LODs use the
same UV atlas. No sky colour, terrain shadows or direct light are baked.
"""
import numpy as np
from scipy import ndimage


def sky_access(points, normals, triangles, resolution=192, count=256):
    """Cosine-weighted visible fraction at each source vertex.

    The dense closed scan has several samples per projected cell. Splat
    vertices and triangle centres into equal-area directional depth maps.
    Bias by one cell along the normal and half a cell in depth to keep
    grazing directions from intersecting the receiver's own footprint.
    """
    p = np.asarray(points, np.float64)
    n = np.asarray(normals, np.float64)
    lengths = np.linalg.norm(n, axis=1, keepdims=True)
    if (p.shape != n.shape or not len(p) or np.any(lengths < 1.e-6)
            or not np.isfinite(n).all() or not np.isfinite(p).all()
            or np.max(np.abs(p)) > .50001 or count < 8 or resolution < 4):
        raise ValueError("A centred unit scan with finite normals is required")
    n = n / lengths
    cloud = np.concatenate((p, p[triangles].mean(axis=1)))
    start = p + n / resolution
    # A rotated unit cube spans at most sqrt(3). Include the receiver bias.
    stride = 2 * resolution + 4
    depth = np.empty(stride * stride, np.float64)
    visible = np.zeros(len(p))
    total = np.zeros(len(p))

    def indices(plane):
        xy = np.floor(plane[:, :2] * resolution).astype(np.int32) + stride // 2
        return xy[:, 1] * stride + xy[:, 0]

    for i in range(count):
        y = (i + .5) * (2 / count) - 1
        radius = (1 - y * y) ** .5
        a = i * 2.399963229728653
        c, s = np.cos(a), np.sin(a)
        # Right, up and view axes of the orthographic depth map.
        basis = np.array([[-s, y*c, radius*c], [0, -radius, y], [c, y*s, radius*s]])
        cast, receive = cloud @ basis, start @ basis
        depth.fill(-2.)
        np.maximum.at(depth, indices(cast), cast[:, 2])
        lit = depth[indices(receive)] <= receive[:, 2] + .5 / resolution
        cosine = np.maximum(0., n @ basis[:, 2])
        visible += cosine * lit
        total += cosine
    return visible / total


def unwrap(uv, triangles, values, shape):
    """Interpolate scalar vertex data inside UV charts, then pad the mips."""
    h, w = shape
    xy = np.asarray(uv, np.float64) * (w, h) - .5
    output = np.full((h, w), -1.)
    # Work in small batches to bound temporary arrays on large scans.
    for first in range(0, len(triangles), 4096):
        group = triangles[first:first + 4096]
        corners = xy[group]
        lo = np.maximum(np.ceil(corners.min(1)).astype(int), 0)
        hi = np.minimum(np.floor(corners.max(1)).astype(int), (w-1, h-1))
        spans = np.maximum(hi - lo + 1, 0)
        counts = spans[:, 0] * spans[:, 1]
        face = np.repeat(np.arange(len(group)), counts)
        if not len(face):
            continue
        offset = np.arange(len(face)) - (np.cumsum(counts) - counts)[face]
        v, u = np.divmod(offset, spans[face, 0])
        x, y = lo[face, 0] + u, lo[face, 1] + v
        v0, v1, v2 = corners.transpose(1, 0, 2)
        ax, ay = (v1 - v0).T
        bx, by = (v2 - v0).T
        det = ax*by - ay*bx
        det[np.abs(det) < 1.e-10] = np.nan
        dx, dy = x - v0[face, 0], y - v0[face, 1]
        b = (dx * by[face] - dy * bx[face]) / det[face]
        c = (dy * ax[face] - dx * ay[face]) / det[face]
        a = 1 - b - c
        keep = (a >= -1.e-8) & (b >= -1.e-8) & (c >= -1.e-8)
        f0, f1, f2 = values[group[face[keep]]].T
        output[y[keep], x[keep]] = a[keep]*f0 + b[keep]*f1 + c[keep]*f2
    border = output < 0
    if border.all():
        raise ValueError("No UV texels covered by this scan")
    nearest = ndimage.distance_transform_edt(border, return_distances=False, return_indices=True)
    return output[tuple(nearest)]


def bake(mesh, normal_z):
    xyz, normals, uv, faces = mesh
    access = unwrap(uv, faces, sky_access(xyz, normals, faces), normal_z.shape)
    # A tangent-space normal tilted by theta sees (1 + cos(theta))/2 of
    # a flat Lambertian hemisphere. Keep sub-vertex variation from the scan.
    return (access * (.5 + .5 * normal_z.clip(0, 1))).clip(0, 1).astype('f')
