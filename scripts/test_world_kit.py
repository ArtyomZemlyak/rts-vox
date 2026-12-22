import json
from pathlib import Path
import struct
import tempfile
import unittest

if __package__:
    from . import world_kit as kit
else:
    import world_kit as kit


class WorldKitTests(unittest.TestCase):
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
        expected = {}
        for surface, names in enumerate((
            "wall wall_plain", "masonry masonry_plain brick stone pier chimney",
            "roof gable_roof hip_roof", "zinc gable_zinc hip_zinc rail",
            "deck deck_center deck_edge deck_line", "pine_trunk",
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
            self.assertTrue(count > 0 and count % 3 == 0)
            at += 14 + 36*count
        self.assertEqual(at, len(raw))
        self.assertFalse(expected)

    def test_cards_and_rubble(self):
        lib = kit.read_meshes((self.home / "mesh.bin").read_bytes())
        for name, lo, hi in (("pine", 360, 550), ("pine_mid", 140, 180), ("pine_far", 24, 36)):
            verts = lib[name]
            self.assertTrue(lo <= len(verts)//3 <= hi)
            cells = set()
            for i in range(0, len(verts), 3):
                face = verts[i:i+3]
                q = {(int(v[6]*2), int(v[7]*2)) for v in face}
                self.assertEqual(len(q), 1)
                cells.update(q)
            self.assertEqual(cells, {(0, 0), (0, 1), (1, 0), (1, 1)})
            self.assertTrue(all(x*nx + z*nz >= 0 for x, _, z, nx, _, nz, *_ in verts))
        skirts = [lib[f"rubble_skirt_0{i}"] for i in range(1, 4)]
        self.assertTrue(all(40 <= len(v)//3 <= 70 for v in skirts))
        self.assertEqual(len({tuple(v) for v in skirts}), 3)
        for name in ("boulder", "boulder_tall", "boulder_flat"):
            v = lib[name]
            self.assertLess(min(v, key=lambda a: a[1])[8], max(v, key=lambda a: a[1])[8])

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
