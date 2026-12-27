"""Offline checks for review choreography, baseline framing and scale fixtures."""
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

if __package__:
    from . import range_session as session, range_scale as scale, range_views as views
else:
    import range_session as session
    import range_scale as scale
    import range_views as views


class RangeReviewSession(unittest.TestCase):
    def test_scale_ruler_is_orthographic_and_foreshortened(self):
        # Ten metres vertical, field 100 m, 3:4:5 eye slope -> 80 pixels.
        a = (40, 30, 0, 0, 0, 0, 1000, 40)
        b = (80, 60, 0, 0, 0, 0, 1000, 40)
        self.assertAlmostEqual(scale.vertical_pixels(10, a, 1000), 80)
        self.assertAlmostEqual(scale.vertical_pixels(10, b, 1000), 80)
        self.assertAlmostEqual(scale.vertical_pixels(10, (*a[:6], 500, 40), 1000), 160)
        with self.assertRaises(ValueError):
            scale.vertical_pixels(10, scale.VIEWS["road"])

    def test_scale_of_current_foundry_attachments_not_empty_grid(self):
        # Independently published envelopes exclude the empty top of the grid.
        # The Commander has articulated parts. Eclipse uses a single frame.
        for kind in ("Commander", "EclipseT1"):
            with self.subTest(kind=kind):
                m = scale.measure_model(kind)
                folder = scale.ROOT/"data/asset-studio/foundry"/kind
                ref = json.loads((folder/"stats.json").read_bytes())
                self.assertAlmostEqual(m["intact_m"], ref["envelope_m"][1], delta=.001)
                self.assertLessEqual(m["intact_m"], m["occupied_m"]+.001)
                self.assertEqual(m["vxm_sha256"], views.fingerprint(folder/"model.vxm"))
                self.assertGreater(m["vertical_px"]["lead"], m["vertical_px"]["march"])
                self.assertGreater(m["vertical_px"]["march"], m["vertical_px"]["farcolumn"])

    def test_ruler_gallery_only_accepts_current_gameplay_images(self):
        with TemporaryDirectory() as work:
            folder = Path(work)
            report = {"units": {"Tank": {"intact_m": 3.18}}}
            scale.column_page(folder, report)
            page = folder/"index.html"
            self.assertFalse(page.exists())
            (folder/"column.ron").write_bytes(scale.column_scene(scale.SCENE.read_bytes()))
            for name in scale.GAME_VIEWS:
                (folder/(name+".png")).write_bytes(
                    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"+struct.pack(">II", 1920, 1080))
                (folder/(name+".preview.jpg")).write_bytes(b"preview")
            record = scale.manifest(folder, Path(__file__), True)
            (folder/"build.json").write_text(json.dumps(record))
            scale.column_page(folder, report)
            snapshot = page.read_bytes()
            self.assertIn(b"function updateMeter()", snapshot)
            self.assertIn(b'"vertical_px_per_m": null', snapshot)
            (folder/"lead.png").write_bytes((folder/"lead.png").read_bytes()+b"changed")
            with self.assertRaisesRegex(ValueError, "Bad scale frame"):
                scale.column_page(folder, report)
            self.assertEqual(snapshot, page.read_bytes())

    def test_scale_deployment_preserves_terrain_enemy_and_neutral_units(self):
        battle = session.SCENE.read_bytes()
        column = scale.column_scene(battle)
        marker = b"    units: ["
        self.assertEqual(column.partition(marker)[0], battle.partition(marker)[0])
        def untouched(scene):
            return [line for line in scene.partition(marker)[2].splitlines()
                    if b"allied: true" not in line]
        self.assertEqual(untouched(battle), untouched(column))
        self.assertEqual(column.count(b"allied: true"), battle.count(b"allied: true"))
        for _, _, kind, (x,z) in scale.DEPLOYMENT:
            key = f"(kind: {kind}, allied: true, at: ({x},{scale.GROUND},{z}))".encode()
            self.assertEqual(column.count(key), 1)
        self.assertEqual(scale.VIEWS["fp"], session.VIEWS["live"][1])
        with self.assertRaises(ValueError):
            scale.column_scene(column)
        with self.assertRaises(ValueError):
            scale.column_scene(b"no roster")

    def test_scale_gameplay_reuses_player_zoom_and_keeps_default_shots(self):
        self.assertEqual(len(scale.VIEWS), 3)
        self.assertEqual(len(scale.GAME_VIEWS), 7)
        for key, pose in scale.VIEWS.items():
            self.assertEqual(scale.GAME_VIEWS[key], pose)
        for here, ref in [("march", "playhome"), ("lead", "playarmy"), ("farcolumn", "scouthome")]:
            shot, original = scale.GAME_VIEWS[here], views.PLAY_VIEWS[ref][1]
            self.assertEqual(shot[3:6], (3708, 307, 3710))
            self.assertEqual(shot[6:], original[6:])
            for axis in range(3):
                self.assertAlmostEqual(shot[axis] - shot[axis+3], original[axis] - original[axis+3])

    def test_measurement_never_takes_over_an_existing_folder(self):
        with TemporaryDirectory() as tmp, patch.object(session.shutil, "which", return_value="pwsh"):
            out = Path(tmp)
            session.preflight(["front-1080"], out, None)
            old = out/"performance/front-1080"
            old.mkdir(parents=True)
            (old/"evidence").write_bytes(b"old")
            with self.assertRaisesRegex(ValueError, "overwrite"):
                session.preflight(["front-1080"], out, None)
            self.assertEqual((old/"evidence").read_bytes(), b"old")
            with self.assertRaisesRegex(ValueError, "only once"):
                session.preflight(["scale", "scale"], out, None)

    def test_interrupted_reference_only_resumes_intact_frames_from_the_same_run(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            out = root / "captures"
            out.mkdir()
            scene, exe = root / "scene", root / "exe"
            scene.write_bytes(b"map")
            exe.write_bytes(b"archived client")
            args = (out, scene, exe, 1, ["steppe", "ridge"], "Archive")
            recorded = []

            def camera(*pos, **kw):
                name, = pos[4]
                recorded.append(name)
                (out / "capture.log").write_text(name, encoding="utf-8")
                if len(recorded) == 2:
                    raise RuntimeError("interrupted")
                frame = b"\x89PNG\r\n\x1a\n" + struct.pack(">I4sII", 13, b"IHDR", 1920, 1080)
                (out / f"{name}.png").write_bytes(frame)

            with patch.object(views, "capture_scene", side_effect=camera):
                with self.assertRaisesRegex(RuntimeError, "interrupted"):
                    views.record_reference(*args)
                self.assertFalse((out / "baseline.json").exists())
                with self.assertRaisesRegex(ValueError, "empty"):
                    views.record_reference(*args)
                with self.assertRaisesRegex(ValueError, "changed"):
                    views.record_reference(out, scene, exe, 2, *args[4:], resume=True)
                exe.write_bytes(b"other client")
                with self.assertRaisesRegex(ValueError, "changed"):
                    views.record_reference(*args, resume=True)
                exe.write_bytes(b"archived client")
                image = out / "steppe.png"
                original = image.read_bytes()
                image.write_bytes(original + b"edited")
                with self.assertRaisesRegex(ValueError, "changed"):
                    views.record_reference(*args, resume=True)
                image.write_bytes(original)
                with self.assertRaisesRegex(ValueError, "changed"):
                    views.record_reference(out, scene, exe, 1, ["ridge"], "Archive", resume=True)
                views.record_reference(*args, resume=True)
                with self.assertRaisesRegex(ValueError, "empty"):
                    views.record_reference(*args, resume=True)
            self.assertEqual(recorded, ["steppe", "ridge", "ridge"])
            self.assertEqual((out / "interrupted-1.log").read_text(), "ridge")
            self.assertFalse((out / "baseline.partial.json").exists())
            views.check_reference(json.loads((out / "baseline.json").read_bytes()), out, args[4])

    def test_only_new_cameras_may_be_omitted_from_a_partial_reference(self):
        with TemporaryDirectory() as tmp:
            out = Path(tmp) / "baseline"
            out.mkdir()
            source = Path(tmp) / "source"
            source.write_bytes(b"fixture")
            initial = [*session.review.comparison_set({"highpass"}), "ridge"]
            self.assertEqual(initial, ["steppe", "pond", "highpass", "ridge"])

            def capture(*pos, **kw):
                name, = pos[4]
                if name == "ridge":
                    raise RuntimeError("unsupported")
                (out / "capture.log").write_bytes(b"ok")
                header = b"\x89PNG\r\n\x1a\n" + struct.pack(">I4sII", 13, b"IHDR", 1920, 1080)
                (out/f"{name}.png").write_bytes(header)

            with patch.object(views, "capture_scene", side_effect=capture):
                with self.assertRaisesRegex(RuntimeError, "unsupported"):
                    views.record_reference(out, source, source, 1, initial, "old")
                views.record_reference(out, source, source, 1, initial[:-1], "old", resume=True)
            session.preflight(["views"], out, out)
            self.assertEqual(session.review.comparison_set(initial), ("steppe", "pond", "ridge"))

    def test_comparison_requires_all_three_baseline_frames_at_the_correct_size(self):
        with TemporaryDirectory() as tmp:
            out = Path(tmp)
            def photo(name, width):
                (out/(name+".png")).write_bytes(b"\x89PNG\r\n\x1a\n" + struct.pack(">I4sII",13,b"IHDR",width,1080))
            with self.assertRaises(ValueError):
                session.preflight(["views"], out, None)
            photo("steppe", 1920)
            photo("pond", 1920)
            with self.assertRaisesRegex(ValueError, "ridge"):
                session.preflight(["views"], out, out)
            photo("ridge", 960)
            with self.assertRaisesRegex(ValueError, "1920x1080"):
                session.preflight(["views"], out, out)
            photo("ridge", 1920)
            refs = {k: dict(camera=list(session.review.scale.VIEWS["fp"][:7])+[75],
                            sha256=session.fingerprint(out/f"{k}.png"))
                    for k in ("steppe","pond","ridge")}
            def save():
                info = dict(inputs=dict(exe="123", scene="456"), title="Old", look="golden", images=refs)
                (out/"baseline.json").write_text(json.dumps(info), encoding="utf-8")
            save()
            with self.assertRaisesRegex(ValueError, "camera"):
                session.preflight(["views"], out, out)
            for k, item in refs.items():
                item["camera"] = [*session.VIEWS[k][1][:7],75]
            save()
            session.preflight(["views"], out, out)
            photo("steppe", 1920)
            with (out/"steppe.png").open("ab") as f:
                f.write(b"changed")
            with self.assertRaisesRegex(ValueError, "reference"):
                session.preflight(["views"], out, out)

    def test_four_profiles_are_native_and_do_not_inherit_artist_overrides(self):
        with TemporaryDirectory() as tmp, patch.dict(session.os.environ, {
            "RTS_VOX_SHADER_DIR": "stale", "RTS_VOX_MODEL": "voxel",
            "RTS_VOX_WORLD_CAMERA": "0", "RTS_VOX_WORLD_FOV": "75",
        }), patch.object(session, "run") as call, patch.object(session.review, "read"), \
                patch.object(session.review, "check_profile"):
            out = Path(tmp)
            (out/"frontline.ron").write_bytes(b"front")
            exe = out/"game.exe"
            exe.write_bytes(b"example")
            self.assertEqual(len(session.TIMINGS), 4)
            for name, (scene,w,h) in session.TIMINGS.items():
                with self.subTest(name=name):
                    call.reset_mock()
                    session.measure(name, out, exe)
                    self.assertEqual(len(call.call_args_list), 2)
                    command, env = call.call_args_list[0].args
                    def argument(name):
                        return command[command.index(name)+1]
                    self.assertEqual((argument("-WindowWidth"), argument("-WindowHeight")), (w,h))
                    self.assertEqual(argument("-FpsLimit"), 200)
                    self.assertEqual(argument("-Seconds"), 26)
                    self.assertEqual(argument("-Scenarios"), "world-battle")
                    self.assertNotIn("-Foreground", command)
                    self.assertIn("-SkipBuild", command)
                    self.assertNotIn("RTS_VOX_SHADER_DIR", env)
                    self.assertEqual(env["RTS_VOX_MODEL"], "mesh")
                    if scene == "front":
                        self.assertEqual(env["RTS_VOX_WORLD_FOV"], "41")
                        self.assertEqual(argument("-ScenePath"), out/"frontline.ron")
                        self.assertNotIn("-SceneZone", command)
                    else:
                        self.assertNotIn("RTS_VOX_WORLD_FOV", env)
                        self.assertNotIn("RTS_VOX_WORLD_CAMERA", env)
                        self.assertEqual(argument("-SceneZone"), 7)
                    self.assertIn("--require-valid", call.call_args_list[1].args[0])


if __name__ == "__main__":
    unittest.main()
