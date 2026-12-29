"""Run as unittest, or send --vectors on stdout to studio_world/sites.test.cjs."""
import json
import sys
import unittest

import numpy as np

if __package__:
    from . import studio_parts, studio_sites
    from .test_studio_land_overlap import residual
else:
    import studio_parts
    import studio_sites
    from test_studio_land_overlap import residual


def place(key, x=300, z=310, yaw=0, scale=1):
    return dict(kind="place", model=key, x=x, z=z, yaw=yaw, scale=scale)


def forest(strength):
    return dict(kind="forest", model="field_pine_47", points=[[86, 106], [275, 185], [441, 125]],
                radius=65, strength=strength, material=10, level=88, delta=5)


def layers(models):
    project = dict(models=models, size=[619, 400, 663], origin=[13, 19], cell=16,
                   cols=37, rows=40, interpolated=True, relief=[], blockBudget=480)
    h = np.full((40, 37), 96, np.int32)
    return h, np.full_like(h, 7, dtype=np.uint8), np.zeros_like(h, dtype=bool), project


class Sites(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.models = studio_parts.catalog()

    def test_grade_cuts_and_rotated_owners_in_world_space(self):
        layers_ = layers(self.models)
        for key in ("field_hangar_high", "field_firing_pad", "studio_crag_ore", "field_pine_47"):
            for yaw in range(4):
                scale = 1 if key == "field_hangar_high" else 2
                rows = studio_sites.apply(*layers_, [dict(kind="paint"), place(key, yaw=yaw, scale=scale)])
                expected = studio_parts.stamp(self.models[key], 300, 310, 96, yaw, scale)
                self.assertEqual(rows, [r+[1] for r in expected])
        self.assertTrue(any(r[6] == 0 for r in self.models["field_hangar_high"]["items"]))

    def test_protection_slope_bounds_and_overlap(self):
        h, m, lock, p = layers(self.models)
        wall = place("field_wall")
        run = lambda *cmds: studio_sites.apply(h, m, lock, p, list(cmds))
        run(wall, place("field_wall", x=372))
        for cmd in [place("field_wall", x=371), place("field_wall", x=15),
                    place("field_watchtower", x=480, scale=2), forest(0),
                    dict(forest(50), model="field_wall")]:
            with self.assertRaisesRegex(ValueError, "№2"):
                run(wall, cmd)
        lock[18, 17] = True
        with self.assertRaisesRegex(ValueError, "защищ"):
            run(wall)
        lock.fill(False)
        h[:, 18:] += 9
        with self.assertRaisesRegex(ValueError, "выровняйте"):
            run(wall)
        p["blockBudget"] = 1
        with self.assertRaisesRegex(ValueError, "блоков"):
            run(place("field_wall", x=100))

    def test_full_tree_groups_stable_through_protected_gap(self):
        h, m, lock, p = layers(self.models)
        lock[:, 12:14] = True
        def run(cmd):
            return studio_sites.apply(h, m, lock, p, [cmd])
        dense = run(forest(100))
        self.assertEqual(dense, run(forest(100)))
        self.assertEqual(dense, run(dict(forest(100), points=forest(100)["points"][::-1])))
        self.assertGreater(len(dense), len(run(forest(10))))
        self.assertEqual(len(dense) % 4, 0)
        for k in range(0, len(dense), 4):
            group = dense[k:k+4]
            self.assertEqual(group[0][1], 96)
            self.assertTrue(all(a[7] == "pine" and (a[3] <= 205 or a[0] >= 237) for a in group))
            self.assertTrue(all(a[4] == b[1] for a, b in zip(group, group[1:])))
        p["blockBudget"] = len(dense)-1
        with self.assertRaisesRegex(ValueError, "№1.*блоков"):
            run(forest(100))


def vectors():
    catalog = studio_parts.catalog()
    cases = [
        ("recessed", [place("field_hangar_low", yaw=3)]),
        ("rotated", [dict(kind="smooth"), place("studio_crag_ore", yaw=1, scale=3)]),
        ("protected", [forest(70), place("field_wall", z=450, yaw=2)]),
        ("signed", [place("field_pine_47", x=300, z=310)]),
        ("coarse", [place("field_pine_47", x=296, z=304)]),
        ("slope", [dict(kind="raise"), place("field_wall")]),
        ("overlap", [place("field_wall"), place("field_watchtower")]),
        ("budget", [forest(100)]),
    ]
    for name, commands in cases:
        h, m, lock, p = layers({cmd["model"]: catalog[cmd["model"]] for cmd in commands if "model" in cmd})
        if name == "protected":
            lock[:, 12:14] = True
        if name == "signed":
            # A graded 2 dm recess exactly under the trunk, not at the nearest grid centre.
            nodes = np.zeros((9, 9), np.int8)
            nodes[2:7, 2:7] = -2
            p["relief"] = [dict(size=[9, 9], origin=[296, 306], cell=1, offsets=nodes.tobytes().hex())]
        if name in ("slope", "coarse"):
            h[:, 18:] += 10
            p["interpolated"] = name != "coarse"
        if name == "budget":
            p["blockBudget"] = 3
        source = residual(p["relief"])
        try:
            result = studio_sites.apply(h, m, lock, p, commands,
                                        offset=lambda x, z: source(x+p["origin"][0], z+p["origin"][1]))
        except ValueError as error:
            if name not in ("slope", "overlap", "budget"):
                raise
            result = str(error)
        else:
            assert name not in ("slope", "overlap", "budget")
            if name == "signed":
                assert result[0][1] == 94
        yield dict(name=name, project=p, commands=commands, base=h.ravel().tolist(),
                   locked=lock.ravel().astype(int).tolist(), expected=result)


if __name__ == "__main__":
    if sys.argv[1:] == ["--vectors"]:
        for fixture in vectors():
            print(json.dumps(fixture, separators=(",", ":")))
    else:
        unittest.main()
