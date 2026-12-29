"""Small CPU checks. Native publish/reload is separate in check_studio_world_roundtrip.py."""
import json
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


if __name__ == "__main__":
    unittest.main()
