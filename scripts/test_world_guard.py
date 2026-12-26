"""Resource policy tests. No game, compiler or OS job object is started."""
import os
from types import SimpleNamespace
import unittest
from unittest.mock import patch

if __package__:
    from . import world_guard as guard
else:
    import world_guard as guard


class WorldGuardTests(unittest.TestCase):
    def test_descendants_are_excluded_but_other_worktrees_are_detected(self):
        own = [(45, "rustc.exe", 22), (66, "blast.exe", 45), (22, "cargo.exe", 83)]
        self.assertFalse(guard.other_work(own+[(82, "shell.exe", 1)], 83))
        for name in ("cargo.exe", "blast-123.exe", "sim_core-a45.exe", "golden-3.exe", "link.exe"):
            self.assertTrue(guard.other_work(own+[(64, name, 1)], 83))

    def test_throttle_never_increases_the_user_limit(self):
        for start in [100, 400, 1000]:
            rates = [guard.cpu_budget(start, v, False, False) for v in (.2, .7, .85, .95)]
            self.assertEqual(rates, [start, min(start, 600), min(start, 250), 75])
            self.assertLessEqual(guard.cpu_budget(start, .2, True, False), min(start, 250))
            self.assertLessEqual(guard.cpu_budget(start, .2, False, True), min(start, 250))
        self.assertAlmostEqual(guard.usage((10, 100), (160, 300)), .25)
        self.assertEqual(guard.usage((20, 100), (20, 100)), 1.0)

    def test_affinity_is_subset_of_allowed_cores(self):
        for mask in [1, 0x54, 255, 0xc0, 0x80, (1 << 63) | 0x23]:
            selected = guard.affinity(mask)
            self.assertEqual(selected & mask, selected)
            self.assertEqual(selected.bit_count(), min(mask.bit_count(), 2))
        self.assertEqual(guard.affinity(255), 0xc0)

    def test_worker_settings_do_not_escape_or_raise_a_lower_frame_cap(self):
        base = dict(CARGO_BUILD_JOBS="6", RTS_VOX_CAPTURE_FPS="9", RUST_MIN_STACK="6500000")
        env = guard.child_env(base)
        self.assertTrue(all(env[k] == "1" for k in guard.WORKERS))
        self.assertEqual(env["RTS_VOX_CAPTURE_FPS"], "9")
        self.assertEqual(env["RUST_MIN_STACK"], base["RUST_MIN_STACK"])
        self.assertEqual(guard.child_env({"RTS_VOX_CAPTURE_FPS": "200"})["RTS_VOX_CAPTURE_FPS"], "15")
        self.assertEqual(len(base), 3)
        self.assertEqual(base["CARGO_BUILD_JOBS"], "6")

    @unittest.skipUnless(os.name == "nt", "Windows child creation flags")
    def test_throttle_immediately_recovers_slowly_and_forwards_command_result(self):
        from unittest.mock import Mock
        host = Mock()
        host.clock.side_effect = [(0, 0), (1, 100), (81, 200), (161, 300)]
        host.memory.return_value = (96, 65)
        host.foreign.return_value = False
        host.limits.return_value = SimpleNamespace(peak_job=4194304)
        child = Mock(_handle=23)
        child.poll.side_effect = [None, None, None, None, 7]
        child.returncode = 7
        child.wait.side_effect = guard.sp.TimeoutExpired("dummy", 6)
        with (patch.object(guard.sp, "Popen", return_value=child) as spawn,
              patch.object(guard.time, "monotonic", side_effect=[0, 6, 12, 72, 75]),
              patch.object(guard, "log")):
            self.assertEqual(guard.run(host, ["dummy", "path with spaces"], 1000, 14), 7)
        spawn.assert_called_once()
        self.assertEqual(spawn.call_args.args[0], ["dummy", "path with spaces"])
        self.assertEqual([x.args[0] for x in host.set_rate.call_args_list], [75, 1000])


if __name__ == "__main__":
    unittest.main()
