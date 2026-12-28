"""Surface authoring in decimetres, +X forward, Y up, Z about the lane centre.

An ordered ring describes a section of a shell. Connect explicit stations or
turn them about a bearing. Gradients across rings and along their profile
produce separate tangent frames at the seams, so cylindrical shoulders are
smooth and an inspection plate, lip or joint retains its edge. These surfaces
never create matter. The render-side registration uses the original train.
"""
from contextlib import contextmanager
from math import sqrt, sin, cos, pi, tau, hypot
import struct

import numpy as np

from rail_finish import bounds, PALETTE, MARKS

# Section conditions, combined only by the assembler. Drive IDs are local
# rigid frames. All other surfaces are fixed to the car.
ALWAYS, REAR, FRONT, INNER_REAR, INNER_FRONT, PORT, STARBOARD, BRIDGE = range(8)
LEFT_FAN, RIGHT_FAN, DRUM, TREAD_A, TREAD_B = range(8, 13)
SCALE = 200  # 0.5 mm
VERTEX = np.dtype([("position", "<i2", 3), ("normal", "i1", 3), ("tangent", "i1", 4),
                   ("uv", "<u2", 2), ("team", "u1"), ("ao", "u1"), ("group", "u1")])
HEADER = struct.Struct("<4sII")
X, Y, Z = (1., 0., 0.), (0., 1., 0.), (0., 0., 1.)


def add(a, b):
    return (a[0]+b[0], a[1]+b[1], a[2]+b[2])


def sub(a, b):
    return (a[0]-b[0], a[1]-b[1], a[2]-b[2])


def mult(a, k):
    return (a[0]*k, a[1]*k, a[2]*k)


def dot(a, b):
    return a[0]*b[0]+a[1]*b[1]+a[2]*b[2]


def cross(a, b):
    return (a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0])


def unit(a):
    return mult(a, 1/sqrt(dot(a, a)))


def mix(a, b, k):
    return add(a, mult(sub(b, a), k))


def frame(a, b, up=Y):
    z = unit(sub(b, a))
    u = unit(cross((Z if abs(dot(up, z)) > .999 else up), z))
    return u, cross(z, u), z


def vec_normalize(a):
    return a/np.maximum(1e-12, np.linalg.norm(a, axis=-1, keepdims=True))


def rounded(poly, cut, steps=2):
    """Corner cut measured along the adjoining rails. Retain straight edges."""
    if cut <= 0:
        return poly
    out = []
    for j, (x, y) in enumerate(poly):
        def stop(i):
            u, v = poly[i % len(poly)]
            t = min(.43, cut/hypot(u-x, v-y))
            return (x+(u-x)*t, y+(v-y)*t)
        a, b = stop(j-1), stop(j+1)
        for t in range(steps+1):
            q = t/steps
            out.append(tuple((1-q)**2*a[k]+(2*q*(1-q))*p+q*q*b[k]
                             for k, p in enumerate((x, y))))
    return out


