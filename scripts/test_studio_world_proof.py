"""Offline regressions for Studio's publication boundary and launch modes."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from . import studio_world_cli as cli


class PublishedWorld(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name) / "my map"
        self.root.mkdir()
        self.scene = self.root / "scene.ron"
        self.scene.write_bytes(b"scene")
        self.meta = self.root / "world.json"
        self.spawn = self.root / "source/spawn.json"

    def test_kit_copy_cannot_become_a_fresh_source_when_manifest_disappears(self):
        folder = self.root / "kit"
        folder.mkdir()
        scene = folder / "scene.ron"
        scene.write_bytes(self.scene.read_bytes())
        kit = json.dumps({"schema": "world-kit/1"})
        (folder / "world.json").write_text(kit)
        (self.root / "kit.json").write_text(kit)
        (self.root / "source").mkdir()
        original = self.root / "source/base.ron"
        original.write_bytes(b"original")
        with patch.object(cli, "run") as native:
            with self.assertRaisesRegex(ValueError, "export manifest"):
                cli.source(scene, "checker")
            original.unlink()
            (self.root / "surface").mkdir()
            (self.root / "plan.json").write_text("{}")
            (self.root / "kit.json").unlink()
            with self.assertRaisesRegex(ValueError, "export manifest"):
                cli.source(scene, "checker")
            native.assert_not_called()

    def test_launch_arguments_follow_world_folder_for_all_three_studio_modes(self):
        prefix = ["--scene", str(self.scene), "--ground-survey", str(self.root / "surface/survey.bin")]
        limits = ["--fps-limit", "60", "--compute-workers", "1",
                  "--physics-workers", "1", "--nav-workers", "1"]
        self.meta.write_text("{}")  # legacy map with no zone count
        self.assertEqual(cli.args_for(self.root), prefix + ["--view", "overview", "--skip-menu"] + limits)
        self.meta.write_text('{"zones": 3}')
        self.assertEqual(cli.args_for(self.root), prefix + ["--drive", "--skip-menu", "--zone", "1"] + limits)
        self.meta.write_text('{"zones": 0}')
        self.spawn.parent.mkdir()
        self.spawn.write_text("[320,224]")
        (self.root / "kit.json").write_text("{}")
        kit = ["--world-kit", str(self.root / "kit/manifest.json")]
        self.assertEqual(cli.args_for(self.root), prefix + kit + ["--drive", "--skip-menu"] + limits)

    def test_verify_passes_rehashed_spawn_to_the_native_layout_check(self):
        self.spawn.parent.mkdir()
        self.spawn.write_text("[320,225]")
        (self.root / "source/base.ron").write_bytes(b"base")
        (self.root / "source/kit.json").write_text("{}")
        (self.root / "plan.json").write_text(json.dumps(
            dict(schema=cli.maps.SCHEMA, commands=[], source="source")))
        self.meta.write_text(json.dumps(dict(
            schema="studio-export/1", editing="studio-source/1", commands=0,
            source="source", state="0123456789abcdef", survey="hash", files=cli.file_hashes(self.root))))
        with patch.object(cli, "validate_files", return_value={"survey_sha256": "hash"}), \
             patch.object(cli, "run", side_effect=["", ValueError("scene.ron mismatch")]) as native:
            with self.assertRaisesRegex(ValueError, "scene.ron mismatch"):
                cli.verify(self.root, "checker", "sampler")
            native.assert_called_with("checker", self.scene, "--check-spawn", 320, 225)
