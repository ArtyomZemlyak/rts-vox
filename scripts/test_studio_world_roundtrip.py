"""Small CPU checks. Native publish/reload is separate in check_studio_world_roundtrip.py."""
import json
import shutil
import subprocess
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from . import studio_world_cli as cli, studio_world_assets as assets
from .world_recipes import field_parts


class Roundtrip(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.base = self.root / "original.ron"
        self.base.write_bytes(b"original")
        self.folder = self.root / "package"
        self.folder.mkdir()
        self.scene = self.folder / "scene.ron"
        self.scene.write_bytes(b"already baked")
        self.recipe = self.root / "original-kit.json"
        rows = [[32, 80, 32, 36, 94, 36, 5, "pine", -1]]
        cli.write(self.recipe, cli.encoded(cli.maps.kit(rows, self.base.name)))

        def describe(_checker, path, flag, output):
            self.assertEqual(flag, "--describe-land")
            self.assertEqual(path.read_bytes(), b"original")
            field = dict(size=[32, 32], origin=[0, 0], cell=16,
                         heights=[80]*1024, materials=[0]*1024)
            data = dict(schema="range-land/1", size=[512, 512, 512], level=80,
                        field=field, blockLimit=1024, waterLimit=1024, waterCells=0,
                        blocks=[dict(min=rows[0][:3], max=rows[0][3:6], material=5)])
            if getattr(self, "can_spawn", False):
                data["canSpawn"] = True
            cli.write(output, cli.encoded(data))

        for hook in (
            patch.object(cli, "run", side_effect=describe),
            patch.object(cli, "validate_files", return_value={"survey_sha256": "example"}),
            patch.object(cli.maps.studio_parts, "catalog", side_effect=field_parts.catalog),
        ):
            hook.start()
            self.addCleanup(hook.stop)
        self.raw, self.layers = cli.source(self.base, None, self.recipe)
        self.plan = cli.maps.wrap(self.layers[0], [
            dict(kind="grass", points=[[120, 120]], radius=64, strength=66,
                 delta=7, level=80, material=0),
            dict(kind="place", model="field_pine_47", x=360, z=360, scale=1, yaw=0),
        ])

    def publish(self, legacy=False):
        if not legacy:
            cli.save_source(self.folder, self.raw, self.layers[1])
        cli.write(self.folder / "plan.json", cli.encoded(self.plan))
        record = dict(schema="studio-export/1", source=self.plan["source"],
                      commands=len(self.plan["commands"]), survey="example", files=cli.file_hashes(self.folder))
        if not legacy:
            record["editing"] = "studio-source/1"
        cli.write(self.folder / "world.json", cli.encoded(record))

    def test_reopen_preserves_source_owners_pine_and_both_paint_channels(self):
        self.publish()
        self.base.unlink()
        self.recipe.unlink()
        raw, layers = cli.source(self.scene, None)
        self.assertEqual(raw, self.raw)
        self.assertEqual(layers[1], self.layers[1])
        self.assertEqual(layers[0]["commands"], self.plan["commands"])
        args = SimpleNamespace(scene=self.scene, name=None, plan=None, focus=None, surfaces=None,
                               owners=None, base=None, out=self.root / "view.html", checker=None)
        with patch.object(assets, "bundle", return_value={}), patch.object(assets, "decorate"), \
             patch.object(cli, "document", side_effect=lambda p: p):
            project = cli.editor(args, layers)
        self.assertEqual(project["commands"], self.plan["commands"])
        self.assertEqual(len(project["blocks"]), 1)
        # Only the base is packed. Both editor and exporter replay the same commands.
        def painted(source, name):
            p, original = source[:2]
            plan = cli.maps.wrap(p, cli.identify(None, p))
            patch_, rows, grass = cli.maps.compile_plan(plan, *source)
            path = cli.ground_paint(dict(p, heights=patch_["heights"], originalCount=len(original)),
                                    rows, grass, self.root / name)
            self.assertEqual(len(rows), 5)
            return {f.name: f.read_bytes() for f in path.iterdir()}
        self.layers[0]["commands"] = self.plan["commands"]
        a = painted(self.layers, "before")
        self.assertEqual(set(a), {"grass.png", "forest_litter.png"})
        self.assertEqual(a, painted(layers, "after"))
        replacement = self.root / "empty.json"
        cli.write(replacement, cli.encoded(cli.maps.wrap(project, [])))
        self.assertEqual(cli.identify(replacement, project), [])

    def test_relief_context_reopens_without_joining_the_editable_source(self):
        self.plan["commands"][1].update(x=180,z=392)
        self.publish()
        calls = []
        def native(_checker, path, flag, output):
            self.assertEqual(path.read_bytes(), self.raw)
            calls.append(flag)
            if flag == "--preview-relief":
                raw = bytearray([80, 0, 7] * 1024)
                raw[3 * 537:3 * 538] = bytes([160, 0, 6])
                output.write_bytes(raw)
                return
            self.assertEqual(flag, "--describe-land")
            field = dict(size=[32, 32], origin=[0, 0], cell=16,
                         heights=[80]*1024, materials=[0]*1024)
            data = dict(schema="range-land/1", size=[512, 512, 512], level=80,
                        field=field, blockLimit=1024, waterLimit=1024, waterCells=0,
                        blocks=[dict(min=[32,80,32], max=[36,94,36], material=5)],
                        mounds=[dict(min=[336,80,192], max=[480,160,336])], reliefPitch=16)
            cli.write(output, cli.encoded(data))

        with patch.object(cli, "run", side_effect=native):
            _, original = cli.source(self.base, None, self.recipe, view=True)
            _, reopened = cli.source(self.scene, None, view=True)
            _, build = cli.source(self.scene, None)
        self.assertEqual(calls, ["--describe-land", "--preview-relief"] * 2 + ["--describe-land"])
        self.assertEqual(original[0]["reliefView"], reopened[0]["reliefView"])
        self.assertNotIn("reliefView", build[0])
        self.assertEqual(original[0]["source"], build[0]["source"])
        self.assertEqual(reopened[0]["commands"], self.plan["commands"])
        self.assertEqual(cli.maps.wrap(reopened[0], reopened[0]["commands"]), self.plan)
        before = cli.maps.compile_plan(self.plan, *build)
        after = cli.maps.compile_plan(self.plan, *reopened)
        self.assertEqual(before[:2], after[:2])
        self.assertEqual(before[2].tolist(), after[2].tolist())

    def test_context_missing_on_legacy_checker_and_unnecessary_on_blank_maps(self):
        data = dict(field=dict(size=[32,32], cell=16, origin=[0,0]), size=[512,512,512])
        self.assertIsNone(cli.relief_context(data, None, None, None))
        data["field"]["size"] = [16,16]
        self.assertEqual(cli.relief_context(data, None, None, None), {"missing":"checker"})
        data["reliefPitch"] = 16
        data["size"][0] = 519
        self.assertEqual(cli.relief_context(data, None, None, None), {"missing":"grid"})

    def test_alpine_exterior_reopens_independently_of_brush_history(self):
        surface = self.folder / "surface"
        surface.mkdir()
        cli.write(surface / "build.json", cli.encoded(dict(inputs=dict(recipe="alpine_fields"))))
        self.publish()
        _, layers = cli.source(self.scene,None)
        self.assertEqual(layers[0]["mountains"], "alpine")
        self.assertEqual(layers[0]["commands"], self.plan["commands"])
        self.assertEqual(layers[0]["source"], self.plan["source"])

    def test_editor_and_build_keep_skyline_outside_legacy_plans(self):
        shape = self.layers[0]["size"]
        self.layers[0].update(mountains="alpine", commands=self.plan["commands"])
        with patch.object(cli, "native"), patch.object(cli, "source", return_value=(self.raw, self.layers)), \
                patch.object(cli, "workshop_items", return_value=[]), \
                patch.object(cli, "workshop_examples", return_value={}), \
                patch.object(assets, "bundle", return_value={}), patch.object(assets, "decorate"), \
                patch.object(cli, "document", side_effect=cli.encoded):
            for size, override in ((512, None), (768, "landscape"), (2048, "alpine")):
                shape[2] = size
                page = self.root / f"editor-{size}.html"
                options = ["--mountains", override] if override else []
                cli.main(["editor", "--scene", str(self.base), "--out", str(page), *options])
                project = json.loads(page.read_bytes())
                self.assertEqual(project["hasHorizon"], size >= 768)
                self.assertEqual(project["mountains"], "alpine")
                self.assertEqual(project.get("mountainPreset"), override)
                self.assertEqual(cli.maps.wrap(project, project["commands"]), self.plan)
            with patch.object(cli, "build", return_value=dict(blocks=0, layers=24, state="ok")) as publish, \
                    patch.object(cli, "args_for", return_value=[]):
                for override in (None, "landscape", "alpine"):
                    options = ["--mountains", override] if override else []
                    cli.main(["build", "--scene", str(self.base), "--out", str(self.root / "out"), *options])
                    _, layers, plan, *_ = publish.call_args.args
                    self.assertEqual(layers[0]["mountains"], override or "alpine")
                    self.assertEqual(plan, self.plan)
            for action in ("editor", "build"):
                with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                    cli.main([action, "--scene", str(self.base), "--out", str(self.root / "unused"),
                              "--mountains", "mesa"])

    def test_optional_spawn_reopens_without_changing_source_or_history(self):
        self.publish()
        self.assertNotIn("--drive", cli.args_for(self.folder))
        spawn = self.folder / "source/spawn.json"
        cli.write(spawn, "[320,224]")
        manifest = self.folder / "world.json"
        data = json.loads(manifest.read_bytes())
        data["files"] = cli.file_hashes(self.folder)
        manifest.write_text(cli.encoded(data), encoding="utf8")
        with self.assertRaisesRegex(ValueError, "Rebuild asset-studio-check"):
            cli.source(self.scene, None)
        self.can_spawn = True
        _, layers = cli.source(self.scene, None)
        self.assertIs(layers[0]["canSpawn"], True)
        self.assertEqual(layers[0]["spawn"], [320, 224])
        self.assertEqual(layers[0]["source"], self.plan["source"])
        self.assertEqual(layers[0]["commands"], self.plan["commands"])
        self.assertIn("--drive", cli.args_for(self.folder))
        self.assertNotIn("--zone", cli.args_for(self.folder))
        spawn.write_text("[true,224]", encoding="utf8")
        with self.assertRaisesRegex(ValueError, "changed since"):
            cli.source(self.scene, None)
        with self.assertRaisesRegex(ValueError, "integer"):
            cli.read_spawn(self.folder)

    def test_legacy_recovery_requires_the_matching_base_and_owner_table(self):
        self.publish(legacy=True)
        with self.assertRaisesRegex(ValueError, "--base"):
            cli.source(self.scene, None)
        with patch.object(cli.maps, "PACKS", self.root / "empty"):
            with self.assertRaisesRegex(ValueError, "exact map"):
                cli.source(self.scene, None, base=self.base)
        _, layers = cli.source(self.scene, None, self.recipe, base=self.base)
        self.assertEqual(layers[0]["commands"], self.plan["commands"])

    def test_legacy_base_finds_the_original_world_kit_and_restores_owners(self):
        self.publish(legacy=True)
        original = self.root / "original"
        original.mkdir()
        scene = original / "scene.ron"
        scene.write_bytes(self.raw)
        kit = json.loads(self.recipe.read_bytes())
        kit["map"] = "scene.ron"
        cli.write(original / "world.json", cli.encoded(kit))
        _, direct = cli.source(scene, None)
        _, restored = cli.source(self.scene, None, base=scene)
        self.assertEqual(restored[0]["source"], self.plan["source"])
        self.assertEqual(direct[1], restored[1])
        self.assertEqual(restored[0]["commands"], self.plan["commands"])

    def test_replay_checks_zones_before_starting_the_simulation(self):
        self.publish()
        path = self.folder / "world.json"
        record = json.loads(path.read_bytes())
        record["state"] = "1234567890abcdef"
        for wrong in (0, True, "1", 1.0, 2, 17):
            path.write_text(cli.encoded(dict(record, zones=wrong)))
            with patch.object(cli, "run", return_value="1"), self.assertRaisesRegex(ValueError, "zone count"):
                cli.verify(self.folder, "checker", "sampler")
        path.write_text(cli.encoded(dict(record, zones=1)))
        with patch.object(cli, "run", side_effect=["1", "", "tick and restore " + record["state"]]):
            self.assertEqual(cli.verify(self.folder, "checker", "sampler")["zones"], 1)

    def test_legacy_zone_count_is_read_from_the_published_scene(self):
        self.publish(legacy=True)
        for count in ("0", "1", "7"):
            with patch.object(cli, "run", return_value=count) as run:
                args = cli.args_for(self.folder, "checker")
                run.assert_called_once_with("checker", self.scene, "--zone-count")
                self.assertEqual("--drive" in args, count != "0")
                self.assertEqual("--zone" in args, count != "0")
                self.assertEqual("--view" in args, count == "0")
        for bad in ("1.5", "-1", "17", ""):
            with patch.object(cli, "run", return_value=bad), self.assertRaises(ValueError):
                cli.args_for(self.folder, "checker")

    def test_broken_or_missing_source_never_turns_baked_blocks_into_the_new_base(self):
        self.publish()
        (self.folder / "source/base.ron").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "changed"):
            cli.source(self.scene, None)
        (self.folder / "world.json").unlink()
        with self.assertRaisesRegex(ValueError, "manifest"):
            cli.source(self.scene, None)

    def test_explicit_plan_is_full_and_checks_the_actual_editing_source(self):
        self.publish()
        _, layers = cli.source(self.scene, None)
        plan = json.loads((self.folder / "plan.json").read_bytes())
        plan["commands"].pop()
        revised = self.root / "edited.json"
        cli.write(revised, cli.encoded(plan))
        self.assertEqual(cli.identify(revised, layers[0]), plan["commands"])
        plan["source"] = "0" * 64
        revised.write_text(cli.encoded(plan), encoding="utf8")
        with self.assertRaisesRegex(ValueError, "exact map"):
            cli.identify(revised, layers[0])

    def test_full_history_reopens_in_order_without_reserving_a_slot_for_the_base(self):
        grass, pine = self.plan["commands"]
        self.plan["commands"] = [dict(grass, strength=i % 101) for i in range(511)] + [pine]
        self.publish()
        _, layers = cli.source(self.scene, None)
        project = layers[0]
        self.assertEqual(cli.maps.wrap(project, cli.identify(None, project)), self.plan)
        self.assertEqual(cli.identify(self.folder / "plan.json", project), self.plan["commands"])
        longer = dict(self.plan, commands=[*self.plan["commands"], grass])
        with self.assertRaisesRegex(ValueError, "512"):
            cli.maps.validate(longer, project)

    def test_catalogue_drift_does_not_silently_rebind_an_archived_placement(self):
        self.publish()
        changed = field_parts.catalog()
        del changed["field_pine_47"]
        with patch.object(cli.maps.studio_parts, "catalog", return_value=changed):
            with self.assertRaisesRegex(ValueError, "catalogue.*original"):
                cli.source(self.scene, None)

    def test_all_cli_outputs_reject_nested_writes_before_staging(self):
        self.publish()
        before = cli.file_hashes(self.folder)
        for action, filename in [("editor", "work.html"), ("build", "revision"), ("new", "new.ron")]:
            with self.subTest(action=action):
                path = self.folder / "source" / "scratch" / filename
                error = StringIO()
                with patch.object(cli, "native") as native, redirect_stderr(error):
                    with self.assertRaises(SystemExit):
                        cli.main([action, "--out", str(path)])
                    native.assert_not_called()
                self.assertIn("inside published map", error.getvalue())
                self.assertFalse(path.parent.exists())
                self.assertEqual(before, cli.file_hashes(self.folder))
                self.assertEqual(cli.output_path(self.root / filename), self.root.resolve() / filename)
        with self.assertRaisesRegex(ValueError, "inside published map"):
            cli.build(self.raw, self.layers, self.plan, self.folder / "revision", None, None)

    def test_legacy_output_guard_and_strict_input_listing(self):
        self.publish(legacy=True)
        with self.assertRaisesRegex(ValueError, "inside published map"):
            cli.output_path(self.folder / "extra.html")
        cli.write(self.folder / "extra.html", "unexpected")
        with self.assertRaisesRegex(ValueError, "changed"):
            cli.source(self.scene, None, self.recipe, base=self.base)


