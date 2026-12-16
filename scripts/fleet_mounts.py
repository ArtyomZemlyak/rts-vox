"""Validate the seating of closed, independently breakable 3D assemblies."""

from collections import defaultdict, deque
from itertools import product
from math import sqrt

from meridian import normal
from mesh_to_studio import cross, dot, minus


class Envelope:
    def __init__(self, faces):
        self.points = list(dict.fromkeys(p for face in faces for p in face))
        self.planes = [(normal(*f[:3]), f[0]) for f in faces]
        self.lo = tuple(map(min, zip(*self.points)))
        self.hi = tuple(map(max, zip(*self.points)))
        self._faces = faces
        self._edges = None

    def edges(self):
        if self._edges is None:
            directions = {}
            for f in self._faces:
                for a, b in zip(f, f[1:] + f[:1]):
                    d = minus(a, b)
                    s = sqrt(dot(d, d))
                    if s > 1e-8:
                        u = tuple(x / s for x in d)
                        r = tuple(round(v, 5) for v in u)
                        directions[min(r, tuple(-x for x in r))] = u
            self._edges = list(directions.values())
        return self._edges

    def separates(self, other, eps):
        for n, p in self.planes:
            a = dot(n, p) + eps
            if all(dot(n, q) > a for q in other.points):
                return True
        return False

    def touches(self, other, eps=1 / 256):
        # Tolerance is one vertex quantum. Two parts whose bounds merely overlap
        # on a diagonal still need actual contact along the separating axes.
        if any(self.lo[a] > other.hi[a] + eps or other.lo[a] > self.hi[a] + eps for a in range(3)):
            return False
        if self.separates(other, eps) or other.separates(self, eps):
            return False
        # Complete SAT with the nonparallel edge pairs.
        for u in self.edges():
            for v in other.edges():
                d = cross(u, v)
                length = sqrt(dot(d, d))
                if length < 1e-7:
                    continue
                ds, dt = [dot(p, d) for p in self.points], [dot(p, d) for p in other.points]
                if max(ds) + length * eps < min(dt) or max(dt) + length * eps < min(ds):
                    return False
        return True


def touching_hull(piece, exterior):
    # A cut inside any occupied cell has a positive overlap with its hull.
    _, _faces, cuts = piece
    if not exterior.isdisjoint(cuts):
        return True
    # An extrusion may start exactly on the outside of its supporting face.
    # Require contact there, not proximity to another cell in the same row.
    for cell, section in cuts.items():
        for axis in range(3):
            for high in (0, 1):
                side = list(cell)
                side[axis] += 2 * high - 1
                if tuple(side) in exterior:
                    edge = cell[axis] + high
                    if any(
                        sum(abs(v[axis] - edge) <= 1 / 256 for v in poly) >= 3
                        for _, poly in section
                    ):
                        return True
    return False


def unsupported(pieces, cells):
    """Flood from the plate contacts through their attached lenses, trim etc."""
    free = {i for i, p in enumerate(pieces) if not touching_hull(p, cells.keys())}
    if not free:
        return set()
    queue = deque(i for i in range(len(pieces)) if i not in free)
    by_cell = defaultdict(set)
    for i in free:
        for p in pieces[i][2]:
            by_cell[p].add(i)
    hulls = {}

    def shape(i):
        if i not in hulls:
            hulls[i] = Envelope([f for _, f in pieces[i][1]])
        return hulls[i]

    neighbours = list(product((-1, 0, 1), repeat=3))
    while queue and free:
        i = queue.popleft()
        near = set()
        for x, y, z in pieces[i][2]:
            for dx, dy, dz in neighbours:
                near.update(by_cell.get((x + dx, y + dy, z + dz), ()))
        for j in sorted(near & free):
            if shape(i).touches(shape(j)):
                queue.append(j)
                free.remove(j)
    return free
