"""Offline WPK3 checks. Use synthetic maps if the external pack is absent."""
from hashlib import sha256
import json
import struct
import unittest

import numpy as np
import zstandard as zstd

if __package__:
    from . import world_props_pack as w
else:
    import world_props_pack as w


class PackTests(unittest.TestCase):
    def test_locked_sources(self):
        lock = json.loads(w.codec.LOCK.read_bytes())
        self.assertEqual(len(lock["layers"]), 12)
        entries = lock["world_props"]
        self.assertEqual([(e["index"], e["name"]) for e in entries], list(enumerate(w.NAMES)))
        for i, entry in enumerate(entries):
            for spec in entry["files"].values():
                self.assertRegex(spec["sha256"], "^[0-9a-f]{64}$")
                if i in (6, 8, 10):
                    self.assertEqual(entry["provider"], "Nano Banana")
                    path = w.ART / "nanobanana" / spec["filename"]
                else:
                    self.assertEqual(entry["license"], "CC0-1.0")
                    self.assertIn(entry["provider"], lock["licenses"])
                    self.assertIn(entry["id"], spec["url"])
                    path = w.codec.CACHE / "cc0" / spec["url"].split("=")[-1].split("/")[-1]
                if path.exists():
                    self.assertEqual(sha256(path.read_bytes()).hexdigest(), spec["sha256"])

    def test_table_order_and_digest(self):
        rows = [[bytes([i, j]) * (j+1) for j in range(3 + (i == 8))] for i in range(11)]
        data = w.package(rows)
        self.assertEqual(data[:32], struct.pack("<4sIII16x", b"WPK3", 1, 11, 0))
        self.assertEqual(data[296:-32], b"".join(map(b"".join, rows)))
        self.assertEqual(data[-32:], sha256(data[:-32]).digest())
        self.assertEqual(w.unpack(data), rows)
        for i in range(11):
            self.assertEqual(struct.unpack_from("<6I", data, 32+24*i),
                             (512 if i in (5, 9) else 1024, {6: 1, 8: 2}.get(i, 0),
                              2, 4, 6, 8 if i == 8 else 0))
        for at in (0, 4, 8, 12, 16, 32, 36, 40, 52, 296, -1):
            bad = bytearray(data)
            bad[at] ^= 1
            if 0 <= at < 296:
                bad[-32:] = sha256(bad[:-32]).digest()
            with self.assertRaises(ValueError):
                w.unpack(bad)
        with self.assertRaises(ValueError):
            w.package(rows[:-1])

    def test_cutout_bleed_and_repeatability(self):
        rgb = np.zeros((32, 32, 3), "f")
        rgb[2::4, :, :] = [.16, .44, .1]
        maps = w.foliage(rgb)
        self.assertTrue(np.all(maps[0][..., 1] > .45))
        self.assertEqual(set(np.unique(maps[0][..., 3])), {0, 1})
        blobs = w.encode(maps, True)
        self.assertEqual(blobs, w.encode(maps, True))
        for level in range(6):
            pixels = w.decode_level(blobs[0], level)
            self.assertGreater(pixels[..., 1].min(), 120)

    def test_emissive_selection_and_gl_slope(self):
        rgb = np.full((32, 32, 3), .16, "f")
        rgb[1, 1] = (1, .84, .5)
        rgb[10, 10] = (.08, .53, .68)
        rgb[29, 2] = 1
        e = w.generated(8, rgb)[3]
        self.assertGreater(e[1, 1, 0], .9)
        self.assertGreater(e[10, 10, 2], .45)
        self.assertFalse(e[24:].any())
        self.assertFalse(e[0, 0].any())
        y, x = np.indices((8, 8), dtype="f")
        nx, ny, nz = w.relief(x + y, .5)[4, 4]
        self.assertTrue(nx < 0 < ny and nz > 0)

    def check_texture(self, blob, side, fmt, mask):
        count = side.bit_length()
        self.assertEqual(blob[:12], b"\xabKTX 20\xbb\r\n\x1a\n")
        dfd = w.codec.bc._expected_dfd(fmt, fmt == 141)
        start = 80 + count*24
        self.assertEqual(struct.unpack_from("<13I2Q", blob, 12),
                         (fmt, 1, side, side, 0, 0, 1, count, 2, start, len(dfd), 0, 0, 0, 0))
        self.assertEqual(blob[start:start+len(dfd)], dfd)
        cursor = start+len(dfd)
        for level in reversed(range(count)):
            off, length, size = struct.unpack_from("<QQQ", blob, 80+24*level)
            self.assertEqual(off, cursor)
            self.assertEqual(size, max(4, side >> level)**2)
            frame = blob[off:off+length]
            self.assertTrue(zstd.get_frame_parameters(frame).has_checksum)
            raw = zstd.ZstdDecompressor().decompress(frame, allow_extra_data=False)
            self.assertEqual(len(raw), size)
            words = np.frombuffer(raw, "<u8").reshape(-1, 2)
            if fmt == 141:
                a = (words & 255).astype("i")
                b = (words >> 8 & 255).astype("i")
                bound = np.maximum(abs(2*a - 255), abs(2*b - 255))
                self.assertTrue(np.all((bound**2).sum(1) <= 255**2))
                self.assertTrue(np.all(a >= b))
                self.assertTrue(np.all(words[a == b] >> 16 == 0))
            else:
                lo, hi = words.T
                self.assertTrue(np.all(lo & 127 == 64))
                if not mask:
                    self.assertTrue(np.all(lo >> 49 == 32767))
                    self.assertTrue(np.all(hi & 1 == 1))
            cursor += length
        self.assertEqual(len(blob), cursor)

    def test_complete_mip_chains(self):
        if not w.OUTPUT.exists():
            rgb = np.full((16, 16, 3), .7, "f")
            for fmt, blob in zip(w.FORMATS, w.encode(w.generated(8, rgb), False)):
                self.check_texture(blob, 16, fmt, False)
            return
        rows = w.unpack(w.OUTPUT.read_bytes())
        for i, row in enumerate(rows):
            for j, blob in enumerate(row):
                with self.subTest(surface=i, channel=j):
                    self.check_texture(blob, 512 if i in (5, 9) else 1024,
                                       (146, 141, 145, 146)[j], i == 6 and j == 0)
        card = w.decode_level(rows[6][0])
        base = [np.mean(q[..., 3] >= 108) for q in w.quadrants(card)]
        self.assertTrue(all(.04 < c < .8 for c in base))
        for level in range(1, 5):
            mip = w.decode_level(rows[6][0], level)
            for q, target in zip(w.quadrants(mip), base):
                self.assertLess(abs(np.mean(q[..., 3] >= 108) - target), .055)
        emission = w.decode_level(rows[8][3])[..., :3]
        self.assertLessEqual(emission[776:].max(), 2)
        for row in np.split(emission, 4)[:3]:
            self.assertGreater(row.max(), 200)
            self.assertLess(np.mean(row.max(axis=2) > 40), .32)


if __name__ == "__main__":
    unittest.main()
