"""Offline WPK3 checks. Use synthetic maps if the external pack is absent."""
from hashlib import sha256
import json
from pathlib import Path
import struct
import unittest
from unittest.mock import patch

import numpy as np
import zstandard as zstd

if __package__:
    from . import world_props_pack as w
else:
    import world_props_pack as w


class PackTests(unittest.TestCase):
    def test_offline_never_fetches_on_cache_miss(self):
        entry = json.loads(w.codec.LOCK.read_bytes())["world_props"][5]
        with patch.object(w.codec, "urlopen", side_effect=AssertionError("network access")) as fetch:
            with self.assertRaises(FileNotFoundError):
                w.scan(entry, Path(__file__).parent / "nonexistent-props-cache", True)
            fetch.assert_not_called()

    def test_locked_sources(self):
        lock = json.loads(w.codec.LOCK.read_bytes())
        self.assertEqual(len(lock["layers"]), 12)
        entries = lock["world_props"]
        self.assertEqual([(e["index"], e["name"]) for e in entries], list(enumerate(w.NAMES[:11])))
        self.assertEqual(w.NAMES[11:], ("PavingCobble", "ConcretePad"))
        self.assertEqual({entries[i]["id"] for i in (0, 4, 7, 9)}, w.GROUND_SCANS)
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
        rows = [[bytes([i, j]) * (j+1) for j in range(3 + (i == 8))] for i in range(13)]
        data = w.package(rows)
        self.assertEqual(data[:32], struct.pack("<4sIII16x", b"WPK3", 1, 13, 0))
        self.assertEqual(data[344:-32], b"".join(map(b"".join, rows)))
        self.assertEqual(data[-32:], sha256(data[:-32]).digest())
        self.assertEqual(w.unpack(data), rows)
        for i in range(13):
            self.assertEqual(struct.unpack_from("<6I", data, 32+24*i),
                             (1024, {6: 1, 8: 2}.get(i, 0),
                              2, 4, 6, 8 if i == 8 else 0))
        for at in (0, 4, 8, 12, 16, 32, 36, 40, 52, 296, 300, 316, 320, 324, 340, 344, -1):
            bad = bytearray(data)
            bad[at] ^= 1
            if 0 <= at < 344:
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
            self.assertEqual(np.count_nonzero(pixels[..., 3] >= 108), max(1, len(pixels)**2 // 4))

    def test_cutout_filters_linear_color_before_adjusting_coverage(self):
        maps = w.foliage(np.full((8, 8, 3), .5, "f"))
        albedo = maps[0]
        albedo[:] = (0, 0, 1, 0)
        albedo[::2, ::2] = (1, 0, 0, 1)
        albedo[1::2, 1::2] = (0, 1, 0, .25)
        expected = w.codec.quant(w.codec.srgb(np.array([.8, .2, 0])))
        for row in list(w.mips(maps, True))[1:]:
            np.testing.assert_allclose(row[0][..., :3], np.broadcast_to(expected, row[0][..., :3].shape), atol=1)
        albedo[:] = (.5, .25, 0, 0)
        for row in w.mips(maps, True):
            self.assertFalse(row[0][..., 3].any())
            self.assertTrue(np.all(row[0][..., :3] == [128, 64, 0]))

    def test_emissive_selection_and_gl_slope(self):
        rgb = np.full((32, 32, 3), .16, "f")
        rgb[1, 1] = (1, .84, .5)
        rgb[10, 10] = (.08, .53, .68)
        rgb[12, 12] = (.82, .53, .24)
        rgb[12, 13] = rgb[12, 12] @ w.codec.LUMA
        rgb[29, 2] = 1
        e = w.generated(8, rgb)[3]
        self.assertGreater(e[1, 1, 0], .9)
        self.assertGreater(e[10, 10, 2], .45)
        self.assertGreater(e[12, 12, 0] / .82, e[12, 13, 0] / rgb[12, 13, 0] + .1)
        self.assertFalse(e[24:].any())
        self.assertFalse(e[0, 0].any())
        y, x = np.indices((8, 8), dtype="f")
        nx, ny, nz = w.relief(x + y, .5)[4, 4]
        self.assertTrue(nx < 0 < ny and nz > 0)

    def test_needle_and_trim_relief(self):
        rgb = np.full((32, 32, 3), .45, "f")
        rgb[:, 10:12] = .21
        rgb[:, 20:22] = .69
        for i in (6, 10):
            with self.subTest(surface=i):
                albedo, normal, orm, _ = w.generated(i, rgb)
                self.assertTrue(np.all(albedo[..., 3] == 1))
                self.assertGreater(normal[16, 9, 0], .15)
                self.assertLess(normal[16, 19, 0], -.15)
                self.assertLess(orm[16, 10, 0], orm[16, 20, 0])
                self.assertGreater(orm[16, 10, 1], orm[16, 20, 1] + .15)
                self.assertTrue(np.all((orm >= 0) & (orm <= 1)))

    def test_bc5_orthogonal_extremes(self):
        # Unit slopes in different texels can still span an unsafe rectangle.
        axes = np.array([[1, 0, .01], [-1, 0, .01], [0, 1, .01], [0, -1, .01]], "f")
        normals = w.codec.unit(np.tile(axes, (4, 1, 1)))
        albedo, _, orm, _ = w.generated(10, np.full((4, 4, 3), .5, "f"))
        blob = w.encode((albedo, normals, orm, None), False)[1]
        self.check_texture(blob, 4, 141, False)

    def test_toksvig_carries_unresolved_slopes_to_last_mip(self):
        normal = np.full((8, 8, 3), [.6, 0, .8], "f")
        normal[::2, :, 0] *= -1
        orm = np.full((8, 8, 3), [1, .7, 0], "f")
        maps = np.ones((8, 8, 4), "f"), normal, orm, None
        expected = round(255 * (.7**4 + .35 * (1 - .8))**.25)
        for _, xy, surface in list(w.mips(maps, False))[1:]:
            self.assertTrue(np.all(xy == 128))
            self.assertTrue(np.all(surface[..., 1] == expected))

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
        data = w.OUTPUT.read_bytes()
        rows = w.unpack(data)
        self.assertEqual(len(rows), 13)
        # Pin the original KTX2s independently of the weathered finishes.
        for indices, digest in (
            ((4, 5, 6, 7, 8, 9, 11), "4972c3cd505e71d2c2da7d9f26bfa9fe7311a85f12da54a95f1398fbf4d4ef19"),
            ((0, 1, 2, 3, 10, 12), "e8f23b1d12c8b7b508939f8d76d6394254c5d16dcda6d08fdb67744ccf56d6bc"),
        ):
            self.assertEqual(sha256(b"".join(blob for i in indices for blob in rows[i])).hexdigest(), digest)
        for i, row in enumerate(rows):
            for j, blob in enumerate(row):
                with self.subTest(surface=i, channel=j):
                    self.check_texture(blob, 1024,
                                       (146, 141, 145, 146)[j], i == 6 and j == 0)
        emission = w.decode_level(rows[8][3])[..., :3]
        self.assertLessEqual(emission[776:].max(), 2)
        for row in np.split(emission, 4)[:3]:
            self.assertGreater(row.max(), 200)
            self.assertLess(np.mean(row.max(axis=2) > 40), .32)

    def test_weathering_preserves_geometry_and_coverage(self):
        rgb = np.full((128, 128, 4), [.6, .59, .54, 1], "f")
        normal = np.full((128, 128, 3), [0, 0, 1], "f")
        for i in (0, 1, 2, 3, 10):
            orm = np.full_like(normal, [.96, .55, float(i in (3, 10))])
            orm[::16, :, 0] = .42
            maps = rgb, normal, orm, None
            a, n, s, e = w.weather_architecture(w.NAMES[i], maps)
            np.testing.assert_array_equal(a[..., 3], rgb[..., 3])
            np.testing.assert_array_equal(n, normal)
            self.assertIsNone(e)
            self.assertGreater(a[..., 0].std(), .005)
            self.assertGreater(s[..., 1].std(), .003)
            if i in (3, 10):
                self.assertLess(s[..., 2].min(), .8)
                self.assertGreater(s[..., 1][s[..., 2] < .8].mean(), .61)
            else:
                self.assertFalse(s[..., 2].any())

    def test_ground_generation_is_repeatable(self):
        # A flat scan isolates the seeded layout, pitting and weathering.
        plane = np.broadcast_to(np.zeros(5, "f"), (1024, 1024, 5))
        scans = dict.fromkeys(w.GROUND_SCANS, plane)
        for generate in (w.paving_cobble, w.concrete_pad):
            with self.subTest(generator=generate.__name__):
                first = generate(scans)
                self.assertIsNone(first[3])
                for a, b in zip(first[:3], generate(scans)[:3]):
                    self.assertEqual(a.shape[:2], (1024, 1024))
                    np.testing.assert_array_equal(a, b)

    def test_ground_surfaces(self):
        if w.OUTPUT.exists():
            ground = w.unpack(w.OUTPUT.read_bytes())[11:]
        else:
            # Exercise the full-resolution geometry and codec without a cache.
            rng = np.random.default_rng(19)
            detail = rng.standard_normal((1024, 1024, 5), dtype="f")
            detail[..., 3:] *= .12
            scans = dict.fromkeys(w.GROUND_SCANS, detail)
            ground = [w.encode(generate(scans), False, ground=name)
                      for name, generate in zip(w.NAMES[11:], (w.paving_cobble, w.concrete_pad))]
        self.assertEqual(len(ground), 2)
        for i, blobs in enumerate(ground, 11):
            with self.subTest(surface=i):
                self.assertEqual(len(blobs), 3)
                for fmt, blob in zip((146, 141, 145), blobs):
                    self.check_texture(blob, 1024, fmt, False)
                for level in range(11):
                    with self.subTest(level=level):
                        maps = [w.decode_level(blob, level) for blob in blobs]
                        self.check_ground(i, level, *maps)

    def check_ground(self, i, level, albedo, normal, orm):
        # Compare wrap edges with interior BC block boundaries on both axes.
        # Very small levels have too few independent boundaries for this test.
        if level <= 6:
            for pixels in (albedo, normal, orm):
                self.assertLess(w.codec.seam_ratio(pixels), 1.8)
        rgb = albedo[..., :3].astype("f") / 255
        linear = w.codec.linear(rgb)
        ao, rough, metal = (orm[..., :3].astype("f") / 255).transpose(2, 0, 1)
        self.assertLessEqual(metal.max(), 1 / 255 + 1e-6)  # opaque BC7 parity
        self.assertGreaterEqual(rough.min(), .58 if i == 11 else .64)
        self.assertLessEqual(rough.max(), .88)
        self.assertLess(np.ptp(rgb.mean((0, 1), dtype="d")), .025)
        self.assertLess(np.ptp(rgb, axis=2).mean(), .04)
        if i == 12:
            self.assertGreaterEqual(linear.min(), .18)
            self.assertLessEqual(linear.max(), .30)
        if level:
            return
        y = linear @ w.codec.LUMA
        self.assertGreater(rough.std(), .03)
        self.assertGreater(ao.std(), .06)
        xy = normal.astype("f") / 127.5 - 1
        self.assertTrue(np.all(xy.std((0, 1)) > (.14 if i == 11 else .07)))
        if i == 11:
            self.assertGreater(y.std(), .045)
            self.assertGreater((rgb[..., 0] - rgb[..., 2]).std(), .014)
            self.assertLess(y[ao < .65].mean(), y[ao > .92].mean() - .06)
        else:
            self.assertGreater(y.std(), .014)
            # Four continuous recessed expansion cuts per axis.
            for axis in (0, 1):
                cuts = ao.mean(axis) < .67
                self.assertEqual(np.count_nonzero(cuts & ~np.roll(cuts, 1)), 4)

    def test_foliage_cards_bc7_mask_coverage(self):
        if w.OUTPUT.exists():
            blob = w.unpack(w.OUTPUT.read_bytes())[w.NAMES.index("FoliageCards")][0]
        else:
            rgb = np.zeros((1024, 1024, 3), "f")
            rgb[::2, ::2] = (.16, .44, .1)
            blob = w.encode(w.foliage(rgb), True)[0]
        base = w.decode_level(blob)[..., 3] >= 108
        targets = [part.mean() for part in w.quadrants(base)]
        self.assertTrue(all(.04 < target < .8 for target in targets))
        for level in range(1, 9):
            with self.subTest(level=level):
                mask = w.decode_level(blob, level)[..., 3] >= 108
                self.assertAlmostEqual(mask.mean(), base.mean(), delta=.01)
                for part, target in zip(w.quadrants(mask), targets):
                    self.assertAlmostEqual(part.mean(), target, delta=.01 + .5/part.size)
        for level in (9, 10):
            mask = w.decode_level(blob, level)[..., 3] >= 108
            self.assertEqual(mask.sum(), max(1, round(base.mean()*mask.size)))


if __name__ == "__main__":
    unittest.main()
