"""FLPK v1 conformance and repeatability with real and miniature payloads."""
from hashlib import sha256
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
import unittest

if __package__:
    from . import pack_fleet_vpak as fleet
else:
    import pack_fleet_vpak as fleet


class FleetTests(unittest.TestCase):
    def test_two_real_builds(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "fleet.vpak"
            hashes = []
            for _ in range(2):
                result = fleet.build(path)
                with path.open("rb") as stream:
                    import hashlib
                    hashes.append(hashlib.file_digest(stream, "sha256").hexdigest())
                self.assertEqual(hashes[-1], result)
            self.assertEqual(*hashes)
            self.assertEqual(fleet.verify(path), hashes[0])
            if fleet.OUTPUT.exists():
                self.assertEqual(fleet.verify(), hashes[0])

    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.path = self.root / "fleet.vpak"
        self.keys = ["SkobaDrone", "A"*32] + [f"Test{i}" for i in range(33)]
        self.catalog = self.root / "catalog.in"
        self.catalog.write_text("foundry_models!(" + ", ".join(self.keys) + ")")
        self.keys += ["SkobaDrone/compact", "SkobaDrone/cargo"]
        for key in self.keys:
            (self.root / key).mkdir(parents=True)
            (self.root / key / "model.vxm").write_bytes(b"VXM1" + key.encode())

    def test_binary_contract(self):
        fleet.build(self.path, self.root)
        data = self.path.read_bytes()
        self.assertEqual(data[:32], struct.pack("<4sII20x", b"FLPK", 1, 37))
        end = 32 + 37*80
        for i, key in enumerate(sorted(self.keys)):
            padded, start, size, digest = struct.unpack_from("<32sQQ32s", data, 32 + i*80)
            self.assertEqual(padded, key.encode().ljust(32, b"\0"))
            self.assertEqual(start, (end+7) & ~7)
            self.assertEqual(data[end:start], bytes(start-end))
            end = start + size
            self.assertEqual(data[start:end], b"VXM1" + key.encode())
            self.assertEqual(digest, sha256(data[start:end]).digest())
        self.assertEqual(data[end:], sha256(data[:end]).digest())

    def test_corruption_even_with_recomputed_trailer(self):
        fleet.build(self.path, self.root)
        original = self.path.read_bytes()
        for i in (0, 12, 32, 64, 72, 80, 2992, 3028, -1):
            data = bytearray(original)
            data[i] ^= 1
            if i >= 0:
                data[-32:] = sha256(data[:-32]).digest()
            self.path.write_bytes(data)
            with self.assertRaises(ValueError):
                fleet.verify(self.path, self.root)

    def test_invalid_key_and_atomic_failure(self):
        fleet.build(self.path, self.root)
        original = self.path.read_bytes()
        text = self.catalog.read_text()
        for bad in ("A"*33, "../bad", "Test0", "é"):
            self.catalog.write_text(text.replace("A"*32, bad), encoding="utf-8")
            with self.assertRaises(ValueError):
                fleet.build(self.path, self.root)
            self.assertEqual(original, self.path.read_bytes())


if __name__ == "__main__":
    unittest.main()
