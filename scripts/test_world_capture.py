"""Exercise the native capture supervisor without a GPU or a game window."""
import os
from pathlib import Path
import sys
import tempfile
import unittest

if __package__:
    from . import world_capture as capture
else:
    import world_capture as capture


class CaptureTest(unittest.TestCase):
    def setUp(self):
        tree = tempfile.TemporaryDirectory()
        self.addCleanup(tree.cleanup)
        self.log = Path(tree.name) / "capture.log"

    def run_child(self, code, timeout=5):
        capture.run_capture([sys.executable, "-B", "-c", code], os.environ.copy(), self.log, timeout)

    def test_log_is_fresh_and_combines_stderr(self):
        self.log.write_text("ERROR from an old run")
        self.run_child("import sys; print('CAPTURE complete', file=sys.stderr)")
        self.assertEqual(self.log.read_text().strip(), "CAPTURE complete")

    def test_fatal_message_split_across_reads_interrupts_a_stalled_capture(self):
        # The token crosses the 64 KiB reader boundary. A missed token would time out.
        with self.assertRaisesRegex(RuntimeError, "DeviceLost"):
            self.run_child("import time; print('a'*65532+'DeviceLost', flush=True); time.sleep(20)")
        self.assertTrue(self.log.read_bytes().strip().endswith(b"DeviceLost"))

    def test_error_on_normal_exit_and_explicit_failure(self):
        for message in ("panicked", "ERROR"):
            with self.assertRaisesRegex(RuntimeError, message):
                self.run_child(f"print('{message}')")
        with self.assertRaisesRegex(RuntimeError, r"failed \(9\)"):
            self.run_child("raise SystemExit(9)")

    def test_timeout_keeps_the_log_and_releases_it(self):
        with self.assertRaisesRegex(RuntimeError, "timed out"):
            self.run_child("import time; time.sleep(20)", timeout=.15)
        self.log.unlink()


if __name__ == "__main__":
    unittest.main()
