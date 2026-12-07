import unittest
from unittest.mock import Mock, call

from train_walking_rl import episode
from walking_paired_recovery import PairedRecovery, orientations, training_cases, verification_cases


class MirroredCoursesTests(unittest.TestCase):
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
        learner.begin.assert_called_once_with(worker, ("canyon", "spider", 6, 96), False, mirrored=True)
        self.assertEqual(result["physical_case"], ("canyon", "spider", 6, 96))
        self.assertEqual(result["goal"], [480, 560])


if __name__ == "__main__":
    unittest.main()
