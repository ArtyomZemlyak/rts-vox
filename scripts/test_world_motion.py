"""Known synthetic translations for the measurement code only."""
import unittest
import numpy as np
if __package__:
    from . import world_motion as wm
else:
    import world_motion as wm


class MotionTest(unittest.TestCase):
    def test_grid_localises_the_bad_tile_for_odd_sizes_and_correct_period(self):
        image = np.full((62, 131), 53, dtype=np.float32)
        image[30:60:2, 60:90:2] += 27
        stats = wm.phase_bias(image, 2, tile=30)
        self.assertAlmostEqual(stats["peak_span"], 27)
        self.assertEqual(stats["peak_xy"], [60, 30])
        self.assertLess(stats["mean_span"], stats["peak_span"])
        self.assertEqual(wm.phase_bias(image, 3, tile=30)["peak_span"], 0)

    def test_uniform_small_frames_and_invalid_sampling(self):
        self.assertEqual(wm.sampling_grid(np.ones((5, 6)))["3"], dict(mean_span=0., tile_px=192))
        for bad, period, tile in [(np.ones((2, 2)), 3, 6), (np.ones((7, 7)), 2, 3),
                                  (np.ones((8, 8, 3)), 2, 4), (np.ones((3, 5)), 1, 4)]:
            with self.assertRaises(ValueError):
                wm.phase_bias(bad, period, tile)

    def test_reference_separates_noise_from_detail_and_requires_matched_sizes(self):
        actual = np.indices((24,32)).sum(axis=0).astype(np.float32) % 2 * 64 + 64
        hi = np.repeat(np.repeat(actual, 2, axis=0), 2, axis=1)
        match = wm.fidelity(actual, hi)
        self.assertEqual(match["luma_error"], 0)
        self.assertEqual(match["detail_error"], 0)
        self.assertEqual(match["detail_ratio"], 1)
        self.assertEqual(match["detail_cosine"], 1)
        self.assertEqual(wm.fidelity(192-actual, hi)["detail_cosine"], -1)
        self.assertEqual(wm.fidelity(actual*.5, hi)["detail_ratio"], .5)
        self.assertIsNone(wm.fidelity(actual*0, hi)["detail_cosine"])
        with self.assertRaises(ValueError):
            wm.fidelity(actual, hi[1:])

    def test_slide_preserves_aim_and_uses_physical_pixels(self):
        track = wm.track((0,10,0,0,0,4,50,45), 100, 5, .25)
        self.assertEqual(track["f004"], (-.5,10,0,-.5,0,4,50,45))
        with self.assertRaises(ValueError):
            wm.track((0,10,0,0,0,0,50,45), 100, 5, .25)

    def test_constant_speed_gradient_has_no_temporal_or_alignment_error(self):
        img = np.tile(np.arange(128,dtype=np.float32), (31,1))
        m = wm.metrics([img + i*.25 for i in range(17)], .25, True)
        self.assertEqual(m["temporal_error"], 0)
        self.assertEqual(m["aligned_error"], 0)
        with self.assertRaises(ValueError):
            wm.metrics([img.copy() for i in range(17)], .25, True)
        with self.assertRaises(ValueError):
            wm.metrics([img - i*.25 for i in range(17)], .25, True)

    def test_alternating_flicker_is_separate_from_spatial_detail(self):
        grid = np.tile([105.,135.], (24,64))
        static = wm.metrics([grid]*9,.5,False)
        pulse = wm.metrics([grid + (i%2)*18 for i in range(9)],.5,False)
        self.assertEqual(static["temporal_error"], 0)
        self.assertEqual(static["horizontal_detail"], 30)
        self.assertEqual(pulse["horizontal_detail"], static["horizontal_detail"])
        self.assertEqual(pulse["temporal_error"], 18)
        self.assertEqual(pulse["fraction_above_12"], 1)
        self.assertIsNone(pulse["aligned_error"])

    def test_motion_and_stopping_have_distinct_phases(self):
        for hold in (0, 1, 12):
            route, moving, stopped = wm.sweep(wm.PLAY_VIEWS["playhome"][1], 720, 16, .5, hold)
            self.assertEqual(list(route), moving + stopped[1:])
            self.assertEqual((len(moving), len(stopped)), (16, hold+1))
            self.assertEqual(stopped[0], moving[-1])
            self.assertEqual(len(set(route[k] for k in stopped)), 1)
            self.assertNotEqual(route[moving[-2]], route[stopped[0]])

    def test_stop_separates_coherent_pulses_from_local_grain(self):
        floor = np.full((33, 35), 48., dtype="f")
        checker = floor + 8. * (2 * (np.indices(floor.shape).sum(0) % 2) - 1)
        s = wm.stopped_metrics([floor, checker, checker, checker+2])
        self.assertEqual(s["pairs"], 3)
        self.assertEqual(s["first"], dict(mean=8., p95=8., fraction_ge8=1., area4=0., area16=0.))
        self.assertEqual(s["median"]["mean"], 2.)
        self.assertEqual(s["worst"]["area16"], 2.)
        for invalid in ([floor], [floor[:15], floor[:15]], [floor, floor[:-1]], [floor, floor*np.nan]):
            with self.assertRaises(ValueError):
                wm.stopped_metrics(invalid)
