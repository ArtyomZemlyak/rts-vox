import unittest
from unittest.mock import Mock, call, patch

from train_walking_rl import episode
from walking_paired_recovery import PairedRecovery, orientations, seeded_course_plan, training_cases, verification_cases


class MirroredCoursesTests(unittest.TestCase):
    def test_unstreamed_training_reports_trial_progress_without_creating_a_tape(self):
        worker = Mock()
        start = dict(terminated=False, truncated=False, ticks=0, observation=[0, 0, 400])
        steps = [dict(ticks=tick, observation=[0, 0, 400 - tick], reward=0.1,
                      terminated=tick == 110, truncated=False, arrived=False)
                 for tick in (80, 100, 110)]
        worker.call.side_effect = [start, *steps]
        learner = Mock()
        learner.select.return_value = 0

        with patch("train_walking_rl.lab.emit") as emit:
            result = episode(worker, ("canyon", "spider", "-", 96), Mock(), learner=learner,
                             training=True, telemetry_step=3)

        self.assertEqual(worker.call.call_args_list, [call("RESET canyon spider - 96 0")] + [call("STEP 0")] * 3)
        self.assertEqual([update.args for update in emit.call_args_list], [("walking_trial",)] * 2)
        first, next_report = [update.kwargs for update in emit.call_args_list]
        self.assertEqual(first["ordinal"], 3)
        self.assertIn("Овраг", first["label"])
        self.assertEqual(first["walking_progress"], dict(elapsed=0, remaining=400))
        self.assertEqual(next_report["walking_progress"], dict(elapsed=100, remaining=300))
        self.assertEqual(next_report["reward"], 0.2)
        self.assertEqual(result["reward"], 0.3)

    def test_training_and_verification_keep_both_versions_on_the_same_side_of_the_split(self):
        fit = list(training_cases(17, 12))
        verification = verification_cases(24)
        paired_fit = list(orientations(fit, True))
        paired_check = list(orientations(verification, True))

        self.assertEqual(len(paired_fit), 24)
        self.assertEqual(paired_fit[::2], [(case, False) for case in fit])
        self.assertEqual(paired_fit[1::2], [(case, True) for case in fit])
        self.assertEqual(list(orientations(verification, False)), [(case, False) for case in verification])
        self.assertEqual({case[0] for case, mirror in paired_check if mirror}, {"water", "forest", "hills"})
        self.assertTrue({case[0] for case in fit}.isdisjoint(case[0] for case in verification))

    def test_reflected_episode_gives_the_model_the_actual_lost_leg_and_goal_offset(self):
        worker = Mock()
        start = dict(terminated=False, truncated=False, ticks=0, lost_leg=6)
        finish = dict(terminated=True, truncated=False, ticks=12, reward=2., arrived=True, goal=[480, 560])
        worker.call.side_effect = [start, finish]
        learner = Mock(spec=PairedRecovery)
        learner.select.return_value = 7

        result = episode(worker, ("canyon", "spider", 7, -96), Mock(), learner=learner, mirrored=True)

        self.assertEqual(worker.call.call_args_list, [call("RESET canyon spider 7 -96 0 mirror"), call("STEP 7")])
        learner.begin.assert_called_once_with(worker, ("canyon", "spider", 6, 96), False,
                                             mirrored=True, course_seed=None)
        self.assertEqual(result["physical_case"], ("canyon", "spider", 6, 96))
        self.assertEqual(result["goal"], [480, 560])

    def test_seeded_check_maps_are_reserved_independently_of_the_fit_budget(self):
        surfaces = ("forest", "hills", "forest-hills", "stairs", "boulders", "canyon", "split-stair", "side-slope")
        seed = (1 << 64) - 1
        fit, checks = seeded_course_plan(seed, 24, surfaces)
        self.assertEqual(len(fit), 24)
        self.assertEqual(len(checks), 64)
        self.assertEqual({case[0] for case, _, _ in checks}, set(surfaces))
        self.assertEqual(seeded_course_plan(seed, 0, surfaces), ([], checks))
        self.assertTrue({row[2] for row in fit}.isdisjoint(row[2] for row in checks))
        for rows in (fit, checks):
            self.assertEqual(len({row[2] for row in rows}), len(rows) // 2)
            for original, reflected in zip(rows[::2], rows[1::2]):
                self.assertEqual(reflected, (original[0], True, original[2]))
                self.assertFalse(original[1])

    def test_seeded_episode_requires_the_requested_geometry(self):
        worker = Mock()
        start = dict(terminated=False, truncated=False, course_seed=123)
        finish = dict(terminated=True, truncated=False, ticks=24, reward=2., arrived=True, goal=[480, 560])
        case = ("canyon", "spider", 7, -96)
        worker.call.side_effect = [start, finish, {**start, "course_seed": 456}]
        result = episode(worker, case, Mock(), course_seed=123)
        self.assertEqual(worker.call.call_args_list, [call("RESET_VARIANT 123 canyon spider 7 -96 0"), call("STEP 0")])
        self.assertEqual(result["course_seed"], 123)
        with self.assertRaises(RuntimeError):
            episode(worker, case, Mock(), course_seed=123)


if __name__ == "__main__":
    unittest.main()
