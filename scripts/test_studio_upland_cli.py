"""Tiny, CPU-only Studio fixtures. No native tools, survey bake or catalogue scan."""
from base64 import b64decode
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import numpy as np

if __package__:
    from . import studio_world_cli as cli, studio_upland as bed
else:
    import studio_world_cli as cli
    import studio_upland as bed


def terrain():
    z, x = np.indices((43, 51))
    h = np.rint(385 + 197*np.exp(-((x-25)**2/260+(z-23)**2/113))
                + 39*np.sin(x/8)-45*np.abs(z-22)/28).astype(np.int32)
    m = np.full(h.shape, 6, np.uint8)
    m[5:7, 32:34] = 10
    nz, nx = h.shape
    fine = np.array([[0,0,0], [0,-2,0], [0,0,0]], np.int8)
    field = dict(size=[nx, nz], origin=[0,0], cell=16, packed=((h<<4)|m).astype(">u2").tobytes().hex(),
                 relief=[dict(origin=[320, 320], cell=8, size=[3,3], offsets=fine.tobytes().hex())])
    return dict(schema="range-land/1", field=field, size=[16*nx, 1024, 16*nz], level=272,
                blocks=[dict(min=[512,410,336], max=[534,412,360], material=11)],
                blockLimit=64, waterCells=1056, waterLimit=2048, shoulder=16,
                roads=[dict(points=[[64, 30], [115, 605]], width=24)],
                trees=[[280, 421, 230, 1]], scatteredForest=True,
                zones=[[[620,480], [700,560], [640,399,510], [670,400,515], 401]])


