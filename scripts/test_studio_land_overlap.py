"""CPU overlap checks. --vectors emits compact differential fixtures on stdout."""

from copy import deepcopy
import json
import sys
import unittest

import numpy as np

if __package__:
    from . import studio_land as land
else:
    import studio_land as land


def stroke(kind, points, **values):
    return dict(dict(kind=kind, points=points, radius=12, strength=100,
                     material=10, delta=7, level=98), **values)


def layers(shape):
    return (np.full(shape, 102, np.int32), np.full(shape, 7, np.uint8),
            np.zeros(shape, np.uint8), np.zeros(shape, bool))


class Overlap(unittest.TestCase):
    def test_last_grass_stroke_wins_and_protected_samples_survive(self):
        h, m, g, lock = layers((9, 12))
        lock[4, 4] = True
        g[4, 4] = 23
        strokes = [stroke("grass", [[2, 18], [42, 18]], radius=5, strength=65),
                   dict(kind="forest", model="pine"), dict(kind="place", x=20, z=22),
                   stroke("grass", [[18, 2], [18, 30]], radius=4, strength=0),
                   stroke("grass", [[22, 18]], radius=1, strength=12)]
        self.assertEqual(land.apply(h, m, 4, strokes, grass=g, protected=lock), [])
        self.assertEqual(g[4].tolist(), [65, 65, 65, 255, 23, 12, 65, 65, 65, 65, 65, 65])
        self.assertEqual(g[2, 4], 255)
        self.assertEqual(g[1, 1], 0)
        self.assertTrue((h == 102).all() and (m == 7).all())

    def test_rejected_late_water_does_not_publish_the_earlier_grass(self):
        h, m, g, _ = layers((24, 30))
        strokes = [stroke("grass", [[100, 100]], strength=0),
                   stroke("pond", [[100, 100]], radius=25)]
        with self.assertRaisesRegex(ValueError, "budget"):
            land.apply(h, m, 8, strokes, grass=g, water_budget=2)
        self.assertFalse(g.any())
        with self.assertRaises(ValueError):
            land.apply(h, m, 8, strokes)
        with self.assertRaises(ValueError):
            land.apply(h, m, 8, strokes, grass=m)


def patch(x, z, sign):
    nodes = np.zeros((5, 5), np.int8)
    nodes[2, 1:3] = [3*sign, 2*sign]
    return dict(cell=2, origin=[x, z], size=[5, 5], offsets=nodes.tobytes().hex())


def residual(patches):
    # Independent integer reference for range_relief.rs, including both
    # signs at a half-integer. Supplied patch coordinates are world dm.
    parsed = [(p, np.frombuffer(bytes.fromhex(p["offsets"]), dtype=np.int8).tolist()) for p in patches]

    def sample(x, z):
        for p, nodes in parsed:
            c, (w, h) = p["cell"], p["size"]
            u, v = x-p["origin"][0], z-p["origin"][1]
            if not (0 < u < (w-1)*c and 0 < v < (h-1)*c):
                continue
            col, dx = divmod(u, c)
            row, dz = divmod(v, c)
            n = sum(nodes[(row+j)*w+col+i]*wx*wz for j, wz in enumerate((c-dz, dz))
                    for i, wx in enumerate((c-dx, dx)))
            return (-1 if n < 0 else 1)*((abs(n)+c*c//2)//(c*c))
        return 0

    return sample


def vector(name, shape, cell, commands, *, origin=(0, 0), detail=False, varied=False,
           water_budget=262144, block_budget=384):
    h, m, g, lock = layers(shape)
    ox, oz = origin
    nz, nx = shape
    if varied:
        zz, xx = np.ogrid[:nz, :nx]
        h[:] += ((13*xx+3*zz) % 29).astype(np.int32)
        lock[3:13:2, 7:10] = True
        g[4, 4] = 255
    relief = [patch(ox+153, oz+152, -1), patch(ox+201, oz+152, 1)] if detail else []
    source = residual(relief)

    def offset(x, z):
        return source(ox+x, oz+z)

    project = dict(size=[ox+cell*nx+3, 512, oz+cell*nz+2], cols=nx, rows=nz,
                   cell=cell, origin=list(origin), relief=relief,
                   waterBudget=water_budget, blockBudget=block_budget)
    initial = [v.ravel().astype(int).tolist() for v in (h, m, g, lock)]
    boxes = land.apply(h, m, cell, commands, grass=g, protected=lock, offset=offset,
                       ceiling=512, water_budget=water_budget, block_budget=block_budget)
    extra = np.array([[offset(i*cell+cell//2, j*cell+cell//2) for i in range(nx)]
                      for j in range(nz)])
    world = deepcopy(commands)
    for cmd in world:
        for point in cmd.get("points", []):
            point[0] += ox
            point[1] += oz
    expected = dict(base=h.ravel().tolist(), heights=(h+extra).ravel().tolist(),
                    grass=g.ravel().tolist(), materials=m.ravel().tolist(),
                    water=[[x+ox, y, z+oz, u+ox, v, w+oz, mat] for x, y, z, u, v, w, mat in boxes])
    return dict(name=name, project=project, initial=initial, commands=world, expected=expected)


def vectors():
    yield vector("mixed", (21, 27), 5, [
        stroke("raise", [[2, 2], [91, 38], [11, 49], [2, 2]], strength=76, delta=15),
        stroke("lower", [[27, 29], [39, 7]], strength=64),
        stroke("smooth", [[3, 2], [130, 98]], radius=24, strength=50),
        stroke("paint", [[1, 1], [12, 2], [120, 78]], material=6),
        stroke("flatten", [[23, 32]], radius=20, level=80, strength=75),
        stroke("grass", [[47, 24], [103, 64]], radius=16, strength=48),
        stroke("grass", [[52, 27]], radius=14, strength=0),
        dict(kind="forest", model="pine"), dict(kind="place", x=3, z=7),
    ], origin=(17, 39), varied=True)
    yield vector("shifted-pond", (39, 45), 8, [
        stroke("pond", [[156, 156]], radius=25, delta=6),
    ], origin=(31, 23), detail=True, water_budget=12000, block_budget=80)
    yield vector("signed-flatten", (30, 33), 8, [
        stroke("flatten", [[156, 156], [204, 156]], radius=9, level=130),
    ], origin=(13, 22), detail=True)
    yield vector("multiple", (52, 96), 5, [
        stroke("pond", [[100, 90]], radius=27, delta=4),
        stroke("pond", [[336, 110]], radius=32, delta=6, level=96),
    ], water_budget=29000)
    yield vector("long-channel", (56, 80), 16, [
        stroke("river", [[220, 480], [420, 420], [640, 530], [900, 445]],
               radius=50, delta=8, material=8),
    ], water_budget=600000, block_budget=128)


if __name__ == "__main__":
    if sys.argv[1:] == ["--vectors"]:
        for fixture in vectors():
            print(json.dumps(fixture, separators=(",", ":")))
    else:
        unittest.main()
