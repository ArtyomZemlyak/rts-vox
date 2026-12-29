"""Small CPU-only WKM3 topology, orientation, owner and cost contracts."""
from collections import Counter
from math import hypot
import struct
import unittest

if __package__:
    from . import studio_models
    from .world_recipes import structures as arc
else:
    import studio_models
    from world_recipes import structures as arc


# Physical block count, then triangle count per placed model, in source
# variant order. Counts refer to whole models, before instancing or damage.
MODELS = {
    "hangar": {"default": (19, 6432), "sealed": (21, 7328)},
    "relay": {"default": (17, 3692), "twin": (19, 3980)},
    "tower": {"default": (18, 4224), "array": (21, 4416)},
    "wall": {"default": (8, 1632), "glass": (8, 1408), "slit": (7, 1312)},
    "gate": {"default": (6, 2080), "closed": (8, 2976)},
    "corner": {"default": (7, 2080), "beacon": (9, 2368)},
    "bridge": {"default": (12, 2400), "open": (4, 1504)},
}
FINISH = {"concrete": (2, 12, 0), "steel": (3, 3, 0), "glass": (12, 8, 2)}
VERTEX = struct.Struct("<8fI")


def _packed(name):
    return [VERTEX.unpack(VERTEX.pack(*p)) for p in arc.vertices(name)]


class StudioStructures(unittest.TestCase):
    def test_models_own_exact_materials_and_stay_within_triangle_counts(self):
        used = set()
        cost = {}
        for key, variants in MODELS.items():
            self.assertEqual(set(variants), set(studio_models.MODELS[key][0]["variants"]))
            for variant, (blocks, triangles) in variants.items():
                shape = studio_models.source(key, variant)
                self.assertEqual(len(shape["parts"]), blocks, (key, variant))
                total = 0
                for part in shape["parts"]:
                    name = part["owner"]
                    used.add(name[:-1])
                    self.assertIn(name, arc.NAMES)
                    rough, metallic, surface, flags = arc.MATERIALS[name]
                    self.assertEqual((arc.OWNERS[name], surface, flags), FINISH[part["material"]])
                    self.assertTrue(0 < rough <= 1 and 0 <= metallic <= 1)
                    if name not in cost:
                        cost[name] = len(_packed(name)) // 3
                    total += cost[name]
                self.assertEqual(total, triangles, (key, variant))
        self.assertEqual(used, {name[:-1] for name in arc.NAMES})

    def test_f32_geometry_is_closed_wound_uv_mapped_and_full_size(self):
        for name in arc.NAMES:
            if not name.endswith("_q0"):
                continue
            with self.subTest(profile=name):
                points = _packed(name)
                self.assertEqual(len(points) % 3, 0)
                self.assertLessEqual(len(points), 3*1024)
                for axis in range(3):
                    self.assertEqual((min(v[axis] for v in points), max(v[axis] for v in points)), (0, 1))
                edges = Counter()
                volume = 0.
                for i in range(0, len(points), 3):
                    a, b, c = points[i:i+3]
                    edges.update(((a[:3], b[:3]), (b[:3], c[:3]), (c[:3], a[:3])))
                    u, v = ([p[k]-a[k] for k in range(3)] for p in (b, c))
                    n = [u[k-2]*v[k-1]-u[k-1]*v[k-2] for k in range(3)]
                    volume += sum(a[k]*n[k] for k in range(3))/6
                    self.assertGreater(hypot(*n), 1e-10)
                    det = (b[6]-a[6])*(c[7]-a[7]) - (b[7]-a[7])*(c[6]-a[6])
                    self.assertGreater(abs(det), 1e-8)
                    for p in (a, b, c):
                        self.assertAlmostEqual(hypot(*p[3:6]), 1, places=5)
                        self.assertGreater(sum(n[k]*p[k+3] for k in range(3)), 0)
                        self.assertLessEqual(max(abs(p[6]), abs(p[7])), 32)
                        self.assertTrue(0 < p[8] <= 0xFFFFFF)
                self.assertEqual(edges, Counter({(b, a): n for (a, b), n in edges.items()}))
                # Parts can intersect. The signed volume detects reversed
                # shells and sheet geometry, not exact collision agreement.
                self.assertGreater(volume, .25)

    def test_yaw_moves_vertices_and_normals_without_uv_drift(self):
        for name in arc.NAMES:
            self.assertLessEqual(len(name), 28)
            if not name.endswith("_q0"):
                continue
            original = _packed(name)
            for turn in range(1, 4):
                rotated = _packed(name[:-1]+str(turn))
                for a, b in zip(original, rotated, strict=True):
                    x, y, z, nx, ny, nz = a[:6]
                    for _ in range(turn):
                        x, z, nx, nz = 1-z, x, -nz, nx
                    self.assertLess(max(abs(t-v) for t, v in zip((x, y, z, nx, ny, nz), b)), 1e-6, name)
                    self.assertEqual(a[6:], b[6:])
        with self.assertRaises(ValueError):
            arc.vertices("arc_g_cabin_q4")


if __name__ == "__main__":
    unittest.main()
