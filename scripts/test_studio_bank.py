"""Small Python acceptance cases and shared natural-bank editor vectors."""
import json
import sys
import unittest

import numpy as np

if __package__:
    from . import studio_land as land, studio_map as maps
else:
    import studio_land as land
    import studio_map as maps


def river(points, radius=32, **fields):
    result = dict(kind="river", bank="natural", radius=radius, points=points,
                  strength=100, delta=3, material=0, level=78)
    result.update(fields)
    return result


def setup(cell=8, origin=(0, 0)):
    ox, oz = origin
    p = dict(size=[ox+88*cell, 320, oz+56*cell], cell=cell, cols=88, rows=56,
             origin=[ox, oz], interpolated=True, maxLevel=319, relief=[],
             source="a"*64, waterBudget=700000, blockBudget=1024, models={},
             materials=[dict(id=k) for k in maps.PALETTE])
    base = np.full((56, 88), 80, dtype=np.int32)
    return p, base, np.full_like(base, 7, np.uint8), np.zeros_like(base, bool)


def vector(name, cmds, cell=8, origin=(0, 0), detail=False):
    p, h, m, protected = setup(cell, origin)
    ox, oz = origin
    protected[1, 2] = True
    if detail:
        relief = np.zeros((9, 9), np.int8)
        relief[2:5, 2:5] = 1
        p["relief"] = [dict(size=[9, 9], origin=[ox+232, oz+172], cell=4,
                            offsets=relief.tobytes().hex())]
    world = [dict(c, points=[[x+ox, z+oz] for x, z in c["points"]]) for c in cmds]
    patch, rows, grass = maps.compile_plan(maps.wrap(p, world), p, [], h, m, protected)
    y = patch["heights"].copy()
    residual = maps.residual(p)
    if residual:
        for k in range(len(y)):
            y[k] += residual(k % 88*cell+cell//2, k//88*cell+cell//2)
    return dict(name=name, project=p, commands=world, initial=[a.astype(int).ravel().tolist()
                for a in (h, m, protected)], expected=dict(base=patch["heights"], heights=y,
                materials=patch["materials"], grass=grass.ravel().tolist(),
                water=[row[:7] for row in rows]))


def vectors():
    straight = river([[109, 220], [585, 220]])
    ordinary = dict(straight)
    del ordinary["bank"]
    yield vector("unchanged legacy river", [ordinary])
    yield vector("straight and variable", [straight])
    yield vector("clipped stencil near dry map edge", [river([[143, 64], [553, 64]], 28)])
    yield vector("single coarse pitch", [river([[1504, 1440], [1952, 1440]], 64)], cell=64)
    bend = river([[110, 145], [212, 145], [255, 216], [244, 296], [389, 264], [582, 286]])
    yield vector("bend and point bars", [bend])
    return_pass = river([[125, 195], [390, 195], [470, 242], [354, 212], [309, 185], [391, 185]])
    yield vector("backtracked lake", [return_pass])
    yield vector("odd pitch shifted relief", [river([[95, 182], [477, 197]], 28)],
                 cell=7, origin=(23, 51), detail=True)
    yield vector("shallow crossing", [river([[140, 440], [1028, 440]], 28),
                 dict(ordinary, kind="raise", points=[[490, 440], [620, 440]], delta=1, radius=48)],
                 cell=16)
    yield vector("wide split", [river([[109, 204], [318, 192], [381, 273], [548, 276]], 54)])


class NaturalRiver(unittest.TestCase):
    def test_schemas(self):
        p, *_ = setup()
        c = river([[30, 22], [509, 104]])
        self.assertEqual(maps.validate(maps.wrap(p, [c]), p), [c])
        for bad in [dict(c, kind="pond"), dict(c, kind="paint"), dict(c, bank=None),
                    dict(c, bank=1), dict(c, bank="plain"), dict(c, extra=1), dict(c, radius=7)]:
            with self.assertRaises(ValueError):
                maps.validate(maps.wrap(p, [bad]), p)

    def test_direction_and_profiles(self):
        c = river([[109, 220], [585, 220]])
        ref = vector("forward", [c])["expected"]
        for path in [c["points"][::-1], c["points"]+c["points"][::-1]]:
            self.assertEqual(vector("repeat", [dict(c, points=path)])["expected"], ref)
        h = np.array(ref["base"]).reshape(56, 88)
        self.assertTrue(np.all(h[27, 14:73] == 75))
        self.assertGreater(len(set((h[:, 17:70] < 78).sum(axis=0))), 1)
        self.assertTrue(np.all(h[:10] == 80))
        self.assertTrue({6, 10} <= set(ref["materials"]))
        self.assertTrue(ref["water"])

    def test_budgets_bank_and_protected_refuse_atomically(self):
        c = river([[109, 220], [585, 220]])
        for fault in ("volume", "boxes", "lock", "edge", "overlap", "unknown"):
            p, h, m, locked = setup()
            if fault == "lock":
                locked[27, 30] = True
            cmd = dict(c)
            if fault == "edge":
                cmd["points"] = [[0, 220], [585, 220]]
            if fault == "unknown":
                cmd["bank"] = False
            with self.assertRaises(ValueError):
                land.apply(h, m, p["cell"], [cmd, c] if fault == "overlap" else [cmd],
                           protected=locked, water_budget=0 if fault == "volume" else p["waterBudget"],
                           block_budget=0 if fault == "boxes" else p["blockBudget"])
            self.assertTrue(np.all(h == 80) and np.all(m == 7))

    def test_river_rejects_missing_bed_and_rim(self):
        for level in (1, 3, 318, 319):
            with self.subTest(level=level), self.assertRaises(ValueError):
                vector("out of range", [river([[109, 220], [585, 220]], level=level)])

    def test_ford_is_connected_and_shallow(self):
        case = next(item for item in vectors() if item["name"] == "shallow crossing")
        h = np.array(case["expected"]["base"]).reshape(56, 88)
        depth = 78-land.ground_window(h, 16, 500, 389, 612, 491).astype(np.int32)
        self.assertTrue(np.all(depth.max(axis=0) == 2))


if __name__ == "__main__":
    if sys.argv[1:] == ["--vectors"]:
        for item in vectors():
            print(json.dumps(item, separators=(",", ":")))
    else:
        unittest.main()
