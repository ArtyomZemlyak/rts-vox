"""Offline TPBR conformance. Also inspect the external pack whenever present."""
import hashlib
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import numpy as np
import zstandard as zstd

if __package__:
    from . import world_pbr_pack as t
else:
    import world_pbr_pack as t


def check_normals(test, raw):
    # Rust tests the entire endpoint rectangle, not just decoded texels.
    words = np.frombuffer(raw, "<u8").reshape(-1, 2)
    a = (words & 255).astype("i")
    b = ((words >> 8) & 255).astype("i")
    bound = np.maximum(abs(2*a - 255), abs(2*b - 255))
    test.assertTrue(np.all((bound**2).sum(1) <= 255**2))
    special = words[a <= b]
    for shift in range(16, 64, 3):
        test.assertTrue(np.all((special >> shift & 7) < 6))


class Codec(unittest.TestCase):
    def test_rgba_anchor_and_parity(self):
        # Known bit layout, independent of the vectorized readback path.
        for p0 in (0, 1):
            for p1 in (0, 1):
                ends = np.array([[10, 22, 38, 0], [204, 42, 18, 254]]) + [[p0], [p1]]
                idx = np.arange(15, -1, -1)
                raw = t.pack_mode6(ends[None], idx[None]).tobytes()
                bits = int.from_bytes(raw, "little")
                self.assertEqual(bits & 127, 64)
                self.assertEqual((bits >> 63) & 3, p1 + 2*p0)
                for k, v in enumerate(ends[::-1].T.flat):
                    self.assertEqual((bits >> (7 + 7*k)) & 127, v >> 1)
                self.assertEqual(bits >> 65 & 7, 0)
                weights = np.array([0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64])
                w = weights[idx, None]
                expected = ((64-w)*ends[0] + w*ends[1] + 32) >> 6
                np.testing.assert_array_equal(t.decode(raw, 4, 146).reshape(16, 4), expected)

    def test_mode6_gradient_and_opaque(self):
        ramp = np.arange(16, dtype="u1").reshape(4, 4)*17
        image = np.dstack((ramp, 255-ramp, ramp, 255-ramp))
        raw = t.compress(image, 145)
        self.assertEqual(raw[0] & 127, 64)
        self.assertGreater(t.psnr(image, t.decode(raw, 4, 145)), 40)
        image[..., 3] = 255
        raw = t.compress(image, 145, opaque=True)
        self.assertTrue(np.all(t.decode(raw, 4, 145)[..., 3] == 255))
        self.assertEqual(raw, t.compress(image, 145, opaque=True))
        for value in (54, 91):
            block = t.compress(np.full((1, 1, 4), value, "u1"), 145)
            # A flat block only selects endpoint zero. The other parity is free.
            self.assertEqual((int.from_bytes(block, "little") >> 63) & 1, value % 2)
            self.assertTrue(np.all(t.decode(block, 1, 145) == value))

    def test_bc5_roundtrip_and_extrema(self):
        x, y = np.indices((8, 8))
        xy = np.stack((70 + 15*x, 85 + 14*y), 2).astype("u1")
        raw = t.compress(xy, 141)
        check_normals(self, raw)
        self.assertGreater(t.psnr(xy, t.decode(raw, 8, 141)), 39)
        for image in (np.full((2, 2, 2), 128, "u1"),
                      np.array([[[255, 128], [128, 0]], [[0, 128], [128, 255]]], "u1")):
            raw = t.compress(image, 141)
            check_normals(self, raw)
            decoded = t.decode(raw, 2, 141).astype("i")*2 - 255
            self.assertTrue(np.all((decoded**2).sum(2) <= 255**2))

    def test_periodic_tail_block(self):
        tile = np.array([[[110, 150, 73, 14], [180, 130, 100, 217]],
                         [[122, 91, 82, 196], [90, 110, 41, 96]]], "u1")
        for fmt in (141, 145, 146):
            image = tile[..., :2] if fmt == 141 else tile
            expected = t.compress(np.tile(image, (2, 2, 1)), fmt)
            self.assertEqual(t.compress(image, fmt, periodic=True), expected)

    def test_toksvig_full_footprint_and_linear_color(self):
        a = np.zeros((8, 8, 4), "f")
        a[::2] = 1
        n = np.full((8, 8, 3), [.6, 0, .8], "f")
        n[::2, :, 0] *= -1
        s = np.full_like(n, [.4**4, .75, .2])
        mips = list(t.terrain_mips(a, n, s))
        self.assertEqual([len(x[0]) for x in mips], [8, 4, 2, 1])
        self.assertEqual(mips[0][2][0, 0, 0], 102)
        for albedo, xy, surface in mips[1:]:
            np.testing.assert_array_equal(albedo[0, 0], [188, 188, 188, 128])
            self.assertTrue(np.all(xy == 128))
            r = (.4**4 + .35*(1-.8)/.8)**.25
            self.assertTrue(np.all(surface[..., 0] == round(r*255)))

    def test_toksvig_monotone_over_eleven_octaves(self):
        # Each successive 2x2 reduction cancels one independent +/- tilt.
        # The exact length of the unnormalised first moment is cos(tilt)**m.
        x = np.arange(1024)
        theta = .12 * sum(2*((x >> bit) & 1) - 1 for bit in range(10))
        row = np.stack((np.sin(theta), np.zeros_like(theta), np.cos(theta)), 1)
        normals = np.broadcast_to(row.astype("f"), (1024, 1024, 3))
        albedo = np.full((1024, 1024, 4), .15, "f")
        surface = np.full_like(normals, [.4**4, .75, .2])
        means = []
        for m, (_, xy, s) in enumerate(t.terrain_mips(albedo, normals, surface)):
            self.assertEqual(xy.shape, (1024 >> m, 1024 >> m, 2))
            length = np.cos(.12)**m
            expected = 255 * (.4**4 + .35*(1-length)/length)**.25
            np.testing.assert_allclose(s[..., 0], expected, atol=.51)
            means.append(s[..., 0].mean())
        self.assertEqual(len(means), 11)
        self.assertTrue(np.all(np.diff(means) >= 0), means)
        self.assertGreater(means[-1] - means[0], 15)

    def test_seam_detector_and_macro(self):
        seed = json.loads(t.LOCK.read_text())["macro_seed"]
        mips = t.macro_tread(seed)
        macro, tread = next(mips)
        self.assertEqual(macro.shape, (1024, 1024, 4))
        self.assertEqual(tread.shape, macro.shape)
        self.assertTrue(np.all(macro[..., 3] == 255))
        self.assertLess(t.seam_ratio(macro), 1.6)
        self.assertLess(t.seam_ratio(tread), 1.6)
        self.assertGreater(np.ptp(tread[..., 2]), 240)
        # A vertical cut through either arm must see four distinct impressions.
        for column in (352, 671):
            height = tread[:, column, 2]
            inside = height > 127
            self.assertEqual(np.count_nonzero(inside & ~np.roll(inside, 1)), 4)
            self.assertLess(np.count_nonzero((height > 25) & (height < 230)), 96)
        self.assertLess(tread[:, 511:513, 2].max(), 12)
        self.assertGreater(np.ptp(tread[..., 1]), 200)
        self.assertGreater(tread[:, :30, 2].std(), 1)
        # Exercise the actual BC7 encoder even without an external pack.
        for image, opaque in ((macro, True), (tread, False)):
            patch = image[:128, 512:640]
            raw = t.compress(patch, 145, opaque=opaque)
            self.assertEqual(len(raw), 128**2)
            decoded = t.decode(raw, 128, 145)
            if opaque:
                self.assertTrue(np.all(decoded[..., 3] == 255))
            else:
                self.assertGreater(np.ptp(decoded[..., 2]), 240)
                self.assertGreater(np.ptp(decoded[..., 3]), 60)
        for side in (512, 256, 128, 64, 32, 16, 8, 4, 2, 1):
            small_macro, small_tread = next(mips)
            for image in (small_macro, small_tread):
                self.assertEqual(image.shape, (side, side, 4))
            self.assertTrue(np.all(small_macro[..., 3] == 255))
        np.testing.assert_allclose(small_macro[0, 0], macro.mean((0, 1)), atol=1)
        self.assertAlmostEqual(small_tread[0, 0, 2], tread[..., 2].mean(), delta=1)
        self.assertGreater(small_tread[0, 0, 3], tread[..., 3].mean())
        self.assertIsNone(next(mips, None))
        macro[0] = 0
        self.assertGreater(t.seam_ratio(macro), 3)

    def test_micro_relief_and_bc5_bounds(self):
        y, x = np.indices((32, 32), dtype="f")
        grit = ((x + y) % 2 - .5)
        h = .5 + .32*np.sin(x*np.pi/16) + .05*grit
        normal = np.dstack((.5 + .25*grit, .5 - .16*grit, np.ones_like(h)))
        maps = [np.dstack((h, h, h)), normal, h, h, h]
        for layer in json.loads(t.LOCK.read_text())["layers"]:
            name, c = layer["name"], layer["calibration"]
            base, smooth, _ = t.calibrate(maps, c)
            a, n, s = t.calibrate(maps, c, name)
            self.assertGreater(n[..., 0].std(), smooth[..., 0].std())
            self.assertGreater(abs(np.diff(a[..., 3], axis=0)).mean(),
                               abs(np.diff(base[..., 3], axis=0)).mean())
            for _, xy, _ in t.terrain_mips(a, n, s):
                check_normals(self, t.compress(xy, 141, periodic=True))

    def test_calibration(self):
        y, x = np.indices((64, 64), dtype="f")
        h = .5 + .35*np.sin(x*np.pi/8)*np.cos(y*np.pi/16)
        maps = [np.dstack((h, h, h)), np.full((64, 64, 3), [.5, .5, 1], "f"), h, h, h]
        means = {}
        for layer in json.loads(t.LOCK.read_text())["layers"]:
            name, c = layer["name"], layer["calibration"]
            grade = t.GRADES[name]
            self.assertTrue(.34 <= grade.flatten <= .44)
            a, n, s = t.calibrate(maps, c, name)
            means[name] = (a[..., :3]*t.LUMA).sum(2).mean()
            self.assertAlmostEqual(means[name], grade.reflectance, delta=.002)
            self.assertTrue(np.all((a[..., :3] > 0) & (a[..., :3] < 1)))
            self.assertEqual(np.ptp(a[..., 3]), 1)
            # Every spatial operation must commute with moving the wrap seam.
            shifted = [np.roll(v, (7, 11), axis=(0, 1)) for v in maps]
            for result, original in zip(t.calibrate(shifted, c, name), (a, n, s)):
                np.testing.assert_allclose(result, np.roll(original, (7, 11), axis=(0, 1)), atol=1e-6)
        self.assertAlmostEqual(min(means.values()), .042, delta=.005)
        self.assertAlmostEqual(max(means.values()), .249, delta=.01)
        self.assertLess(means["forest_floor"], means["steppe_loam"])
        self.assertLess(means["steppe_loam"], means["meadow_turf"])
        self.assertGreater(means["sedimentary_cliff"], 1.7 * means["quarry_basalt"])

    def test_road_exposure_grain_and_roughness(self):
        # Broad exposure and fine aggregate occupy orthogonal axes. Compare
        # relative contrast so changing the target mean alone cannot pass.
        y, x = np.indices((32, 512), dtype="f")
        grain = (y % 2 - .5)
        h = .5 + .09*np.cos(x*np.pi/256) + .04*grain
        maps = [np.dstack((h, h, h)), np.full((*h.shape, 3), [.5, .5, 1], "f"),
                h, .5 + .12*grain, np.ones_like(h)]
        for layer in json.loads(t.LOCK.read_text())["layers"]:
            if layer["name"] not in ("weathered_road", "road_gravel"):
                continue
            c = layer["calibration"]
            base, _, smooth = t.calibrate(maps, c)
            a, _, s = t.calibrate(maps, c, layer["name"])
            old, new = [(v[..., :3]*t.LUMA).sum(2) for v in (base, a)]
            for axis in (0, 1):
                self.assertGreater(new.mean(axis).std()/new.mean(),
                                   1.10 * old.mean(axis).std()/old.mean())
            self.assertGreater((s[..., 0]**.25).std(), 1.15 * (smooth[..., 0]**.25).std())

    def test_turf_rejects_neon_even_after_bc7(self):
        layer = json.loads(t.LOCK.read_text())["layers"][1]
        y, x = np.indices((64, 64), dtype="f")
        h = .5 + .32*np.sin(x*np.pi/16)
        rgb = np.dstack((h, h, h))
        rgb[y % 8 == 0] = [0, 1, 0]
        rgb[y % 8 == 4] = [1, 1, 0]
        maps = [rgb, np.full_like(rgb, [.5, .5, 1]), h, h, h]
        images = next(t.terrain_mips(*t.calibrate(maps, layer["calibration"], "meadow_turf")))
        decoded = t.decode(t.compress(images[0], 146), 64, 146)
        for image in (images[0], decoded):
            colors = image[..., :3].astype("f")
            r, g, b = colors.mean((0, 1))
            self.assertTrue(b < r < g)
            self.assertLessEqual((1 - colors.min(2)/colors.max(2)).max(), .55)