class StudioUplandTests(unittest.TestCase):
    def setUp(self):
        stub = patch.object(cli.maps.studio_parts, "catalog", return_value={})
        stub.start()
        self.addCleanup(stub.stop)
        self.layers = cli.maps.prepare(terrain(), b"base")

    def test_preview_and_physics_share_one_protected_field(self):
        p, _, h, m, mask = self.layers
        self.assertTrue(mask[14,17] and mask[18,5] and mask[32,41] and mask[21,32])
        before = h.copy()
        new = bed.layers_for(self.layers, selection=0)
        result = bed.prepare(p, h, m, mask, seed=0)
        self.assertGreater(result.stats["changed"], 100)
        self.assertLessEqual(result.stats["max_cut_dm"], 62)
        self.assertFalse(result.incision[mask | result.locked | (m == 10)].any())
        self.assertFalse(result.incision[[0,-1]].any())
        self.assertFalse(result.incision[:,[0,-1]].any())
        np.testing.assert_array_equal(before, h)
        np.testing.assert_array_equal(result.heights, new[2])
        patch_data, _, _ = cli.maps.compile_plan(cli.maps.wrap(new[0], []), *new)
        preview = np.frombuffer(b64decode(cli.packed(new)["samples"]), dtype=">u2")
        np.testing.assert_array_equal(preview >> 4, patch_data["heights"])
        np.testing.assert_array_equal(preview & 15, m.ravel())
        command = dict(kind="raise", points=[[400,360]], radius=48, strength=83,
                       delta=11, level=300, material=6)
        applied, _, _ = cli.maps.compile_plan(cli.maps.wrap(new[0], [command]), *new)
        self.assertNotEqual(applied["heights"], patch_data["heights"])
        direct, _, _ = bed.compile_plan(cli.maps.wrap(p, [command]), *self.layers, seed=0)
        self.assertEqual(applied, direct)
        self.assertNotIn("upland", p)

    def test_drainage_and_flat_plateaux(self):
        p, _, h, m, mask = self.layers
        fine = np.zeros_like(h)
        fine[20, 20] = -2
        result = bed.prepare(p, h, m, mask, seed=37)
        old, new = h+fine, result.heights+fine
        flow, _ = bed.drainage(old)
        cells = np.flatnonzero(flow)
        self.assertTrue(np.all(new.ravel()[cells] > new.ravel()[cells+flow.ravel()[cells]]))
        self.assertFalse(np.any(bed._gentle(old, 16) & ~bed._gentle(new, 16)))
        flat = np.full_like(h, 501)
        weathered = bed.weather(flat, m, 16, datum=272, seed=0, protected=mask)
        self.assertEqual(weathered.stats["changed"], 0)
        np.testing.assert_array_equal(weathered.heights, flat)

    def test_wrong_source_recipe_or_seed_never_accepts_old_plan(self):
        self.assertIs(bed.layers_for(self.layers), self.layers)
        p = bed.layers_for(self.layers, selection=4294967295)[0]
        profile = p["upland"]
        plan = cli.maps.wrap(p, [])
        for other in (None, 0, "off"):
            with self.assertRaises(ValueError):
                cli.maps.validate(plan, bed.layers_for(self.layers, selection=other)[0])
        for exc in (dict(seed=True), dict(seed=-1), dict(seed=4294967296),
                    dict(extra=True), dict(schema="studio-upland/2"), dict(grid="bad")):
            with self.assertRaises(ValueError):
                bed.signature(dict(profile, **exc))
        with self.assertRaisesRegex(ValueError, "grid changed"):
            bed.layers_for(self.layers, dict(profile, grid="0"*64))
        with self.assertRaisesRegex(ValueError, "model library"):
            bed.layers_for(self.layers, dict(profile, base="0"*64), selection="off")
        self.layers[0]["interpolated"] = False
        with self.assertRaisesRegex(ValueError, "continuous"):
            bed.layers_for(self.layers, selection=12)

    def test_rerelease_and_reset_use_original_grid(self):
        def run(checker, path, flag, *args):
            self.assertEqual(path.read_bytes(), b"base")
            if flag == "--describe-land":
                cli.write(args[0], cli.encoded(terrain()))
            elif flag == "--apply-land":
                args[1].write_bytes(args[0].read_bytes())
            else:
                self.fail(flag)

        def surface(scene, out, **kwargs):
            out.mkdir()
            files = {"manifest.json": "demo", "survey.bin": "demo"}
            cli.write(out/"build.json", cli.encoded(dict(inputs=dict(recipe="alpine_fields"), outputs=files)))
            for f in files:
                cli.write(out/f, "fixture")

        with TemporaryDirectory() as tmp, redirect_stdout(StringIO()), redirect_stderr(StringIO()), \
                patch.object(cli, "run", side_effect=run), \
                patch.object(cli, "check_scene", return_value="mock"), \
                patch.object(cli, "ground_paint", return_value=None), \
                patch.object(cli.world_build, "compile_map", side_effect=surface), \
                patch.object(cli.surveys, "seal_source"), \
                patch.object(cli, "validate_files", return_value={"survey_sha256":"mock", "layers":24}):
            root = Path(tmp)
            scene = root/"mountain.ron"
            scene.write_bytes(b"base")
            args = ["build", "--checker", str(scene), "--sampler", str(scene)]
            first, second, third = (root/x for x in ("first", "second", "third"))
            cli.main(args+["--scene", str(scene), "--out", str(first), "--upland", "42", "--mountains", "alpine"])
            archived = first/"scene.ron"
            original = cli.read_plan(first/"plan.json")
            self.assertNotEqual(original["source"], self.layers[0]["source"])
            cli.main(args+["--scene", str(archived), "--out", str(second)])
            self.assertEqual(cli.file_hashes(first), cli.file_hashes(second))
            self.assertEqual((first/"source/base.ron").read_bytes(), b"base")
            self.assertEqual(cli.source(archived, None)[1][0]["mountains"], "alpine")
            cli.main(args+["--scene", str(archived), "--out", str(third), "--no-upland"])
            self.assertFalse((third/"source/upland.json").exists())
            self.assertEqual(cli.read_plan(third/"plan.json")["source"], self.layers[0]["source"])
            self.assertEqual(cli.read_plan(third/"scene.ron")["heights"], self.layers[2].ravel().tolist())
            edited, reopened = root/"edited", root/"reopened"
            brush = dict(kind="raise", points=[[400,360]], radius=48, strength=83,
                         delta=11, level=300, material=6)
            override = root/"brush.json"
            cli.write(override, cli.encoded(dict(original, commands=[brush])))
            cli.main(args+[str(override), "--scene", str(archived), "--out", str(edited)])
            cli.main(args+["--scene", str(edited/"scene.ron"), "--out", str(reopened)])
            self.assertNotEqual((edited/"scene.ron").read_bytes(), archived.read_bytes())
            self.assertEqual(cli.file_hashes(edited), cli.file_hashes(reopened))
            with self.assertRaises(SystemExit):
                cli.main(args+[str(first/"plan.json"), "--scene", str(archived),
                               "--out", str(root/"bad"), "--upland", "3"])
            (first/"source/upland.json").write_bytes(b"{}")
            with self.assertRaisesRegex(ValueError, "files have changed"):
                cli.verify(first, None, None, replay=False)


if __name__ == "__main__":
    unittest.main()
