"""Verify the paired field evidence independently of the GPU."""

import json
import tempfile
import unittest
from pathlib import Path

from field_media import STAGES, checked_input, sources
from native import digest, native_files


class FieldEvidence(unittest.TestCase):
    def test_every_clip_starts_from_the_same_paused_world_in_both_modes(self):
        plan = dict(sources())
        self.assertEqual(len(plan), len(list(sources())))
        for tag, (fixture, ticks, zoom) in STAGES.items():
            for mode in ("mesh", "voxels"):
                name = tag + "-" + mode
                self.assertEqual(plan.pop(name), (fixture, 0, mode, 0, 200, zoom))
                if ticks:
                    self.assertEqual(plan.pop(name + "-run"), (fixture, ticks, mode, 0, 200, zoom))
        self.assertEqual(plan, {})

    def test_rejects_missing_frame_stale_fixture_or_wrong_view(self):
        name = "iris-hit-mesh-run"
        setting = dict(sources())[name]
        fixture, ticks, mode, grid, mm, zoom = setting
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            game, raw = root / "app", root / "recordings"
            scene, model = native_files(mm, fixture)
            binary = game / "RTS-VOX.exe"
            save = game / scene / (fixture + ".bin")
            asset = game / model
            for p in (binary, save, asset):
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_bytes(p.name.encode())
            record = {
                "scene": name,
                "settings": [fixture, mm, zoom, mode, grid, ticks],
                "build": digest(binary),
                "fixture": digest(save),
                "model": digest(asset),
            }
            files = raw / name
            files.mkdir(parents=True)
            index = files / "input.json"
            index.write_text(json.dumps(record))
            for i in range(1, ticks):
                (files / f"{i:04d}.png").write_bytes(b"capture")
            with self.assertRaisesRegex(ValueError, "Missing native frame"):
                checked_input(game, raw, name, setting, {})
            (files / f"{ticks:04d}.png").write_bytes(b"capture")
            self.assertEqual(checked_input(game, raw, name, setting, {}), record)
            with self.assertRaisesRegex(ValueError, "other settings"):
                checked_input(game, raw, name, (fixture, ticks, "voxels", grid, mm, zoom), {})
            save.write_bytes(b"another time")
            with self.assertRaisesRegex(ValueError, "other settings"):
                checked_input(game, raw, name, setting, {})
