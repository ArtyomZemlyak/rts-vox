"""GPU-free FPBR contract checks, including validation of the installed BC blocks."""
from hashlib import sha256
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
import unittest

import numpy as np
import zstandard as zstd

if __package__:
    from . import fleet_pbr_pack as f
else:
    import fleet_pbr_pack as f


class FactionTests(unittest.TestCase):
    def test_locked_sources(self):
        layers, spec = f.sources()
        self.assertEqual(len(layers), 10)
        scans = {e["id"] for e in layers if e["creationMethod"] in ("PBRMultiAngle", "PBRPhotogrammetry")}
        for i, e in enumerate(layers):
            self.assertEqual(e["index"], i)
            self.assertIn(e.get("detailScan", e["id"]), scans)
            archive = e["files"]["zip"]
            filename = e["id"] + "_1K-JPG.zip"
            self.assertEqual(archive["url"], "https://ambientcg.com/get?file=" + filename)
            self.assertRegex(archive["sha256"], "^[a-f0-9]{64}$")
            if (f.codec.CACHE / "cc0" / filename).exists():
                f.codec.source(archive, f.codec.CACHE, True)
        sheet = f.SHEETS / spec["filename"]
        if sheet.exists():
            self.assertEqual(sha256(sheet.read_bytes()).hexdigest(), spec["sha256"])

    def test_directory_offsets_and_corruption(self):
        blobs = [bytes([n])*n for n in (17, 8, 23, 3)]
        data = f.package(blobs)
        self.assertEqual(data[:32], struct.pack("<4sIIII12x", b"FPBR", 1, 10, 1024, 1024))
        self.assertEqual(struct.unpack_from("<8I", data, 32), (64, 17, 88, 8, 96, 23, 120, 3))
        self.assertEqual(data[81:88], bytes(7))
        self.assertEqual(data[-32:], sha256(data[:-32]).digest())
        self.assertEqual(f.unpack(data), blobs)
        for k in (0, 4, 8, 12, 16, 20, 24, 32, 36, 40, 52, 60, 81, -1):
            damaged = bytearray(data)
            damaged[k] ^= 1
            if k >= 0:
                damaged[-32:] = sha256(damaged[:-32]).digest()
            with self.assertRaises(ValueError):
                f.unpack(damaged)

    def test_fallback_is_periodic_and_hash_mismatch_fails(self):
        _, spec = f.sources()
        with TemporaryDirectory() as d:
            path = Path(d) / "missing.jpg"
            mask = f.codec.quant(f.grime(spec, path))
            self.assertEqual(mask.shape, (1024, 1024, 4))
            np.testing.assert_array_equal(mask, f.codec.quant(f.grime(spec, path)))
            for channel in mask.transpose(2, 0, 1):
                self.assertLess(f.codec.seam_ratio(channel), 1.7)
                self.assertGreater(channel.std(), 8)
            path.write_bytes(b"damaged")
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                f.grime(spec, path)

    def test_orm_endpoint_limits(self):
        rng = np.random.default_rng(42)
        for i, finish in enumerate(f.FINISHES):
            image = rng.integers(0, 256, (16, 16, 4), dtype="u1")
            image[..., 3] = 255
            decoded = f.codec.decode(f.orm_blocks(image, i), 16, 145)
            self.assertTrue(np.all(decoded[..., 3] == 255))
            self.check_ranges(i, decoded)

    def check_ranges(self, i, orm):
        for j, (lo, hi) in enumerate(f.FINISHES[i][-2:], 1):
            p = orm[..., j]
            self.assertGreaterEqual(p.min()/255, lo)
            self.assertLessEqual(p.max()/255, max(hi, 1/255))

    def test_all_ktx_frames(self):
        if f.OUTPUT.exists():
            blobs = f.unpack(f.OUTPUT.read_bytes())
        else:
            # Keep full extents in source-only checkouts without requiring downloads.
            blobs = []
            for i, fmt in enumerate((146, 141, 145, 145)):
                count = 1 if i == 3 else 10
                block = f.codec.compress(np.full((4, 4, 2 if i == 1 else 4), 128, "u1"),
                                         fmt, opaque=i != 3)
                chain = [block * (count * max(1, 256 >> m)**2) for m in range(11)]
                blob = bytearray(f.codec.ktx((fmt, 1024, count), chain))
                if i == 3:
                    struct.pack_into("<I", blob, 32, 0)
                blobs.append(blob)
        total = 0
        for i, blob in enumerate(blobs):
            fmt = (146, 141, 145, 145)[i]
            layers = 0 if i == 3 else 10
            dfd = f.codec.bc._expected_dfd(fmt, i == 1)
            self.assertEqual(blob[:12], b"\xabKTX 20\xbb\r\n\x1a\n")
            self.assertEqual(struct.unpack_from("<13I2Q", blob, 12),
                             (fmt, 1, 1024, 1024, 0, layers, 1, 11, 2, 344, len(dfd), 0, 0, 0, 0))
            cursor = 344+len(dfd)
            self.assertEqual(blob[344:cursor], dfd)
            for m in reversed(range(11)):
                offset, length, size = struct.unpack_from("<QQQ", blob, 80 + 24*m)
                self.assertEqual(cursor, offset)
                self.assertEqual(size, max(1, layers)*max(4, 1024 >> m)**2)
                cursor += length
                frame = blob[offset:cursor]
                params = zstd.get_frame_parameters(frame)
                self.assertTrue(params.has_checksum)
                self.assertEqual(params.content_size, size)
                raw = zstd.ZstdDecompressor().decompress(frame, allow_extra_data=False)
                self.assertEqual(len(raw), size)
                total += size
                words = np.frombuffer(raw, "<u8").reshape(-1, 2)
                if i == 1:
                    a = (words & 255).astype("i")
                    b = (words >> 8 & 255).astype("i")
                    bound = np.maximum(abs(2*a-255), abs(2*b-255))
                    self.assertTrue(np.all((bound**2).sum(1) <= 255**2))
                    self.assertTrue(np.all(a >= b))
                    self.assertTrue(np.all(words[a == b] >> 16 == 0))
                else:
                    lo, hi = words.T
                    self.assertTrue(np.all(lo & 127 == 64))
                    if i != 3:
                        self.assertTrue(np.all(lo >> 49 == 32767))
                        self.assertTrue(np.all(hi & 1 == 1))
            self.assertEqual(cursor, len(blob))
        self.assertEqual(total, 43341968)

    @unittest.skipUnless(f.OUTPUT.exists(), "Requires the external faction bank")
    def test_decoded_calibration_and_wrap(self):
        colors, normals, surfaces, mask = map(f.read_level, f.unpack(f.OUTPUT.read_bytes()))
        for i, (a, n, orm) in enumerate(zip(colors, normals, surfaces)):
            with self.subTest(layer=f.NAMES[i]):
                self.check_ranges(i, orm)
                for pixels in (a[..., :3], n, orm[..., :3]):
                    self.assertLess(f.codec.seam_ratio(pixels), 1.8)
                self.assertGreater(n.std(), .5)
                if i == 0:
                    y = (a[..., :3]*f.codec.LUMA).sum(2).mean()/255
                    self.assertTrue(.76 <= y <= .84)
        for channel in mask[0].transpose(2, 0, 1):
            self.assertLess(f.codec.seam_ratio(channel), 1.8)
            self.assertGreater(channel.std(), 8)
        rain = mask[0][..., 1].astype("f")
        self.assertGreater(abs(np.diff(rain, axis=1)).mean(), 2*abs(np.diff(rain, axis=0)).mean())


if __name__ == "__main__":
    unittest.main()
