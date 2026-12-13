import copy
import json
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch

studio = runpy.run_path(str(Path(__file__).with_name("asset-studio.py")))
cloud, grid, normals = (studio[key] for key in ("cloud", "grid", "normals"))


class NormalTests(unittest.TestCase):
    def test_reverse_panels_flip_coordinates_and_gradient(self):
        size = (10, 8, 6)
        frames = list(grid.frames(size))
        base = [[[8]*w for _ in range(h)] for _, _, _, _, w, h in frames[:3]]
        shell = grid.project_shell(size, base)

        def source(path, width, height, *, native_size):
            pixels = [grid.KEY]*(width*height)
            for _, pitch, x, y, w, h in frames:
                for v in range(h*pitch):
                    for u in range(w*pitch):
                        pixels[(y+v)*width+x+u] = mark if u < pitch and v < pitch else fill
            return pixels

        with tempfile.TemporaryDirectory() as d:
            path = Path(d)/"normal.png"
            path.write_bytes(grid.guide(size, base))
            mark, fill = (218, 128, 218), (128, 128, 255)
            maps, scores = normals.read_normals(path, size, source, shell)
            self.assertTrue(all(x == y for x, y in scores))
            self.assertEqual(maps[0][0, 0], (1, 0))
            self.assertEqual(maps[3][5, 0], (-1, 0))
            self.assertEqual(maps[4][9, 0], (-1, 0))
            mark = (128, 218, 218)
            maps, _ = normals.read_normals(path, size, source, shell)
            self.assertEqual(maps[5][0, 5], (0, 1))
            fill = (255, 255, 255)
            with self.assertRaisesRegex(ValueError, "camera-space"):
                normals.read_normals(path, size, source, shell)
            fill = grid.KEY
            with self.assertRaisesRegex(ValueError, "overlaps"):
                normals.read_normals(path, size, source, shell)

    def test_ramps_need_width_and_length_and_stop_at_steps(self):
        vectors = {(x, y): (0.8, 0) for x in range(6) for y in (1, 2)}
        vectors[3, 4] = (1, 0)
        shell = [[[8]*6 for _ in range(5)] for _ in range(6)]
        depth = [[[1]*6 for _ in range(5)] for _ in range(6)]
        depth[0][1][2] = 4
        shell[0][2][2] = 6
        changed = normals.bevels(depth, shell, [vectors]*6, skip=(1, 4))
        self.assertEqual(depth[0][1], [1, 2, 4, 1, 2, 3])
        self.assertEqual(depth[0][2], [1, 2, 1, 1, 2, 3])
        self.assertEqual(depth[0][4][3], 1)
        self.assertTrue(all(not changed[i] for i in (1, 4, 5)))

    def test_original_recess_has_priority_and_deck_trim_stays(self):
        raster = studio["raster"]
        solid = {(x, y, z) for x in range(9) for y in range(9) for z in range(9)}
        edges = {}
        surface = raster.surface_map(solid, 9, 6, edges)
        depth = [[[1]*9 for _ in range(9)] for _ in range(6)]
        depth[0][2][4] = 4
        ramps = [set() for _ in range(6)]
        ramps[2] = {(5, 4), (3, 5), (1, 1), (2, 1), (3, 1), (6, 6)}
        for x, z in ramps[2]:
            depth[2][z][x] = 3
        offsets = []
        raster.carve_depth(solid, surface, edges, {}, depth, offsets, set(), ramps=ramps,
                           decks=[((3, 3, 5), (4, 7, 6), None)])
        self.assertEqual(offsets[0][2*9+4], 3)
        self.assertEqual(offsets[2][4*9+5], 0)
        self.assertEqual(offsets[2][5*9+3], 0)
        self.assertEqual(offsets[2][1*9+1], 2)
        self.assertEqual(offsets[2][6*9+6], 0)


class CloudTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        self.recipe, self.job, self.out = root/"a.json", root/"job", root/"variant"
        self.spec = {"assets": [{"id": "test", "size": [6]*3, "raster": {
            "grid": "art.png", "interior": {"grid": "floor.png"}}}]}
        self.recipe.write_text(json.dumps(self.spec), encoding="utf-8")
        for name in ("art.png", "floor.png", "result.png"):
            (root/name).write_bytes(grid.guide((len(name), 6, 6)))
        self.result = root/"result.png"
        cloud.prepare(self.recipe, self.spec, "test", "normal", "antigravity", None, self.job)

    def accept(self, build):
        cloud.accept(self.recipe, copy.deepcopy(self.spec), self.job, self.result, self.out, build)

    def test_request_contains_only_needed_references_and_saved_copy_is_portable(self):
        self.assertEqual(set(p.name for p in self.job.iterdir()),
                         {"colour.png", "prompt.txt", "job.json", "antigravity.txt"})

        def build(scene, folder):
            self.assertTrue(all(p.is_file() for _, _, p in cloud.sources(folder/"recipe.json", scene)))
            self.assertEqual(scene["assets"][0]["raster"]["normal"], "normal.png")

        self.accept(build)
        self.assertTrue((self.out/"provenance.json").is_file())
        self.assertEqual(json.loads(self.recipe.read_text()), self.spec)
        with self.assertRaisesRegex(ValueError, "new directory"):
            self.accept(build)

    def test_cli_makes_one_attempt_and_keeps_failed_job(self):
        with patch.object(cloud.subprocess, "run") as run:
            run.return_value.returncode = 1
            with self.assertRaisesRegex(ValueError, "no retry"):
                cloud.run_antigravity(self.job, "agy")
            run.assert_called_once()
            args = run.call_args.args[0]
            self.assertEqual(args[:2], ["agy", "--print"])
            self.assertNotIn("--dangerously-skip-permissions", args)
            self.assertEqual(run.call_args.kwargs["cwd"], self.job)
            self.assertTrue((self.job/"colour.png").is_file())

    def test_failures_do_not_publish(self):
        def fail(*args):
            raise ValueError("checker failed")

        with self.assertRaisesRegex(ValueError, "checker failed"):
            self.accept(fail)
        self.assertFalse(self.out.exists())
        self.result.write_bytes((self.job/"colour.png").read_bytes())
        with self.assertRaisesRegex(ValueError, "unchanged"):
            self.accept(fail)
        (self.recipe.parent/"floor.png").write_bytes(b"edited")
        with self.assertRaisesRegex(ValueError, "sources changed"):
            self.accept(fail)
        self.assertFalse(self.out.exists())

    def test_reject_outside_path(self):
        self.spec["assets"][0]["raster"]["grid"] = "../outside.png"
        with self.assertRaisesRegex(ValueError, "relative raster"):
            list(cloud.sources(self.recipe, self.spec))
