import json
from pathlib import Path
import tempfile
import unittest

import world_kit as kit
from world_kit_readback import verify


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
        for name in ("alpine", "quarries", "kamenets"):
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
                verify(out)
            kit.build(self.path, out, 2, True)
            self.assertEqual(first, (out / "manifest.json").read_bytes())
            verify(out)