class Container(unittest.TestCase):
    def test_offline_cache_miss_never_fetches(self):
        files = json.loads(t.LOCK.read_text())["layers"][0]["files"]
        with TemporaryDirectory() as cache, patch.object(t, "urlopen") as request:
            with self.assertRaises(FileNotFoundError):
                t.source(next(iter(files.values())), Path(cache), offline=True)
            request.assert_not_called()

    def test_provenance(self):
        self.assertLess(t.LOCK.stat().st_size, 25*1024)
        layers = json.loads(t.LOCK.read_text())["layers"]
        self.assertEqual([(l["index"], l["name"]) for l in layers], list(enumerate(t.NAMES)))
        for layer in layers:
            self.assertEqual(layer["license"], "CC0-1.0")
            for f in layer["files"].values():
                self.assertIn(layer["id"], f["url"])
                self.assertTrue(f["url"].startswith("https://"))
                self.assertRegex(f["sha256"], "^[0-9a-f]{64}$")
                if (t.CACHE / "cc0" / f["url"].split("=")[-1].split("/")[-1]).exists():
                    t.source(f, t.CACHE, True)

    def test_header_digest_and_corruption(self):
        blobs = [bytes([i])*i for i in range(1, 5)]
        data = t.package(blobs)
        self.assertEqual(struct.unpack("<4s9IQ", data[:48]), (b"TPBR", 1, 12, 1024, 1024, 0, 1, 2, 3, 4, 0))
        self.assertEqual(hashlib.sha256(data[:-32]).digest(), data[-32:])
        self.assertEqual(t.unpack(data), blobs)
        for i in (0, 4, 8, 12, 16, 20, 24, 40, 48, -1):
            broken = bytearray(data)
            broken[i] ^= 1
            if 0 <= i < 48:
                broken[-32:] = hashlib.sha256(broken[:-32]).digest()
            with self.assertRaises(ValueError):
                t.unpack(broken)

    def read_array(self, blob, fmt, side, layers):
        count = side.bit_length()
        off = 80 + 24*count
        size = 60 if fmt == 141 else 44
        self.assertEqual(blob[:12], b"\xabKTX 20\xbb\r\n\x1a\n")
        self.assertEqual(struct.unpack_from("<13I2Q", blob, 12),
                         (fmt, 1, side, side, 0, layers, 1, count, 2, off, size, 0, 0, 0, 0))
        dfd = bytearray(size)
        dfd[0], dfd[8], dfd[10] = size, 2, size-4
        dfd[12:18] = bytes([132 if fmt == 141 else 134, 1, 2 if fmt == 146 else 1, 0, 3, 3])
        dfd[20], dfd[30] = 16, 63 if fmt == 141 else 127
        dfd[40:44] = b"\xff"*4
        if fmt == 141:
            dfd[44:48] = bytes([64, 0, 63, 1])
            dfd[56:] = b"\xff"*4
        self.assertEqual(blob[off:off+size], dfd)
        at = off + size
        for m in reversed(range(count)):
            pos, length, expected = struct.unpack_from("<QQQ", blob, 80 + m*24)
            self.assertEqual(pos, at)
            self.assertEqual(expected, layers * ((max(1, side >> m)+3)//4)**2 * 16)
            at += length
            frame = blob[pos:at]
            params = zstd.get_frame_parameters(frame)
            self.assertTrue(params.has_checksum)
            self.assertEqual(params.content_size, expected)
            self.assertEqual(params.dict_id, 0)
            cursor = zstd.frame_header_size(frame)
            while True:
                block = int.from_bytes(frame[cursor:cursor+3], "little")
                mode, length = (block >> 1) & 3, block >> 3
                self.assertNotEqual(mode, 3)
                self.assertLessEqual(length, 128*1024)
                cursor += 3 + (1 if mode == 1 else length)
                self.assertLessEqual(cursor, len(frame)-4)
                if block & 1:
                    break
            self.assertEqual(cursor + 4, len(frame))
            raw = zstd.ZstdDecompressor().decompress(frame, allow_extra_data=False)
            self.assertEqual(len(raw), expected)
            if fmt == 141:
                check_normals(self, raw)
            else:
                self.assertTrue(np.all(np.frombuffer(raw, "u1")[::16] & 127 == 64))
            yield m, raw
        self.assertEqual(at, len(blob))

    def test_array_order_and_small_mips(self):
        for fmt in (141, 145, 146):
            levels = []
            for n in (8, 4, 2, 1):
                levels.append(b"".join(t.compress(np.full((n, n, 2 if fmt == 141 else 4), v, "u1"), fmt)
                                       for v in (101, 151)))
            blob = t.ktx((fmt, 8, 2), levels)
            for m, raw in self.read_array(blob, fmt, 8, 2):
                self.assertEqual(raw, levels[m])
            with self.assertRaises(ValueError):
                t.ktx((fmt, 8, 2), levels[:-1] + [bytes(16)])

    def test_full_profiles(self):
        # Clean checkout has no external pack. Exercise the exact production
        # extents there too, using tiny repeated-block fixtures in memory.
        real = t.OUTPUT.is_file()
        profiles = ((146, 1024, 12), (141, 1024, 12), (145, 1024, 12), (145, 1024, 2))
        self.assertEqual(t.PROFILES, profiles)
        if real:
            data = t.OUTPUT.read_bytes()
            self.assertEqual(hashlib.sha256(data[:-32]).digest(), data[-32:])
            blobs = t.unpack(data)
        else:
            blobs = []
            for fmt, side, count in profiles:
                block = (b"\x80\x80" + bytes(6))*2 if fmt == 141 else b"\x40" + bytes(15)
                levels = [block * (count * max(1, (side >> m)//4)**2) for m in range(side.bit_length())]
                blobs.append(t.ktx((fmt, side, count), levels))
        layers = json.loads(t.LOCK.read_text())["layers"]
        for j, (fmt, side, count) in enumerate(profiles):
            self.assertEqual(struct.unpack_from("<I", blobs[j], 40)[0], 11)
            coarser = {}
            for m, raw in self.read_array(blobs[j], fmt, side, count):
                if not real:
                    continue
                stride = len(raw)//count
                if j == 0 and side >> m >= 16:
                    # Check decoded BC7 levels while three lines are resolvable.
                    # Measure three equally spaced depressions together at every
                    # phase. A single broad mineral streak is not a joint grid.
                    slab = t.decode(raw[10*stride:11*stride], side >> m, fmt)
                    for signal in (slab[..., 3], slab[..., 1]):
                        for axis in (0, 1):
                            profile = signal.mean(axis)
                            pitch = round(len(profile) / 3)
                            triplet = (profile + np.roll(profile, pitch) + np.roll(profile, -pitch)) / 3
                            self.assertGreater(triplet.min(), .85 * profile.mean(), (m, axis))
                            if m == 0:
                                self.assertGreater(signal.astype("f").std(), 10)
                if j in (2, 3):
                    words = np.frombuffer(raw if j == 2 else raw[:stride], "<u8").reshape(-1, 2)
                    self.assertTrue(np.all(words[:, 0] >> 49 == 32767))
                    self.assertTrue(np.all(words[:, 1] & 1 == 1))
                if m and j != 2:
                    continue
                for i in range(count):
                    p = t.decode(raw[i*stride:(i+1)*stride], side >> m, fmt)
                    if j == 2:
                        # read_array walks coarse to fine. Allow two 8-bit codes
                        # for independent BC7 endpoint fits on adjacent levels.
                        rough = p[..., 0].mean()
                        if i in coarser:
                            self.assertLessEqual(rough, coarser[i] + 2, (i, m))
                        coarser[i] = rough
                        if m:
                            continue
                    self.assertLess(t.seam_ratio(p), 2.2, (j, i))
                    if j == 0:
                        rgb = p[..., :3]
                        self.assertGreater(rgb.min(), 0)
                        self.assertLess(rgb.max(), 255)
                        name = layers[i]["name"]
                        y = (t.linear(rgb.astype("f")/255)*t.LUMA).sum(2)
                        self.assertAlmostEqual(y.mean(), t.GRADES[name].reflectance, delta=.003)
                        lo, hi = np.percentile(y, (5, 95))
                        self.assertGreater(hi - lo, (.35 if name == "dry_sand" else .45)*y.mean(), name)
                        if name == "quarry_basalt":
                            self.assertLess(y.mean(), .085)
                            self.assertLess(lo, .035)
                            # Local rust staining against a neutral charcoal matrix.
                            self.assertGreater(np.percentile(rgb[..., 0].astype("f") - rgb[..., 2], 99), 8)
                        if name in ("charred_ash", "cooled_slag"):
                            self.assertLess(np.ptp(rgb.mean((0, 1))), 3)
                        if name == "meadow_turf":
                            r, g, b = rgb.mean((0, 1))
                            self.assertTrue(b < r < g)
                            self.assertTrue(np.all(rgb.min(2) >= .45*rgb.max(2)))
                        self.assertGreaterEqual(np.ptp(p[..., 3]), 250)
                        self.assertLess(t.seam_ratio(p[..., 3]), 2.2)
                    if j == 1 and i == 3:
                        # The former scan produced coherent bands across rows.
                        # An isotropic granular relief has little row-average energy.
                        xy = p.astype("f") - 127.5
                        for axis in (0, 1):
                            self.assertLess(xy.mean(axis).std(), .16 * xy.std())
                        self.assertGreater(xy.std(), 4)
                    if j == 2:
                        target = .82 if i == 11 else layers[i]["calibration"]["roughness"]
                        self.assertAlmostEqual(p[..., 0].mean()/255, target, delta=.01)
                    if j == 3 and i == 0:
                        self.assertTrue(np.all(p[..., :3].std((0, 1)) > 20))
                        self.assertTrue(np.all(p[..., 3] == 255))
                    if j == 3 and i == 1:
                        self.assertGreater(np.ptp(p[..., 2]), 240)
                        self.assertGreater(np.ptp(p[..., 1]), 200)
                        self.assertGreater(np.ptp(p[..., 3]), 60)


if __name__ == "__main__":
    unittest.main()
