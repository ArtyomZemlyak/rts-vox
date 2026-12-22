"""Run against the published HFX1 file, including its compressed mip chains."""
import hashlib
import unittest

import numpy as np

import hero_fx_pack as fx
from vxm2_compile import surface_flags


class HeroEffects(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = fx.OUTPUT.read_bytes()
        cls.maps = fx.unpack(cls.data)

    def test_contract(self):
        self.assertEqual(self.data[:32], b"HFX1\1\0\0\0\0\4\0\0\0\2"+bytes(18))
        self.assertEqual(len(self.maps), 6)
        for i, image in enumerate(self.maps):
            self.assertEqual(image.shape, (fx.SIDES[i],)*2 + (2 if i == 1 else 4,))
            self.assertEqual(fx.ENTRY.unpack_from(self.data, 32+8*i)[0] % 8, 0)

    def test_tampering(self):
        with self.assertRaisesRegex(ValueError, "digest"):
            fx.unpack(self.data[:-1]+bytes([self.data[-1]^1]))

    def test_overlap(self):
        b = bytearray(self.data[:-32])
        b[40:48] = b[32:40]
        with self.assertRaisesRegex(ValueError, "directory"):
            fx.unpack(b+hashlib.sha256(b).digest())

    def test_normals(self):
        xy = self.maps[1].astype(float)/127.5-1
        self.assertLessEqual(np.linalg.norm(xy, axis=2).max(), 1.00001)
        self.assertGreater(xy.std(), .13)

    def test_orm(self):
        orm = self.maps[2]
        self.assertEqual(orm[..., 3].min(), 255)
        self.assertGreater(orm[512:, 512:, 1].mean(), orm[:512, 512:, 1].mean()+55)
        self.assertGreater(orm[:512, :, 2].mean(), orm[512:, 512:, 2].mean()+40)
        self.assertLess(orm[..., 0].min(), 50)

    def test_heat(self):
        r, g, b = self.maps[3][..., :3].astype(int).transpose(2, 0, 1)
        self.assertGreater(np.sum((b-r > 90) & (g > 150)), 2000)
        self.assertLess(np.sum(b[:512] > r[:512]+90), 20)
        self.assertGreater(np.mean(r > 160), .01)

    def test_shield(self):
        a = self.maps[4][..., 3]
        glow = self.maps[5][..., :3]
        self.assertAlmostEqual(np.median(a)/255, .14, delta=.025)
        self.assertGreater(np.mean(a > 200), .035)
        self.assertGreater(np.mean(glow.max(-1) < 5), .55)
        self.assertGreater(np.mean(glow.min(-1) > 180), .001)
        self.assertGreater(np.corrcoef(a.ravel(), glow[..., 1].ravel())[0, 1], .92)

    def test_flags(self):
        for tag in ("SHIELD_DOME", "Forcefield_Dome", "energy_dome"):
            self.assertEqual(surface_flags({"name": tag}, {}, {}), 2)
            self.assertEqual(surface_flags({}, {"name": tag}, {"name": "team"}), 3)
            self.assertEqual(surface_flags({}, {}, {"name": tag}), 2)
        self.assertEqual(surface_flags({"name": "shield_collar"}, {}, {}), 0)
        self.assertEqual(surface_flags({"name": "team_plate"}, {}, {}), 1)


if __name__ == "__main__":
    unittest.main()
