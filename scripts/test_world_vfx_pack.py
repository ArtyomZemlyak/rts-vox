"""Check the installed WFX1 file, including the compressed mip payloads."""
import hashlib
import struct
import unittest

import numpy as np
import zstandard as zstd

import world_vfx_pack as fx


class WorldEffects(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = fx.OUTPUT.read_bytes()
        cls.normal, cls.foam, cls.volume = fx.unpack(cls.data)

    def test_identical_rebuild(self):
        self.assertTrue(fx.build() == self.data, "Published WFX1 differs from deterministic bake")

    def test_layout(self):
        self.assertEqual(self.data[:32], struct.pack("<4sIII16x", b"WFX1", 1, 512, 64))
        cursor = 56
        for i in range(3):
            start, size = struct.unpack_from("<II", self.data, 32+8*i)
            self.assertEqual(start, (cursor+7)&~7)
            cursor = start+size
        self.assertEqual(size, 524288)
        self.assertEqual(cursor, len(self.data)-32)
        self.assertEqual(hashlib.sha256(self.data[:cursor]).digest(), self.data[cursor:])
        self.assertEqual(self.volume.shape, (64, 64, 64, 2))

    def test_all_mips(self):
        for i, fmt in enumerate((141, 145)):
            start, length = struct.unpack_from("<II", self.data, 32+8*i)
            k = self.data[start:start+length]
            self.assertEqual(struct.unpack_from("<9I", k, 12), (fmt, 1, 512, 512, 0, 0, 1, 10, 2))
            for mip in range(10):
                at, n, raw = struct.unpack_from("<3Q", k, 80+24*mip)
                blocks = zstd.ZstdDecompressor().decompress(k[at:at+n])
                self.assertEqual(len(blocks), max(4, 512 >> mip)**2)
                self.assertEqual(len(blocks), raw)
                if i == 0:
                    endpoints = np.frombuffer(blocks, "u1").reshape(-1, 2, 8)[:, :, :2].astype(int)
                    mx, my = abs(2*endpoints-255).max(2).T
                    self.assertTrue(np.all(mx*mx+my*my <= 255**2))
                else:
                    self.assertTrue(np.all(fx.codec.decode(blocks, 512 >> mip, 145)[..., 3] == 255))

    def test_periodic_fields(self):
        # A wrap crosses a 4x4 block boundary. Compare like boundaries, including
        # the inter-block quantization error present in the independent BC7 masks.
        for image, stride in ((self.normal[..., :2], 4), (self.foam, 4), (self.volume, 1)):
            for axis in range(image.ndim-1):
                a = np.moveaxis(image.astype(float), axis, 0)
                changes = abs(a-np.roll(a, 1, axis=0))[::stride]
                jumps = changes.reshape(len(changes), -1, a.shape[-1]).mean(1)
                self.assertTrue(np.all(jumps[0] < 1.6*jumps.mean(0)), jumps[0])

    def test_channel_detail(self):
        self.assertGreater(self.normal[..., :2].std(), 20)
        lace, froth, caustic = self.foam.transpose(2, 0, 1).astype(float)
        self.assertGreater(lace.std(), 60)
        self.assertGreater(np.abs(np.diff(froth)).mean(), np.abs(np.diff(lace)).mean())
        self.assertLess(caustic.mean(), lace.mean())
        self.assertGreater(caustic.std(), 25)
        self.assertTrue(np.all(self.volume.std((0, 1, 2)) > 60))
        gradients = abs(np.diff(self.volume.astype(float), axis=2)).mean((0, 1, 2))
        self.assertGreater(gradients[1], 1.5*gradients[0])

    def test_reject_tampering(self):
        with self.assertRaisesRegex(ValueError, "digest"):
            fx.unpack(self.data[:-1]+bytes([self.data[-1]^1]))
        for offset, value, reason in ((32, 57, "directory"), (40, 56, "directory"),
                                      (52, 524287, "extent"), (56+12, 145, "texture")):
            data = bytearray(self.data[:-32])
            struct.pack_into("<I", data, offset, value)
            with self.assertRaisesRegex(ValueError, reason):
                fx.unpack(data+hashlib.sha256(data).digest())


if __name__ == "__main__":
    unittest.main()
