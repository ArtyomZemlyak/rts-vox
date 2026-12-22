from collections import Counter
import json
import math
from pathlib import Path
import struct
import tempfile
import unittest

if __package__:
    from . import world_kit as kit
else:
    import world_kit as kit


class WorldKitTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # Exercise the serialized generator even before publishing mesh.bin.
        raw = b"WKM3" + b"".join(map(kit.mesh, kit.MATERIALS))
        cls.generated = kit.read_meshes(raw)

    def setUp(self):
        self.home = kit.ROOT / "data/asset-studio/world"
        self.path = self.home / "alpine-kit.json"
        self.spec = json.loads(self.path.read_bytes())
        self.scene = (kit.ROOT / self.spec["map"]).read_bytes()

    def test_bad_owner_and_air_cut(self):
        for owner in (-1, 2000, 0, 17):
            with self.subTest(owner=owner), self.assertRaises(ValueError):
                spec = json.loads(self.path.read_bytes())
                spec["owners"]["wall"].append(owner)
                kit.compile_kit(spec, self.scene, 1)

    def test_all_embedded_maps_match_parallel_and_single_builds(self):
        for name in ("alpine", "quarries", "kamenets", "km", "basalt-rift", "caldera",
                     "ore-junction", "wind-ridge"):
            spec = json.loads((self.home / (name+"-kit.json")).read_bytes())
            scene = (kit.ROOT / spec["map"]).read_bytes()
            a = kit.compile_kit(spec, scene, 1)
            b = kit.compile_kit(spec, scene, 2)
            self.assertEqual(a, b)
            self.assertEqual(a["mesh.bin"], (self.home / "mesh.bin").read_bytes())
            self.assertEqual(a["owners.bin"], (self.home / (name+".bin")).read_bytes())

    def test_corruption_and_republication(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            kit.build(self.path, out, 1, True)
            first = (out / "manifest.json").read_bytes()
            (out / "mesh.bin").write_bytes(b"WKM1")
            with self.assertRaises(ValueError):
                kit.verify(out)
            kit.build(self.path, out, 2, True)
            self.assertEqual(first, (out / "manifest.json").read_bytes())
            kit.verify(out)

    def test_wkm3_abi_and_materials(self):
        raw = (self.home / "mesh.bin").read_bytes()
        self.assertEqual(raw[:4], b"WKM3")
        legacy = ("wall wall_plain hangar hangar_plain masonry masonry_plain brick stone chimney "
                  "window door roof gable_roof hip_roof zinc gable_zinc hip_zinc deck deck_center "
                  "deck_line deck_edge pier rail frame pine pine_mid pine_far pine_trunk shrub grass "
                  "boulder boulder_slab boulder_angular boulder_tall boulder_flat rubble_skirt_01 "
                  "rubble_skirt_02 rubble_skirt_03").split()
        self.assertEqual(list(self.generated), legacy + ["pine_stump"])
        prefix = b"WKM3" + b"".join(map(kit.mesh, legacy))
        self.assertEqual(list(kit.read_meshes(prefix)), legacy)
        self.assertEqual(raw, prefix + kit.mesh("pine_stump"))
        expected = {}
        for surface, names in enumerate((
            "wall wall_plain", "masonry masonry_plain brick stone pier chimney",
            "roof gable_roof hip_roof", "zinc gable_zinc hip_zinc rail",
            "deck deck_center deck_edge deck_line", "pine_trunk pine_stump",
            "pine pine_mid pine_far shrub grass",
            "boulder boulder_tall boulder_flat boulder_slab boulder_angular",
            "window", "rubble_skirt_01 rubble_skirt_02 rubble_skirt_03",
            "hangar hangar_plain frame door",
        )):
            for name in names.split():
                expected[name] = surface, (5 if name == "grass" else {6: 1, 8: 2}.get(surface, 0))
        at = 4
        while at < len(raw):
            size, = struct.unpack_from("<H", raw, at)
            name = raw[at+2:at+2+size].decode()
            at += size+2
            rough, metal, surface, flags, count = struct.unpack_from("<ffBBI", raw, at)
            self.assertEqual((surface, flags), expected.pop(name))
            self.assertTrue(0 <= rough <= 1 and 0 <= metal <= 1)
            self.assertTrue(0 < count <= 100_000 and count % 3 == 0)
            self.assertEqual(count, len(self.generated[name]))
            at += 14 + 36*count
        self.assertEqual(at, len(raw))
        self.assertFalse(expected)

    def test_published_extents(self):
        # Reference extrema from the original 38-entry pack, rounded to f32
        # at the same boundary as the renderer. Include below-ground roots.
        for names, lo, hi in (
            ("wall", (0, 0, -.004), (1, 1, 1.022)),
            ("masonry", (0, 0, -.02), (1, 1, 1.022)),
            ("hangar", (0, 0, 0), (1, 1, 1.021)),
            ("hangar_plain", (0, 0, 0), (1, 1, 1.018)),
            ("roof", (0, 0, -.004), (1, 1.267, 1.004)),
            ("gable_roof gable_zinc", (-.025, 0, -.018), (1.025, 1.082, 1.018)),
            ("hip_roof hip_zinc", (-.025, 0, -.025), (1.025, 1.094, 1.025)),
            ("pine", (-.548245013, .0637000799, -.602282166), (.548245013, 1.037, .605769753)),
            ("pine_mid", (-.570772052, .0675281733, -.543061674), (.530527472, 1.037, .585138679)),
            ("pine_far", (-.534839988, .063924, -.605902672), (.530527472, 1.037, .607347786)),
            ("pine_trunk", (-.0567480363, -.045, -.0668744817), (.07722, .98, .0668744817)),
            ("shrub", (-.551226377, -.07, -.551226377), (.551226377, .71, .551226377)),
            ("grass", (-.483430803, -.12, -.340014786), (.410038888, .79, .440986753)),
            ("boulder", (-.511745095, -.278844118, -.47356382), (.44716081, .85786432, .420307428)),
            ("boulder_slab boulder_flat", (-.604237318, -.168877617, -.407968462),
             (.477600843, .509321809, .414637119)),
            ("boulder_angular boulder_tall", (-.428558022, -.358251184, -.382543087),
             (.39529106, 1.12794244, .33519581)),
            ("rubble_skirt_01", (-.497994572, -.043, -.333544075), (.53484726, .373478442, .378866315)),
            ("rubble_skirt_02", (-.409283876, -.043, -.340052903), (.515546918, .380402625, .38229534)),
            ("rubble_skirt_03", (-.480807245, -.043, -.366242677), (.446873903, .380975544, .378405392)),
        ):
            for name in names.split():
                with self.subTest(name=name):
                    axes = list(zip(*self.generated[name]))[:3]
                    actual = (*map(min, axes), *map(max, axes))
                    self.assertEqual(actual, struct.unpack("<6f", struct.pack("<6f", *lo, *hi)))

    def test_facade_glass_clearance(self):
        # pack.rs draws both front panes, and rear panes only on masonry.
        for name in ("wall", "masonry"):
            verts = self.generated[name]
            for x0, x1 in ((.1466, .3734), (.6266, .8534)):
                # The back casing starts at -.020, with its inset at -.010.
                for z, nz in ((1.015, 1), (-.010, -1)):
                    if nz < 0 and name == "wall":
                        continue
                    pane = 1.0165 if nz > 0 else -.0215
                    corners = {(x, y) for x in (x0, x1) for y in (.3694, .7264)}
                    glass = {(round(v[0], 4), round(v[1], 4)) for v in verts
                             if abs(v[2]-z) < 1e-6 and v[5] == nz}
                    self.assertTrue(corners <= glass)
                    self.assertGreater(min(abs(v[2]-pane) for v in verts), .0014)
                    if nz < 0:
                        self.assertGreater(min(v[2] for v in verts), pane)
                    else:
                        # Only the narrow mullion and transom may cover the inset.
                        bars = set()
                        for i in range(0, len(verts), 3):
                            xs, ys, zs = list(zip(*verts[i:i+3]))[:3]
                            if (max(zs) <= pane or max(xs) <= x0 or min(xs) >= x1
                                    or max(ys) <= .3694 or min(ys) >= .7264):
                                continue
                            if all(abs(x-(x0+x1)/2) < .006 for x in xs):
                                bars.add("mullion")
                            else:
                                self.assertTrue(all(abs(y-.59788) < .008 for y in ys))
                                bars.add("transom")
                        self.assertEqual(bars, {"mullion", "transom"})

    def test_cards_and_trunk(self):
        lib = self.generated
        self.assertGreater(len(lib["pine"]), len(lib["pine_mid"]))
        self.assertGreater(len(lib["pine_mid"]), len(lib["pine_far"]))
        for name, lo, hi in (("pine", 360, 550), ("pine_mid", 140, 180), ("pine_far", 24, 36),
                             ("shrub", 60, 90), ("grass", 14, 24)):
            verts = lib[name]
            self.assertTrue(lo <= len(verts)//3 <= hi)
            cells = set()
            for i in range(0, len(verts), 3):
                face = verts[i:i+3]
                q = {(int(v[6]*2), int(v[7]*2)) for v in face}
                self.assertEqual(len(q), 1)
                cells.update(q)
            self.assertTrue(all(.0079 <= uv % .5 <= .4921 for v in verts for uv in v[6:8]))
            if name.startswith("pine"):
                self.assertEqual(cells, {(0, 0), (0, 1), (1, 0), (1, 1)})
                for x, y, z, nx, ny, nz, *_ in verts:
                    axis = (x, (y-.35)*.76, z)
                    self.assertAlmostEqual(x*nx + axis[1]*ny + z*nz, math.hypot(*axis), places=6)
            self.assertTrue(all(x*nx + z*nz >= 0 for x, _, z, nx, _, nz, *_ in verts))
        trunk = lib["pine_trunk"]
        radii = [max(math.hypot(x, z) for x, y, z, *_ in trunk if y == level)
                 for level in sorted({v[1] for v in trunk})]
        self.assertGreaterEqual(len(radii), 5)
        self.assertTrue(all(a > b for a, b in zip(radii, radii[1:])))

    def test_pine_stump_closed_shell(self):
        vertices = self.generated["pine_stump"]
        self.assertIn("pine_stump", kit.NON_OWNER_MODULES)
        edges = Counter()
        positions = {vertex[:3] for vertex in vertices}
        for start in range(0, len(vertices), 3):
            face = vertices[start:start+3]
            for first, second in zip(face, face[1:] + face[:1]):
                edges[first[:3], second[:3]] += 1
                self.assertAlmostEqual(math.hypot(*first[3:6]), 1, places=5)
            first, second, third = face
            determinant = ((second[6]-first[6])*(third[7]-first[7])
                           - (second[7]-first[7])*(third[6]-first[6]))
            self.assertGreater(abs(determinant), 1e-8)
            if all(vertex[1] > .075 and vertex[7] > 0 for vertex in face):
                self.assertTrue(all(vertex[4] > 0 for vertex in face))
        self.assertEqual(set(edges.values()), {1})
        self.assertTrue(all((end, start) in edges for start, end in edges))
        self.assertEqual(len(positions) - len(edges)//2 + len(vertices)//3, 2)

        bottom = min(point[1] for point in positions)
        self.assertAlmostEqual(bottom, -.045)
        self.assertTrue(.13 < max(point[1] for point in positions) < .18)
        roots = [math.hypot(x, z) for x, height, z in positions if height == bottom]
        crown = [math.hypot(x, z) for x, height, z in positions if height > .08]
        self.assertTrue(.045 < max(crown) < .06)
        self.assertTrue(.09 < max(roots) < .12)
        self.assertGreaterEqual(sum(radius > .08 for radius in roots), 4)
        cut = [vertex for vertex in vertices if vertex[1] > .075 and vertex[7] > 0]
        self.assertTrue(cut and all(.92 < vertex[6] < .95 and .06 < vertex[7] < .09 for vertex in cut))
        self.assertGreater(len({vertex[8] for vertex in cut}), 20)

    def test_rock_ledges_and_rubble(self):
        lib = self.generated
        skirts = [lib[f"rubble_skirt_0{i}"] for i in range(1, 4)]
        self.assertTrue(all(40 <= len(v)//3 <= 70 for v in skirts))
        self.assertEqual(len({tuple(v) for v in skirts}), 3)
        rocks = [v for name, v in lib.items() if name.startswith("boulder")]
        self.assertEqual(len({tuple(p[:3] for p in v) for v in rocks}), 5)
        for v in rocks:
            self.assertLess(min(v, key=lambda a: a[1])[8], max(v, key=lambda a: a[1])[8])
            self.assertGreater(sum(.05 < p[1] < .7 and p[4] > .68 for p in v), 12)
            self.assertGreater(sum(p[1] > .07 and p[4] < -.12 for p in v), 12)
        for v in skirts:
            self.assertEqual(len({p[:3] for p in v if p[8] == 0x80503B}), 6)

    def test_roof_caps_and_monitors(self):
        for name in ("gable_roof", "hip_roof", "gable_zinc", "hip_zinc", "roof"):
            verts = self.generated[name]
            self.assertTrue(any(v[1] > 1 and 0 < v[4] < .99 for v in verts))
            self.assertTrue(any(v[1] > 1.07 and v[8] == 0x29292B for v in verts))
        for name in ("hangar", "hangar_plain"):
            verts = self.generated[name]
            monitor = [p for p in verts if p[1] > .96]
            self.assertTrue(monitor and all(.10 < p[0] < .90 and .33 < p[2] < .67 for p in monitor))
            ribs = {p[0] for p in verts if p[2] > 1.01 and .2 < p[1] < .3}
            self.assertGreaterEqual(len(ribs), 8)

    def test_pitched_roof_tile_scale(self):
        for shape, pitch in (("gable", 3), ("hip", 2.6)):
            for material in ("roof", "zinc"):
                name = f"{shape}_{material}"
                verts = self.generated[name]
                # The main roof planes span the full eave-to-ridge height.
                slopes = []
                for i in range(0, len(verts), 3):
                    face = verts[i:i+3]
                    ys = [p[1] for p in face]
                    if face[0][4] > 0 and min(ys) < .19 and max(ys) > .97:
                        slopes.extend(face)
                self.assertEqual(len(slopes), 12 if shape == "gable" else 18, name)
                uv = [(p[6], -p[7]) if material == "roof" else (p[7], p[6]) for p in slopes]
                along, down = zip(*uv)
                self.assertEqual((min(along), max(along)), (0, 4))
                self.assertEqual(min(down), 0)
                self.assertAlmostEqual(max(down), pitch, places=5)

    def test_atlas_gutters(self):
        lib = kit.read_meshes((self.home / "mesh.bin").read_bytes())
        for name in ("hangar", "hangar_plain", "frame", "door", "window"):
            verts = lib[name]
            cells = set()
            for i in range(0, len(verts), 3):
                face = verts[i:i+3]
                atlas = {(int(v[6]*4), int(v[7]*4)) if name == "window" else int(v[7]*5)
                         for v in face}
                self.assertEqual(len(atlas), 1)
                cells.update(atlas)
            if name == "hangar":
                self.assertEqual(cells, set(range(5)))
            if name == "window":
                self.assertTrue({(2, 0), (1, 1)} <= cells)

    def test_malformed_records(self):
        raw = (self.home / "mesh.bin").read_bytes()
        header = 6 + int.from_bytes(raw[4:6], "little")
        for bad in (raw[:-1], raw + raw[4:], raw[:5], raw[:header+13], raw + b"x"):
            with self.assertRaises(ValueError):
                kit.read_meshes(bad)
        for offset, fmt, value in ((8, "B", 11), (9, "B", 8), (10, "I", 1),
                                   (14, "f", float("nan")), (38, "f", 33)):
            bad = bytearray(raw)
            struct.pack_into("<"+fmt, bad, header+offset, value)
            with self.assertRaises(ValueError):
                kit.read_meshes(bad)


if __name__ == "__main__":
    unittest.main()
