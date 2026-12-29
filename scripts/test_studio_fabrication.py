"""Independent CPU checks for the industrial and rail WKM3 owner library."""
from math import hypot, isfinite
from struct import Struct
import unittest

if __package__:
    from . import studio_models
    from .world_recipes import fabrication as fab
else:
    import studio_models
    from world_recipes import fabrication as fab


# Ordered Studio variants, physical extent in 100 mm cells, number of owners.
PHYSICS = {
    "cistern": {"default": ((52, 49, 26), 22), "twin": ((52, 49, 26), 22)},
    "gantry": {"default": ((64, 62, 32), 26), "loaded": ((64, 62, 32), 27)},
    "conduit": {"default": ((32, 24, 20), 8), "elbow": ((23, 24, 26), 7)},
    "pallet": {"default": ((22, 10, 16), 7), "ore": ((22, 15, 16), 11),
               "stack": ((22, 18, 16), 7)},
    "platform": {"default": ((60, 11, 30), 3), "shelter": ((60, 46, 30), 9),
                 "cargo": ((60, 24, 30), 9)},
    "signal": {"default": ((13, 47, 12), 9), "double": ((13, 47, 20), 17)},
    "buffer": {"default": ((23, 16, 30), 9), "reinforced": ((23, 16, 30), 11)},
    "hopper": {"default": ((60, 64, 60), 19), "empty": ((60, 63, 60), 17)},
}
RAW = {"concrete": 2, "steel": 3, "glass": 12, "wood": 5, "ore": 17}
WIRE = Struct("<8fI")


def stream(key):
    return [WIRE.unpack(WIRE.pack(*p)) for p in fab.vertices(key)]


def face_error(a, b, c):
    ab, ac = ([q[i]-a[i] for i in range(3)] for q in (b, c))
    cross = [ab[i-2]*ac[i-1]-ab[i-1]*ac[i-2] for i in range(3)]
    if hypot(*cross) < 1e-10:
        return "degenerate position"
    if any(sum(x*y for x, y in zip(cross, q[3:6])) <= 0 for q in (a, b, c)):
        return "back-facing normal"
    if abs((b[6]-a[6])*(c[7]-a[7]) - (c[6]-a[6])*(b[7]-a[7])) < 1e-8:
        return "degenerate UV"


class FabricationTest(unittest.TestCase):
    def test_owner_coverage_and_physics(self):
        covered = set()
        for key, variants in PHYSICS.items():
            self.assertEqual(list(variants), studio_models.MODELS[key][0]["variants"])
            for variant, (size, count) in variants.items():
                with self.subTest(key=key, variant=variant):
                    model = studio_models.source(key, variant)
                    self.assertEqual(size, tuple(model["size"]))
                    self.assertEqual(count, len(model["parts"]))
                    total = 0
                    for part in model["parts"]:
                        name = part["owner"]
                        self.assertEqual(RAW[part["material"]], fab.OWNERS[name])
                        covered.add(name.rsplit("_", 1)[0])
                        total += len(fab.vertices(name))//3
                    self.assertLessEqual(total, 12_000)
        self.assertEqual(covered, {name.rsplit("_", 1)[0] for name in fab.NAMES})

    def test_library_after_wkm3_float_roundtrip(self):
        self.assertEqual(fab.NAMES, tuple(fab.OWNERS))
        self.assertEqual(fab.NAMES, tuple(fab.MATERIALS))
        self.assertEqual(len(fab.NAMES), len(set(fab.NAMES)))
        size = 4
        for name in fab.NAMES:
            with self.subTest(name=name):
                self.assertRegex(name, r"^fab_[a-z0-9]+_q[0123]$")
                self.assertLessEqual(len(name), 28)
                rough, metal, surface, flags = fab.MATERIALS[name]
                self.assertTrue(0 <= rough <= 1 and 0 <= metal <= 1)
                self.assertIn(surface, (0, 3, 5, 7, 12))
                self.assertEqual(flags, 0)
                vertices = stream(name)
                self.assertTrue(0 < len(vertices) <= 4800 and len(vertices) % 3 == 0)
                # WKM3 optional owners must touch all six boundary planes
                # exactly after serialization, for every authored yaw.
                for axis in range(3):
                    coords = [p[axis] for p in vertices]
                    self.assertEqual((min(coords), max(coords)), (0., 1.),
                                     f"{name} axis {'XYZ'[axis]}")
                size += len(name)+16+WIRE.size*len(vertices)
                for i, p in enumerate(vertices):
                    if (not all(isfinite(x) for x in p) or not 0 <= min(p[:3]) <= max(p[:3]) <= 1
                            or abs(hypot(*p[3:6])-1) > .001 or max(map(abs, p[6:8])) > 32
                            or not 0 < p[8] <= 0xffffff):
                        self.fail(f"{name}, vertex {i}: {p}")
                for i in range(0, len(vertices), 3):
                    error = face_error(*vertices[i:i+3])
                    if error:
                        self.fail(f"{name}, triangle {i//3}: {error}")
        self.assertLess(size, 9*1024*1024)
        with self.assertRaises(ValueError):
            fab.vertices("fab_pipe_q4")

    def test_yaw_rotates_the_normal_and_keeps_the_material(self):
        for name in fab.NAMES:
            if not name.endswith("q0"):
                continue
            previous = fab.vertices(name)
            for turn in (1, 2, 3):
                target = name[:-1]+str(turn)
                self.assertEqual(fab.OWNERS[name], fab.OWNERS[target])
                self.assertEqual(fab.MATERIALS[name], fab.MATERIALS[target])
                current = fab.vertices(target)
                self.assertEqual(len(current), len(previous))
                for p, q in zip(previous, current):
                    x, y, z, nx, ny, nz, u, v, c = p
                    expected = (1-z, y, x, -nz, ny, nx, u, v, c)
                    if max(abs(a-b) for a, b in zip(expected, q)) > 1e-10:
                        self.fail(f"{target}: yaw changed the skin at {p}")
                previous = current

    def test_three_tank_panels_share_tangents_and_uvs(self):
        def seams(name, side, width, depth):
            result = set()
            for x, y, z, nx, ny, nz, u, v, color in stream(name):
                if x == side and abs(nz) > .1 and abs(nx) > .1:
                    norm = hypot(nx/width, nz/depth)
                    line = (y, .5+(z-.5)*depth, nx/width/norm, nz/depth/norm, u % 1, v)
                    result.add((*[round(a, 5) for a in line], color))
            return result

        for side, turn in ((0, 2), (1, 0)):
            centre = seams("fab_body_q0", side, .6, 1.)
            self.assertGreater(len(centre), 16)
            self.assertEqual(centre, seams(f"fab_cheek_q{turn}", 1-side, .2, .6))

    def test_both_bend_rims_match_the_outgoing_spool(self):
        def rim(name, z, scale):
            return {(round((x-1)*scale+.5, 5), round(y-.5, 5))
                    for x, y, h, *_ in stream(name) if h == z
                    and abs(hypot((x-1)*scale+.5, y-.5)-.436) < .00001}
        tail = rim("fab_tail_q1", 0, 1)
        self.assertEqual(len(tail), 16)
        for length in (14, 23):
            self.assertEqual(tail, rim(f"fab_bend{length}_q0", 1, length/5))


if __name__ == "__main__":
    unittest.main()
