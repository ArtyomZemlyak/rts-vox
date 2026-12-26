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
        # On Windows sys.executable in a venv can be a redirector that
        # spawns a second process holding stdout, unlike the native client.
        # Test the child that actually owns the log and runs the payload.
        interpreter = getattr(sys, "_base_executable", None) if os.name == "nt" else None
        capture.run_capture([interpreter or sys.executable, "-B", "-c", code],
                            os.environ.copy(), self.log, timeout)

    def test_quiet_stills_and_explicit_limits_do_not_schedule_unbounded_work(self):
        self.assertEqual(capture.capture_limits({}, True), (15, 1))
        self.assertEqual(capture.capture_limits({}, False), (200, 2))
        env = dict(RTS_VOX_CAPTURE_FPS="12", RTS_VOX_CAPTURE_WORKERS="2", RAYON_NUM_THREADS="1")
        self.assertEqual(capture.capture_limits(env, False), (12, 1))
        for key, invalid in {"RTS_VOX_CAPTURE_FPS": ["", "0", "201", "1.5", "-1"],
                             "RTS_VOX_CAPTURE_WORKERS": ["0", "3", "many"]}.items():
            for value in invalid:
                with self.subTest(key=key, value=value), self.assertRaisesRegex(ValueError, key):
                    capture.capture_limits({key: value}, True)

    def test_capture_caps_apply_to_native_workers_and_long_supervised_films(self):
        from unittest.mock import patch
        class Recorded(Exception):
            pass
        def record(args, env, log, timeout=600):
            self.assertEqual(args[args.index("--fps-limit") + 1], "12")
            self.assertIn("--profile-background", args)
            self.assertIn("--mute", args)
            for name in ("compute", "nav", "physics"):
                self.assertEqual(args[args.index(f"--{name}-workers") + 1], "1")
            self.assertEqual(env["RAYON_NUM_THREADS"], "1")
            self.assertNotIn("RTS_VOX_SHADER_DIR", env)
            self.assertEqual(timeout, 600 if "--paused" in args else 720)
            raise Recorded()
        caps = dict(RTS_VOX_CAPTURE_FPS="12", RTS_VOX_CAPTURE_WORKERS="1",
                    RTS_VOX_SHADER_DIR="unused")
        with patch.dict(os.environ, caps), patch.object(capture, "run_capture", record):
            for frames in (None, 7199):
                with self.subTest(frames=frames), self.assertRaises(Recorded):
                    capture.capture_scene("scene", "exe", self.log.parent, "golden",
                                          {"zone": None}, "1920,1080", battle_frames=frames)

    def test_material_proof_requires_uploaded_manifest_and_preserves_input(self):
        from unittest.mock import patch
        import hashlib
        root = self.log.parent
        data = b'{"schema":"earth-candidate/1"}'
        (root / "candidate.json").write_bytes(data)
        signature = hashlib.sha256(data).hexdigest()
        def render(args, env, log):
            self.assertEqual(args[args.index("--ground-materials") + 1], str(root.resolve()))
            log.write_text("CAPTURE complete\nLoaded earth candidate " + "0"*64)
        with patch.object(capture, "run_capture", render):
            with self.assertRaisesRegex(RuntimeError, "requested materials"):
                capture.capture_scene("scene", "exe", root/"result", "golden", {"zone": None},
                                      "1920,1080", materials=root)
        self.assertEqual(hashlib.sha256((root/"candidate.json").read_bytes()).hexdigest(), signature)

    def test_water_study_is_paused_only_and_checks_the_native_contact(self):
        from unittest.mock import patch
        out = self.log.parent / "result"
        def capture_study(contact, count=7, **kwargs):
            route = {str(i): (1,5,8,2,2,0,0,45) for i in range(count)}
            capture.capture_scene("scene", "exe", out, "golden", route,
                                  "1280,720", water_contact=contact, **kwargs)
        def render(args, env, log):
            self.assertIn("--paused", args)
            self.assertEqual(args[args.index("--water-contact")+1], "60,12,64,flux")
            log.write_text("CAPTURE complete\nWATER_CONTACT mode=ring pos=[60.5, 12.0, 64.5]")
        hit = (60,12,64,"flux")
        with patch.object(capture, "run_capture", render):
            for args in [(hit, 4), ((0,0,4,"flux"),), ((-1,3,7,"ring"),),
                         ((1,4,8,"other"),), ((1,3,8.0,"flux"),)]:
                with self.assertRaises(ValueError):
                    capture_study(*args)
            with self.assertRaises(ValueError):
                capture_study(hit, battle_frames=10)
            with self.assertRaisesRegex(RuntimeError, "No water contact"):
                capture_study(hit)

    def test_water_log_rejects_wrong_cell_or_duplicate_marker(self):
        pos = (60, 12, 64, "flux")
        hit = "WATER_CONTACT mode=flux pos=[60.5, 11.75, 64.5]"
        self.assertTrue(capture.contact_logged(hit, pos))
        for stale in (hit+hit, hit.replace("60.5", "60"), hit.replace("11.75", "11"),
                      hit.replace("11.75", "12.5"), hit.replace("64.5", "NaN")):
            self.assertFalse(capture.contact_logged(stale, pos))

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
