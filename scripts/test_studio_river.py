"""Small CPU checks of natural river edits, route windows and publication reuse."""
from contextlib import redirect_stderr, redirect_stdout
from copy import deepcopy
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import numpy as np

if __package__:
    from . import studio_river as river, studio_world_cli as cli
    from .test_studio_bank import setup
else:
    import studio_river as river
    import studio_world_cli as cli
    from test_studio_bank import setup


def options(**overrides):
    return SimpleNamespace(**dict(dict(river=None, radius=None, reseat=0, dry=[], ford=[],
                                       ford_x=[], max_blocks=None, max_water=None), **overrides))


def stroke(kind="river", **fields):
    cmd = dict(kind=kind, points=[[109, 220], [585, 220]], radius=32,
               strength=100, delta=3, material=0, level=78)
    return dict(cmd, **fields)


class River(unittest.TestCase):
    def setUp(self):
        self.p, self.h, self.m, self.mask = setup()
        self.layers = (self.p, [], self.h, self.m, self.mask)
        self.plan = cli.maps.wrap(self.p, [stroke("grass"), stroke()])

    def test_command_number_preserves_other_commands_and_source(self):
        old = deepcopy(self.plan)
        revised, _ = river.adapt(self.plan, self.layers, options(river=2))
        self.assertEqual(self.plan, old)
        old["commands"][1]["bank"] = "natural"
        self.assertEqual(revised, old)
        self.assertTrue((self.h == 80).all() and not self.mask.any())
        for bad in (options(river=1), options(river=0), options(reseat=-1), options(reseat=701),
                    options(radius=[201]), options(radius=[32]*17), options(max_water=-1)):
            with self.assertRaises(ValueError):
                river.adapt(self.plan, self.layers, bad)
        self.plan["commands"].append(stroke())
        with self.assertRaisesRegex(ValueError, "command number"):
            river.adapt(self.plan, self.layers, options())

    def test_radius_retries_preserve_protected_ground_and_command_order(self):
        # This sample is 96 dm from the line. The 200 dm brush reaches it
        # even at minimum width. The 32 dm brush leaves it untouched.
        self.mask[15, 30] = True
        with self.assertRaisesRegex(ValueError, "protected"):
            river.adapt(self.plan, self.layers, options(radius=[200]))
        revised, _ = river.adapt(self.plan, self.layers, options(radius=[200, 32, 40]))
        self.assertEqual(revised["commands"][1]["radius"], 32)
        self.assertFalse("bank" in self.plan["commands"][1])
        self.assertEqual(int(self.mask.sum()), 1)

    def test_budgets_include_base_and_match_normal_build(self):
        self.layers[1].append([1, 70, 2, 4, 74, 6, 11, None, -1])
        revised, _ = river.adapt(self.plan, self.layers, options())
        _, rows, _ = cli.maps.compile_plan(revised, *self.layers)
        total = river._bill(rows)
        self.assertEqual(total-river._bill(rows[1:]), 48)
        self.assertEqual(revised, river.adapt(self.plan, self.layers, options(
            max_water=total, max_blocks=len(rows)))[0])
        for opt in (options(max_water=total-1), options(max_blocks=len(rows)-1)):
            with self.assertRaisesRegex(ValueError, "Outside reserve"):
                river.adapt(self.plan, self.layers, opt)

    def test_offsets_are_bounded_even_below_grid_spacing(self):
        for d in (0, 1, 3, 9, 48, 700):
            moves = river._shifts(d)
            self.assertEqual((0, 0), moves[0])
            self.assertIn((-d, 0), moves)
            self.assertLessEqual(len(moves), 361)
            self.assertEqual(len(moves), len(set(moves)))
            norms = [a*a+b*b for a, b in moves]
            self.assertEqual(norms, sorted(norms))
            self.assertLessEqual(max(norms), d*d)

    def test_reseat_honours_prior_forest_and_free_corridor(self):
        self.p["models"] = {"tree": dict(family="tree", size=[2, 8, 2],
                                        items=[[0, 0, 0, 2, 8, 2, 5, None]])}
        grove = stroke("forest", points=[[120, 80]], radius=1, model="tree")
        item = dict(kind="place", model="tree", yaw=2, scale=1, x=120, z=80)
        other = dict(item, x=300, z=80)
        plan = cli.maps.wrap(self.p, [grove, item, stroke(), other])
        with self.assertRaises(ValueError):
            river.adapt(plan, self.layers, options())
        opt = options(reseat=8, dry=[[298, 78, 302, 82]])
        revised, _ = river.adapt(plan, self.layers, opt)
        cmds = revised["commands"]
        self.assertEqual(cmds[0], grove)
        for i in (1, 3):
            a, b = plan["commands"][i], cmds[i]
            self.assertNotEqual(a, b)
            self.assertEqual(a, dict(b, x=a["x"], z=a["z"]))
            self.assertLessEqual((b["x"]-a["x"])**2+(b["z"]-a["z"])**2, 8**2)
        self.assertEqual(revised, river.adapt(plan, self.layers, opt)[0])
        cli.maps.compile_plan(revised, *self.layers)

    def test_routes_measure_real_water_in_both_directions_on_shifted_grid(self):
        p, h, *_ = setup(origin=(23, 51))
        x, z, u, w = 51, 100, 59, 104
        box = [x, 79, z, u, 82, w, 11, None, -1]
        along_z = [("ford", (x, 96, u, 108))]
        along_x = [("ford_x", (48, z, 64, w))]
        for checks in (along_z, along_x):
            self.assertEqual(river._clearance(p, h, [box], checks), [(2, 2)])
        self.assertEqual(river._clearance(p, h, [box], [("dry", (u, z, u+1, w))]), [])
        for field, value in ((0, x+1), (1, 81), (4, 83), (5, 108), (6, 6)):
            invalid = box.copy()
            invalid[field] = value
            with self.assertRaises(ValueError):
                river._clearance(p, h, [invalid], along_z)
        with self.assertRaisesRegex(ValueError, "Disconnected"):
            river._clearance(p, h, [[x, 80, z, 55, 81, z+1, 11],
                                    [55, 80, w-1, u, 81, w, 11]], along_z)
        for opt in (options(dry=[[22, 70, 28, 80]]), options(ford=[[30, 71, 30, 75]]),
                    options(ford=[[30, 71, 40, 75]], dry=[[31, 70, 36, 72]]),
                    options(dry=[[30, 71, 31, 72]]*33)):
            with self.assertRaises(ValueError):
                river._routes(p, opt)

    def test_ford_requires_one_channel_not_separate_overlaps_between_neighbours(self):
        # Adjacent lane pairs each share water, but the two middle cells
        # are separated by dry ground. Check both traversal axes.
        for mode in ("ford", "ford_x"):
            def seed(x, z, u, w):
                if mode == "ford_x":
                    x, z, u, w = z, x, w, u
                return [x, 80, z, u, 81, w, 11]

            route = [(mode, (50, 50, 57, 57))]
            pools = [seed(50, 51, 54, 52), seed(53, 55, 57, 56)]
            with self.assertRaisesRegex(ValueError, "Disconnected"):
                river._clearance(self.p, self.h, pools, route)
            # A channel around a dry island. No straight row reaches both
            # edges. A small independent pool at the lower left is harmless.
            joined = [seed(50, 51, 55, 52), seed(52, 55, 57, 56),
                      seed(52, 52, 53, 55), seed(54, 52, 55, 55),
                      seed(50, 55, 51, 56)]
            self.assertEqual(river._clearance(self.p, self.h, joined, route), [(1, 1)])

    def test_wet_neighbours_must_share_a_vertical_face(self):
        bed = np.array([[80, 81, 81]], dtype=np.int32)
        self.assertFalse(river._spans(np.array([[1, 1, 1]]), bed))
        self.assertTrue(river._spans(np.array([[2, 1, 1]]), bed))

    def test_signed_relief_and_tree_block_dry_window(self):
        p, h, *_ = setup(origin=(23, 51))
        window = [23, 51, 33, 61]
        a = np.zeros((3, 3), np.int8)
        a[1, 1] = -2
        p["relief"] = [dict(size=[3, 3], origin=p["origin"], cell=4, offsets=a.tobytes().hex())]
        with self.assertRaisesRegex(ValueError, "not level"):
            river._clearance(p, h, [], [("dry", tuple(window))])
        p["trees"] = [[30, 79, 59, 0]]
        with self.assertRaisesRegex(ValueError, "tree"):
            river._routes(p, options(dry=[window]))

    def test_cli_reopens_package_and_refuses_overwrites(self):
        with TemporaryDirectory() as tmp, redirect_stdout(StringIO()), redirect_stderr(StringIO()):
            root = Path(tmp)
            folder = root / "release"
            folder.mkdir()
            scene = folder / "scene.ron"
            scene.write_bytes(b"published")
            packed = ((self.h << 4) | self.m).astype(">u2").tobytes().hex()
            field = dict(size=[88, 56], origin=[0, 0], cell=8, packed=packed)
            data = dict(schema="range-land/1", size=self.p["size"], level=80, field=field,
                        blocks=[], waterCells=0, waterLimit=700000, blockLimit=1024)

            def describe(_checker, path, flag, output):
                self.assertEqual(flag, "--describe-land")
                self.assertEqual(path.read_bytes(), b"original")
                cli.write(output, cli.encoded(data))

            with patch.object(cli, "run", side_effect=describe), \
                    patch.object(cli, "validate_files", return_value={"survey_sha256": "ok"}), \
                    patch.object(cli.maps.studio_parts, "catalog", return_value={}):
                cli.save_source(folder, b"original", [])
                p = cli.maps.prepare(data, b"original", folder / "source/kit.json")[0]
                initial = cli.maps.wrap(p, self.plan["commands"])
                cli.write(folder / "plan.json", cli.encoded(initial))
                record = dict(schema="studio-export/1", source=p["source"], commands=2, survey="ok",
                              files=cli.file_hashes(folder), editing="studio-source/1")
                cli.write(folder / "world.json", cli.encoded(record))
                args = ["river", "--checker", str(scene), "--scene", str(scene)]
                out = root / "new.json"
                cli.main(args+["--out", str(out)])
                result = cli.read_plan(out)
                self.assertEqual(result["source"], p["source"])
                self.assertEqual(result["commands"][0], initial["commands"][0])
                self.assertEqual(result["commands"][1]["bank"], "natural")
                # An explicit plan replaces the complete history once.
                override = root / "override.json"
                alternate = root / "second.json"
                cli.write(override, cli.encoded(cli.maps.wrap(p, [stroke()])))
                cli.main(args+["--plan", str(override), "--out", str(alternate)])
                self.assertEqual(cli.read_plan(alternate)["commands"], result["commands"][1:])
                before = out.read_bytes()
                for suffix in (["--out", str(out)], ["--out", str(folder / "child/new.json")],
                               ["--max-water", "0", "--out", str(root / "rejected.json")]):
                    with self.assertRaises(SystemExit):
                        cli.main(args+suffix)
                self.assertEqual(out.read_bytes(), before)
                self.assertFalse((folder / "child").exists())
                self.assertFalse((root / "rejected.json").exists())
                self.assertEqual(cli.file_hashes(folder), record["files"])


if __name__ == "__main__":
    unittest.main()
