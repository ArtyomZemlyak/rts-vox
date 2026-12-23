"""An offline source failure must not partially publish a generated pack."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

if __package__:
    from . import world_files
else:
    import world_files


class Publication(unittest.TestCase):
    def setUp(self):
        work = TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.file = Path(work.name) / "shape.bin"
        self.file.write_bytes(b"old")

    def test_bad_second_bake_leaves_old_files_intact(self):
        def incomplete():
            yield self.file, b"new"
            raise ValueError("invalid source")

        with self.assertRaisesRegex(ValueError, "invalid source"):
            world_files.finish(incomplete())
        self.assertEqual(self.file.read_bytes(), b"old")

    def test_conflicting_outputs_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "Duplicated"):
            world_files.finish([(self.file, b"one"), (self.file, b"two")])
        self.assertEqual(self.file.read_bytes(), b"old")

    def test_verify_never_repairs_missing_or_stale_outputs(self):
        other = self.file.with_suffix(".rgba")
        outputs = [(self.file, b"new"), (other, b"colour")]
        with self.assertRaisesRegex(ValueError, "shape.bin, shape.rgba"):
            world_files.finish(outputs, verify=True)
        self.assertFalse(other.exists())
        self.assertEqual(self.file.read_bytes(), b"old")
        world_files.finish(outputs)
        stamp = other.stat().st_mtime_ns
        world_files.finish(outputs, verify=True)
        self.assertEqual(other.stat().st_mtime_ns, stamp)
        self.assertEqual(len(list(other.parent.iterdir())), 2)


if __name__ == "__main__":
    unittest.main()