class Model:
    def __init__(self):
        self.pts, self.faces, self.coats = [], [], []
        self.smooth = []
        self.group = ALWAYS
        self.ao = 1.
        self.label = "body"
        self.parts = []
        self.welds = 0

    @contextmanager
    def part(self, label, group=None, ao=None):
        before = (self.label, self.group, self.ao)
        self.label = label
        if group is not None:
            self.group = group
        if ao is not None:
            self.ao = ao
        yield
        self.label, self.group, self.ao = before

    def band(self, a, b, coat, smooth=False, uv=(0., 1., 0., 1.), loop=True, reverse=False):
        """Two oriented edge chains. dU points around a ring and dV to b."""
        if not coat:
            return
        count = len(a) if loop else len(a)-1
        u0, u1, v0, v1 = uv
        ix = len(self.pts)
        for j in range(count+1):
            u = u0+(u1-u0)*j/count
            i = j % len(a)
            self.pts.extend([(*a[i], u, v0), (*b[i], u, v1)])
            # Weld the normals of the two UV boundaries, never across bands.
            key = self.welds+2*i
            self.smooth.extend([key, key+1])
            if j:
                k = ix+2*j-2
                if reverse:
                    self.faces.extend([(k, k+1, k+2), (k+2, k+1, k+3)])
                else:
                    self.faces.extend([(k, k+2, k+1), (k+2, k+3, k+1)])
        self.welds += 2*len(a)
        self.coats.extend([(coat, self.group, self.ao, smooth)]*(2*count))
        self.parts.extend([self.label]*(2*count))

    def cap(self, a, coat, reverse=False):
        if not coat:
            return
        k = len(self.pts)
        lo = [min(p[j] for p in a) for j in range(3)]
        size = [max(p[j] for p in a)-lo[j] for j in range(3)]
        n = cross(sub(a[1], a[0]), sub(a[len(a)//2], a[0]))
        axis = max(range(3), key=lambda i: abs(n[i]))
        u, v = (axis+1) % 3, (axis+2) % 3
        if size[v] > size[u]:
            u, v = v, u
        for i, p in enumerate(a):
            self.pts.append((*p, (p[u]-lo[u])/size[u], (p[v]-lo[v])/size[v]))
            self.smooth.append(self.welds+i)
            if i >= 2:
                self.faces.append((k, k+i, k+i-1) if reverse else (k, k+i-1, k+i))
                self.coats.append((coat, self.group, self.ao, False))
                self.parts.append(self.label)
        self.welds += len(a)

    def quad(self, a, b, c, d, coat, reverse=False):
        """Corners in UV order 00, 10, 11, 01."""
        self.band([a, b], [d, c], coat, False, loop=False, reverse=reverse)

    def loft(self, rings, coat, smooth=True, caps=True):
        if caps:
            self.cap(rings[0], coat, True)
            self.cap(rings[-1], coat)
        for a, b in zip(rings, rings[1:]):
            self.band(a, b, coat, smooth)

    def tube(self, a, b, r, coat, inner=0., steps=12, bevel=.0, r2=None, caps=True):
        """Revolved shroud about a -> b. Open bore with its own return wall."""
        r2 = r if r2 is None else r2
        u, v, _ = frame(a, b)
        spoke = [add(mult(u, cos(tau*i/steps)), mult(v, sin(tau*i/steps))) for i in range(steps)]
        def ring(o, radius):
            return [add(o, mult(s, radius)) for s in spoke]
        t = min(.42, bevel/sqrt(dot(sub(b, a), sub(b, a))))
        bevel = min(bevel, (min(r, r2)-inner)*.43)
        lip, tip = ring(a, r-bevel), ring(b, r2-bevel)
        if t:
            foot, head = ring(mix(a, b, t), r), ring(mix(b, a, t), r2)
            self.band(lip, foot, coat, True)
            self.band(head, tip, coat, True)
            self.band(foot, head, coat, True)
        else:
            self.band(lip, tip, coat, True)
        if inner:
            ia, ib = ring(a, inner), ring(b, inner)
            self.band(tip, ib, coat)
            self.band(ib, ia, coat, True)
            self.band(ia, lip, coat)
        elif caps:
            self.cap(lip, coat, True)
            self.cap(tip, coat)

    def prism(self, a, b, poly, coat, cut=0., fillet=0., up=Y, steps=2):
        """Extrude a CCW polygon, independently soften section corners and ends."""
        u, v, _ = frame(a, b, up)
        points = rounded(poly, cut, steps)
        centre = tuple(sum(p[i] for p in poly)/len(poly) for i in range(2))
        def ring(o, inset):
            def basis(q, j):
                s = (q-centre[j])/max(abs(p[j]-centre[j]) for p in poly)
                return q-s*inset
            return [add(o, add(mult(u, basis(x, 0)), mult(v, basis(y, 1)))) for x, y in points]
        if fillet:
            t = min(.45, fillet/sqrt(dot(sub(b, a), sub(b, a))))
            first, last = ring(a, fillet), ring(b, fillet)
            mid, end = ring(mix(a, b, t), 0), ring(mix(b, a, t), 0)
            self.band(first, mid, coat, cut > 0)
            self.band(end, last, coat, cut > 0)
            self.band(mid, end, coat, cut > 0)
        else:
            first, last = ring(a, 0), ring(b, 0)
            self.band(first, last, coat, cut > 0)
        self.cap(first, coat, True)
        self.cap(last, coat)

    def beam(self, a, b, w, h, coat, cut=0., fillet=0., up=Y, steps=2):
        q, r = w*.5, h*.5
        self.prism(a, b, [(-q, -r), (q, -r), (q, r), (-q, r)], coat, cut,
                   min(fillet, .72*min(q, r)), up, steps)

    def box(self, x1, x2, y1, y2, z1, z2, coat, cut=.0, fillet=0.):
        y, z = .5*(y1+y2), .5*(z1+z2)
        self.beam((x1, y, z), (x2, y, z), abs(z2-z1), y2-y1, coat, cut, fillet)

    def packed(self):
        """Freeze triangulation, tangent basis, AO and color ownership."""
        src = np.array(self.pts, np.float64)
        src[:, :3] = np.rint(src[:, :3]*SCALE)/SCALE
        tri = np.array(self.faces, np.int32)
        points = src[tri]
        a, b = points[:, 1]-points[:, 0], points[:, 2]-points[:, 0]
        n = np.cross(a[:, :3], b[:, :3])
        valid = np.linalg.norm(n, axis=1) > 1e-6
        # Convex cap fans and a taper can meet at one corner. Cull the
        # zero-area triangles after the final half-millimetre quantization.
        tri, points, n, a, b = (t[valid] for t in (tri, points, n, a, b))
        flat = vec_normalize(n)
        coats, groups, ao, smooth = zip(*[self.coats[i] for i in np.flatnonzero(valid)])
        ids = np.array(self.smooth)[tri]
        summed = np.zeros((self.welds, 3))
        np.add.at(summed, ids, flat[:, None, :])
        smooth_n = vec_normalize(summed[ids])
        normal = np.where(np.array(smooth)[:, None, None] &
                          ((smooth_n*flat[:, None, :]).sum(-1, keepdims=True) > .74),
                          smooth_n, flat[:, None, :])
        det = a[:, 3]*b[:, 4]-a[:, 4]*b[:, 3]
        if np.any(abs(det) < 1e-10):
            raise ValueError("UV collapse at "+self.parts[np.flatnonzero(valid)[np.argmin(abs(det))]])
        hand = np.sign(det)
        t = ((a[:, :3]*b[:, 4:5]-b[:, :3]*a[:, 4:5])*hand[:, None])[:, None, :]
        tangent = vec_normalize(t-normal*(normal*t).sum(-1, keepdims=True))
        labels = list(PALETTE)+list(MARKS)
        lookup = {v: i for i, v in enumerate(labels)}
        index = np.array([lookup[coat] for coat in coats])
        uv = np.array([bounds(label) for label in labels])[index]
        buf = np.empty(tri.shape, VERTEX)
        buf["position"] = np.rint(points[:, :, :3]*SCALE)
        buf["normal"] = np.rint(normal*127)
        buf["tangent"][:, :, :3] = np.rint(tangent*127)
        buf["tangent"][:, :, 3] = hand[:, None]
        buf["uv"] = np.rint((uv[:, None, :2]+points[:, :, 3:]*uv[:, None, 2:])*(65535/2048))
        buf["ao"] = np.rint(np.array(ao)*255)[:, None]
        buf["team"] = (index == lookup["team"])[:, None]*255
        buf["group"] = np.array(groups)[:, None]
        # Index complete, quantized attributes, preserving all hard edges.
        rows, rev = np.unique(buf.ravel().view("V20"), return_inverse=True)
        return rows.view(VERTEX), rev.reshape(-1, 3).astype("<u4")


def encode(vertices, faces):
    assert VERTEX.itemsize == 20
    return HEADER.pack(b"RSH1", len(vertices), len(faces))+vertices.tobytes()+faces.tobytes()


def read(raw):
    tag, count, n = HEADER.unpack_from(raw)
    if tag != b"RSH1" or not (0 < count <= 175000 and 0 < n <= 110000):
        raise ValueError("Invalid rail shell header")
    if len(raw) != HEADER.size + count*20+n*12:
        raise ValueError("Rail shell length mismatch")
    v = np.frombuffer(raw, VERTEX, count, HEADER.size)
    f = np.frombuffer(raw, "<u4", n*3, HEADER.size+20*count).reshape(n, 3)
    if f.max() >= count or np.any(v["group"] > TREAD_B) or np.any(np.ptp(v["group"][f], axis=1)):
        raise ValueError("Triangle crosses a rigid frame or invalid index")
    normal = v["normal"].astype("f")/127
    tangent = v["tangent"][:, :3].astype("f")/127
    if (max(abs(np.linalg.norm(t, axis=1)-1).max() for t in (normal, tangent)) > .01
            or np.abs((normal*tangent).sum(-1)).max() > .02
            or np.any(np.abs(v["tangent"][:, 3]) != 1)):
        raise ValueError("Invalid tangent frame")
    return v, f