class LayoutTransfer(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.models = cli.maps.studio_parts.catalog()

    def setUp(self):
        # Local field origin differs from world zero. The turned gate has odd depth.
        self.data = dict(schema="range-land/1", size=[640, 512, 576], level=96, blocks=[],
                         blockLimit=1024, waterLimit=1024, waterCells=0,
                         field=dict(size=[32, 32], origin=[64, 32], cell=16,
                                    heights=[96]*1024, materials=[0]*1024))
        with patch.object(cli.maps.studio_parts, "catalog", return_value=self.models):
            self.layers = cli.maps.prepare(self.data, b"target")
        self.layout = dict(schema="studio-plan/1", placements=[
            dict(id="gate", at=[64, 64], yaw=1),
            dict(id="wall", variant="glass", yaw=1, at=[64, 128], repeat=[1, 2]),
        ])
        self.history = [dict(kind="place", model="studio_wall", x=420, z=420, yaw=0, scale=1)]
        self.layers[0]["commands"] = self.history

    def test_turned_gate_touches_repeated_walls_and_preserves_opening_and_history(self):
        plan, _ = cli.import_layout(self.layout, self.layers, self.history, [160, 128])
        self.assertEqual(len(self.history), 1)
        self.assertEqual(plan["source"], self.layers[0]["source"])
        self.assertEqual(plan["commands"][:1], self.history)
        self.assertEqual([(p["model"], p["x"], p["z"], p["yaw"]) for p in plan["commands"][1:]],
                         [("studio_gate", 166, 160, 1), ("studio_wall_glass", 165, 208, 1),
                          ("studio_wall_glass", 165, 240, 1)])
        _, rows, _ = cli.maps.compile_plan(plan, *self.layers)
        gate = [r for r in rows if r[8] == 1]
        self.assertEqual(max(r[5] for r in gate), min(r[2] for r in rows if r[8] == 2))
        self.assertTrue(any(r[7] == "arc_s_portal_q1" and r[1] == 124 for r in gate))
        self.assertFalse(any(r[1] < 124 and r[2] < 184 and r[5] > 136 for r in gate))

    def test_decline_partial_history_conflicts_and_lost_clearance(self):
        with self.assertRaisesRegex(ValueError, "history"):
            cli.import_layout(self.layout, self.layers, [], [160, 128])
        for at in ([48, 128], [420, 400]):
            with self.subTest(at=at), self.assertRaises(ValueError):
                cli.import_layout(self.layout, self.layers, self.history, at)
        # A one-dm bump under the opening, away from the pylons.
        self.layers[2][(160-32)//16, (160-64)//16] += 1
        with self.assertRaisesRegex(ValueError, "Uneven footprint"):
            cli.import_layout(self.layout, self.layers, self.history, [160, 128])

    def test_same_layout_another_target_and_reject_independent_vertical_shift(self):
        a, _ = cli.import_layout(self.layout, self.layers, self.history, [160, 128])
        self.data["field"]["heights"] = [112]*1024
        with patch.object(cli.maps.studio_parts, "catalog", return_value=self.models):
            other = cli.maps.prepare(self.data, b"second")
        b, _ = cli.import_layout(self.layout, other, [], [256, 160])
        self.assertNotEqual(a["source"], b["source"])
        with self.assertRaises(ValueError):
            cli.maps.validate(a, other[0])
        self.assertEqual(b["commands"], [dict(c, x=c["x"]+96, z=c["z"]+32)
                                         for c in a["commands"][1:]])
        other[2][(224-32)//16:, :] += 1  # raise both walls after the gate
        with self.assertRaisesRegex(ValueError, "relative height"):
            cli.import_layout(self.layout, other, [], [256, 160])

    def test_mixed_scene_requires_explicit_omission_and_lists_instances(self):
        self.layout["placements"].append(dict(id="ranger", at=[240, 256], variant="energy"))
        with self.assertRaisesRegex(ValueError, "--objects-only"):
            cli.import_layout(self.layout, self.layers, self.history, [160, 128])
        plan, note = cli.import_layout(self.layout, self.layers, self.history, [160, 128],
                                       objects_only=True)
        self.assertIn("ranger-04", note)
        self.assertEqual(len(plan["commands"]), 4)

    def test_offline_workshop_examples_are_complete_or_unavailable(self):
        lib = cli.studio_library
        items = [dict(id=k) for k in lib.MODELS]
        examples = cli.workshop_examples(items)
        self.assertEqual(list(examples), ["harbor", "depot", "outpost", "fleet", "quay"])
        for key, example in examples.items():
            self.assertEqual(json.loads(example["raw"]), lib.example_plan(key))
            self.assertEqual(example["title"], lib.LAYOUT_EXAMPLES[key])
        without_stock = [card for card in items if card["id"] != "nimbus"]
        errors = StringIO()
        with redirect_stderr(errors):
            reduced = cli.workshop_examples(without_stock)
            with TemporaryDirectory() as folder, patch.object(lib, "EXAMPLES", Path(folder)):
                self.assertEqual(cli.workshop_examples(items), {})
        self.assertNotIn("fleet", reduced)
        self.assertEqual(reduced["depot"], examples["depot"])
        self.assertIn("fleet", errors.getvalue())

    @unittest.skipUnless(shutil.which("node"), "Node.js is needed for browser transfer parity")
    def test_browser_import_matches_cli_commands_and_every_physical_row(self):
        self.layers[0].update(commands=[], interpolated=True)
        project = dict(self.layers[0], **cli.packed(self.layers), workshop=cli.workshop_items())
        project["layoutExamples"] = cli.workshop_examples(project["workshop"])
        scatter = dict(schema="studio-plan/1", seed=431, placements=[], scatter=[
            dict(bounds=[48, 48, 324, 336], count=3, choices=[dict(id="pine"), dict(id="wall")])])
        mixed = dict(self.layout, placements=self.layout["placements"]+[
            dict(id="ranger", at=[240, 256], variant="energy")])
        cases = []
        for name, layout in (("depot", cli.studio_library.example_plan("depot")),
                             ("repeat", self.layout), ("scatter", scatter), ("mixed", mixed)):
            at = [112, 80]
            plan, _ = cli.import_layout(layout, self.layers, [], at, objects_only=name=="mixed")
            _, rows, _ = cli.maps.compile_plan(plan, *self.layers)
            cases.append(dict(name=name, layout=layout, at=at, objectsOnly=name=="mixed", plan=plan, rows=rows))
        result = subprocess.run(["node", str(cli.UI/"transfer.test.cjs"), "--vectors"],
                                input=cli.encoded(dict(project=project, cases=cases)).encode("utf8"),
                                capture_output=True, timeout=45)
        self.assertEqual(result.returncode, 0, (result.stdout+result.stderr).decode("utf8", "replace")[-3000:])

    def test_cli_depot_on_plain_ron_and_refuse_overwrite(self):
        self.layers[0].pop("commands")
        self.layers[0]["interpolated"] = True
        layout = cli.studio_library.EXAMPLES / "depot.json"
        with TemporaryDirectory() as tmp, patch.object(cli, "native"), \
                patch.object(cli, "source", return_value=(b"target", self.layers)):
            target = Path(tmp)/"result.json"
            base = Path(tmp)/"source.ron"
            base.write_bytes(b"target")
            args = ["import-layout", str(layout), "--scene", str(base), "--at", "112", "80",
                    "--out", str(target)]
            cli.main(args)
            saved = target.read_bytes()
            commands = cli.maps.validate(json.loads(saved), self.layers[0])
            self.assertEqual(len(commands), 20)
            self.assertEqual(commands[5]["yaw"], 2)
            self.assertEqual(commands[10]["scale"], 2)
            self.assertEqual(commands[2]["model"], "studio_platform_cargo")
            self.assertEqual((commands[2]["x"], commands[2]["z"]), (317, 206))
            with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                cli.main(args)
            self.assertEqual(saved, target.read_bytes())


if __name__ == "__main__":
    unittest.main()
