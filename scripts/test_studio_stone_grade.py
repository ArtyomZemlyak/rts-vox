"""Contact, grade and parity checks using the production placement catalogue."""
from copy import deepcopy
import json
import sys
import unittest

import numpy as np

if __package__:
    from . import studio_parts, studio_sites, studio_land
else:
    import studio_parts
    import studio_sites
    import studio_land


def case(models, key, yaw=0, scale=1, gradient=1, lock=False):
    p = dict(cols=48, rows=48, size=[416, 800, 416], origin=[11, 9],
             interpolated=True, relief=[], cell=8, models={key: models[key]}, blockBudget=128)
    h = np.full((48, 48), 80, np.int32)
    h += np.arange(48, dtype=np.int32)*gradient
    m = np.full(h.shape, 7, np.uint8)
    blocked = np.zeros_like(h, bool)
    blocked[23, 23] = lock
    commands = [dict(kind="paint"), dict(kind="place", x=200, z=200, model=key, yaw=yaw, scale=scale)]
    return h, m, blocked, p, commands


class StoneGrade(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.models = studio_parts.catalog()

    def test_natural_stacks_remain_connected_and_every_foot_touches(self):
        models = deepcopy(self.models)
        for key in ("studio_crag", "studio_crag_ore", "studio_erratic_split", "studio_bank",
                    "studio_bank_shingle", "studio_bank_basalt"):
            for yaw in range(4):
                for scale in (1, 2):
                    h, m, mask, p, commands = case(models, key, yaw, scale)
                    actual = studio_sites.apply(h, m, mask, p, commands)
                    original = studio_parts.stamp(models[key], 200, 200, 0, yaw, scale)
                    self.assertEqual(len(actual), len(original))
                    links = [set() for _ in actual]
                    anchors = set()
                    for i, (r, a) in enumerate(zip(actual, original)):
                        self.assertEqual((r[0], r[2]), (a[0], a[2]))
                        self.assertEqual((r[3], r[5:8], r[8]), (a[3], a[5:8], 1))
                        self.assertEqual(r[4]-r[1], a[4]-a[1])
                        if a[1] == 0:
                            floor = studio_land.ground_window(h, 8, r[0]-11, r[2]-9, r[3]-11, r[5]-9)
                            # No foot may float. Two feet under a shared blade
                            # need one grade, even on differently high ground.
                            self.assertLessEqual(r[1], int(floor.min()))
                            if r[1] == int(floor.min()):
                                anchors.add(i)
                    for i, a in enumerate(original):
                        for j, b in enumerate(original):
                            if a[4] == b[1] and a[0] < b[3] and b[0] < a[3] and a[2] < b[5] and b[2] < a[5]:
                                self.assertEqual(actual[i][4], actual[j][1])
                                links[i].add(j)
                                links[j].add(i)
                    # Every connected component must contain a foot exactly
                    # at grade, so indiscriminately sinking all feet also fails.
                    pending = list(anchors)
                    while pending:
                        for j in links[pending.pop()] - anchors:
                            anchors.add(j)
                            pending.append(j)
                    self.assertEqual(anchors, set(range(len(actual))), (key, yaw, scale))
        self.assertEqual(models, self.models)

    def test_flat_stamps_and_rigid_structures_unchanged(self):
        for key in ("studio_crag", "studio_bank", "field_wall", "field_hangar_low",
                    "studio_jetty", "studio_breakwater", "studio_cistern"):
            rows = studio_sites.apply(*case(self.models, key, gradient=0))
            self.assertEqual(rows, [a+[1] for a in studio_parts.stamp(self.models[key], 200, 200, 80)])
            if key not in ("studio_crag", "studio_bank"):
                with self.assertRaisesRegex(ValueError, "выровняйте"):
                    studio_sites.apply(*case(self.models, key))

    def test_too_deep_or_wet_still_rejected(self):
        for key in ("studio_crag", "studio_bank", "studio_erratic"):
            with self.assertRaisesRegex(ValueError, "№2.*выровняйте"):
                studio_sites.apply(*case(self.models, key, gradient=12))
            with self.assertRaisesRegex(ValueError, "№2.*защищ"):
                studio_sites.apply(*case(self.models, key, lock=True))

    def test_one_column_crater_must_not_leave_the_other_feet_in_air(self):
        h, m, mask, p, commands = case(self.models, "studio_crag", gradient=0)
        def dip(x, z):
            return -38 if x == 189 and z == 191 else 0
        with self.assertRaisesRegex(ValueError, "выровняйте"):
            studio_sites.apply(h, m, mask, p, commands, offset=dip)


def vectors():
    models = studio_parts.catalog()
    for key, yaw, scale, gradient, lock in [
        ("studio_crag", 0, 1, 1, False), ("studio_crag_ore", 1, 2, 1, False),
        ("studio_erratic_split", 3, 1, 1, False), ("studio_bank", 1, 1, 1, False),
        ("studio_bank_shingle", 2, 2, 1, False), ("studio_bank_basalt", 3, 1, 1, False),
        ("studio_crag", 0, 1, 12, False), ("studio_crag", 2, 1, 0, True),
        ("field_wall", 0, 1, 1, False), ("studio_jetty", 0, 1, 1, False),
    ]:
        h, m, mask, p, commands = case(models, key, yaw, scale, gradient, lock)
        try:
            expected = studio_sites.apply(h, m, mask, p, commands)
        except ValueError as error:
            expected = str(error)
        yield dict(name=key, commands=commands, project=p, base=h.ravel().tolist(),
                   locked=mask.astype(int).ravel().tolist(), expected=expected)


if __name__ == "__main__":
    if sys.argv[1:] == ["--vectors"]:
        for fixture in vectors():
            print(json.dumps(fixture, separators=(",", ":")))
    else:
        unittest.main()
