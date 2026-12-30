"""Exercise the native capture supervisor without a GPU or a game window."""
import os
from pathlib import Path
import sys
import tempfile
import unittest

if __package__:
    from . import world_capture as capture
else:
    import world_capture as capture


class CaptureTest(unittest.TestCase):
    def setUp(self):
        tree = tempfile.TemporaryDirectory()
        self.addCleanup(tree.cleanup)
        self.log = Path(tree.name) / "capture.log"

    def test_tree_preview_requires_matching_hash_and_actual_binding_before_frame(self):
        stamps = dict(zip(("library", "needles", "pines", "leaves"), (x * 64 for x in "abcd")))
        receipt = (f"TREE_LIBRARY loaded sha256={stamps['library']} needles_sha256={stamps['needles']} "
                   f"pines_sha256={stamps['pines']} leaves_sha256={stamps['leaves']} target=range")
        bound = "TREE_LIBRARY bound target=range parts=28"
        frame = "TERRAIN_FRAME index=0"
        data = "\n".join([receipt, bound, frame, "CAPTURE complete"])
        capture._trees_loaded(data, stamps)
        for n in (12, 16):
            capture._trees_loaded(data.replace("range", "studio").replace("parts=28", f"parts={n}"),
                                  {"library": stamps["library"]})
        for bad in [data.replace(bound, ""), data.replace(receipt, ""), data.replace(frame, receipt),
                    data.replace(bound, bound.replace("range", "studio")), data.replace("parts=28", "parts=27"),
                    data.replace(receipt, receipt+"\n"+receipt), frame+"\n"+data, "world-kit rejected\n"+data,
                    *[data.replace(stamp, "e"*64) for stamp in stamps.values()]]:
            with self.subTest(log=bad), self.assertRaises(ValueError):
                capture._trees_loaded(bad, stamps)

    def test_tree_preview_stamps_selected_files_and_refuses_truncated_atlases(self):
        source = self.log.with_name("preview.bin")
        source.write_bytes(b"WKM3")
        stamps = capture._tree_stamps({"library": source})
        self.assertEqual(stamps, {"library": capture.sha256(b"WKM3").hexdigest()})
        for key in ("needles", "pines", "leaves"):
            with self.assertRaises(ValueError):
                capture._tree_stamps({key: source})

    def test_paused_studio_water_requires_ordered_complete_publications(self):
        wet = "WATER_FRAME index=0 generation=7 regions=2 publication=Optical(true)"
        last = wet.replace("index=0", "index=1")
        dry = last.replace("regions=2 publication=Optical(true)", "regions=0 publication=Dry")
        for bad in ["", dry, last.replace("=7", "=8"), last.replace("=2", "=0"),
                    last.replace("true", "false"), last.replace("Optical(true)", "Legacy"),
                    last.replace("Optical(true)", "Building(2)"), wet, last+" regions=2"]:
            with self.subTest(marker=bad), self.assertRaises(ValueError):
                capture._studio_water(["t", wet, "t", bad], [0, 2], 4,
                                      expect_water=True, allow_old_water_log=True)
        for lines in [["t", wet, last, "t"], ["t", wet, "t", last, last]]:
            with self.assertRaises(ValueError):
                capture._studio_water(lines, [0, 3] if len(lines) == 4 else [0, 2], len(lines),
                                      expect_water=True, allow_old_water_log=False)

    def test_inspection_and_live_evidence_are_independent_of_studio_water(self):
        lines = []
        for i, mode in enumerate(["Optical(true)", "Legacy", "Optical(true)"]):
            lines.extend([f"TERRAIN_FRAME index={i} ready=true",
                          f"WATER_FRAME index={i} generation=3 regions=1 publication={mode}"])
        self.assertEqual(capture.control_evidence("\n".join(lines + ["CAPTURE complete: 3 images"]), 3), 3)
        self.assertEqual(capture.control_evidence(
            "TERRAIN_FRAME index=0 ready=true\nCAPTURE complete: 1 images", 1), 1)

    def run_child(self, code, timeout=5):
        # On Windows sys.executable in a venv can be a redirector that
        # spawns a second process holding stdout, unlike the native client.
        # Test the child that actually owns the log and runs the payload.
        interpreter = getattr(sys, "_base_executable", None) if os.name == "nt" else None
        capture.run_capture([interpreter or sys.executable, "-B", "-c", code],
                            os.environ.copy(), self.log, timeout)

    def test_quiet_stills_and_explicit_limits_do_not_schedule_unbounded_work(self):
        self.assertEqual(capture.capture_limits({}, True), (15, 1))
        self.assertEqual(capture.capture_limits({}, False), (200, 2))
        env = dict(RTS_VOX_CAPTURE_FPS="12", RTS_VOX_CAPTURE_WORKERS="2", RAYON_NUM_THREADS="1")
        self.assertEqual(capture.capture_limits(env, False), (12, 1))
        for key, invalid in {"RTS_VOX_CAPTURE_FPS": ["", "0", "201", "1.5", "-1"],
                             "RTS_VOX_CAPTURE_WORKERS": ["0", "3", "many"]}.items():
            for value in invalid:
                with self.subTest(key=key, value=value), self.assertRaisesRegex(ValueError, key):
                    capture.capture_limits({key: value}, True)

    def test_capture_caps_apply_to_native_workers_and_long_supervised_films(self):
        from unittest.mock import patch
        class Recorded(Exception):
            pass
        def record(args, env, log, timeout=600):
            self.assertEqual(args[args.index("--fps-limit") + 1], "12")
            self.assertIn("--profile-background", args)
            self.assertIn("--mute", args)
            for name in ("compute", "nav", "physics"):
                self.assertEqual(args[args.index(f"--{name}-workers") + 1], "1")
            self.assertEqual(env["RAYON_NUM_THREADS"], "1")
            self.assertNotIn("RTS_VOX_SHADER_DIR", env)
            self.assertEqual(timeout, 600 if "--paused" in args else 720)
            raise Recorded()
        caps = dict(RTS_VOX_CAPTURE_FPS="12", RTS_VOX_CAPTURE_WORKERS="1",
                    RTS_VOX_SHADER_DIR="unused")
        with patch.dict(os.environ, caps), patch.object(capture, "run_capture", record):
            for frames in (None, 7199):
                with self.subTest(frames=frames), self.assertRaises(Recorded):
                    capture.capture_scene("scene", "exe", self.log.parent, "golden",
                                          {"zone": None}, "1920,1080", battle_frames=frames)

    def test_linear_readback_requires_all_files_and_their_own_records(self):
        size = 8*1280*720
        folder = self.log.parent
        paths = {stage: [folder / f"{i:04}.{stage}.rgba16f" for i in range(2)]
                 for stage in ("main", "composite")}
        proof = [f"METER_LINEAR index={i} stage={stage} rgba16f=1280x720 bytes={size}"
                 for stage in paths for i in range(2)]
        for stage in paths.values():
            for path in stage:
                with path.open("wb") as file:
                    file.truncate(size)
        # Completion order may differ from capture order, even within a card.
        log = "\n".join(reversed(proof))
        self.assertEqual(capture.linear_frames(folder, log, 2), paths)
        for incomplete in ("", proof[1], "\n".join(proof[:2]), log+"\nMETER_LINEAR write failed",
                           log.replace("stage=main", "stage=composite", 1)):
            with self.assertRaises(ValueError):
                capture.linear_frames(folder, incomplete, 2)
        paths["composite"][1].write_bytes(b"short")
        with self.assertRaises(ValueError):
            capture.linear_frames(folder, log, 2)
        paths["composite"][1].unlink()
        with self.assertRaises(ValueError):
            capture.linear_frames(folder, log, 2)

    def test_linear_capture_is_explicit_and_needs_the_reference_card(self):
        from unittest.mock import patch
        output = self.log.parent
        cam = (500, 530, 499, 500, 300, 500, 128)
        basic = ("scene", "exe", output, "golden", {"a": cam, "b": cam}, "1280,720")
        with self.assertRaises(ValueError):
            capture.capture_scene(*basic, linear=True)
        for enabled in (False, True):
            with patch.dict(os.environ, {"RTS_VOX_METER_LINEAR": "1"}), \
                    patch.object(capture, "run_capture", side_effect=RuntimeError("captured")) as run:
                with self.assertRaisesRegex(RuntimeError, "captured"):
                    capture.capture_scene(*basic, linear=enabled, meter=(500, 300, 500))
                env = run.call_args.args[1]
                self.assertEqual(env.get("RTS_VOX_METER_LINEAR"), "1" if enabled else None)

    def test_charge_replay_keeps_orders_weapon_and_one_tick_per_image(self):
        from unittest.mock import patch
        root = self.log.parent
        def invoke(**kwargs):
            route = kwargs.pop("route", {"fixed": (1, 25, 30, 0, 0, 0, 128, 40)})
            capture.capture_scene(root/"physical.bin", "client", root/"out", "golden",
                                  route, "1600,900", **kwargs)
        with patch.dict(os.environ, {"RTS_VOX_CAPTURE_FPS":"200", "RTS_VOX_CAPTURE_WORKERS":"2",
                                     "RTS_VOX_FX_SHOTS":"battle","RTS_VOX_SHADER_DIR":"old",
                                     "RTS_VOX_RT_WATER":"1", "RTS_VOX_PT":"1",
                                     "RTS_VOX_PT_STEPS":"2", "RTS_VOX_PT_STRIDE":"4",
                                     "RTS_VOX_PT_SPP":"3"}), \
                patch.object(capture,"run_capture",side_effect=RuntimeError("captured")) as run:
            with self.assertRaisesRegex(RuntimeError, "^captured$"):
                invoke(load_snapshot=True, replay=(45,"anni"))
            cmd, env, _ = run.call_args.args
            for key, value in [("--frames","46"),("--load",str(root/"physical.bin")),
                               ("--weapon","anni"),("--fps-limit","15"),("--physics-workers","1"),
                               ("--compute-workers","1"),("--nav-workers","1")]:
                self.assertEqual(cmd[cmd.index(key)+1], value)
            self.assertTrue({"--scene","--zone","--start-battle","--paused","--ai-vs-ai"}.isdisjoint(cmd))
            self.assertTrue({"--mute","--profile-background","--skip-menu"}.issubset(cmd))
            self.assertEqual(env["RTS_VOX_CAPTURE_VERIFY_STATE"], "1")
            self.assertTrue({"RTS_VOX_FX_SHOTS","RTS_VOX_SHADER_DIR","RTS_VOX_RT_WATER",
                             "RTS_VOX_PT","RTS_VOX_PT_STEPS","RTS_VOX_PT_STRIDE",
                             "RTS_VOX_PT_SPP"}.isdisjoint(env))
            self.assertEqual(env["RTS_VOX_WORLD_CAMERA"], "1,25,30,0,0,0,128,40")
            self.assertEqual(env["RAYON_NUM_THREADS"], "1")
            for bad in [dict(load_snapshot=False),dict(battle_frames=12),dict(interval=3),
                        dict(geo_tier=1),dict(meter=(1,2,3)),dict(route={"a":(1,), "b":(2,)}),
                        dict(replay=(False,"anni")),dict(replay=(10000,"anni")),
                        dict(replay=(5,"unknown")),dict(replay=()),dict(replay=45)]:
                with self.assertRaises(ValueError):
                    invoke(**dict(dict(load_snapshot=True,replay=(45,"anni")), **bad))
            self.assertEqual(run.call_count,1)

    def test_snapshot_uses_only_saved_layout_and_the_requested_beacon(self):
        from unittest.mock import patch
        root = self.log.parent
        def invoke(**kwargs):
            capture.capture_scene(root/"physical.bin", "client", root/"out", "golden",
                                  {"zone": None}, "1600,900", load_snapshot=True, **kwargs)
        with patch.object(capture, "run_capture", side_effect=RuntimeError("captured")) as run:
            for tier, flag in [(0, None), (1, "--geo-beacon-demo"), (2, "--geo-beacon-demo-t2")]:
                with self.assertRaisesRegex(RuntimeError, "^captured$"):
                    invoke(geo_tier=tier)
                cmd = run.call_args.args[0]
                self.assertEqual(cmd[cmd.index("--load")+1], str(root/"physical.bin"))
                self.assertTrue({"--zone", "--scene", "--start-battle"}.isdisjoint(cmd))
                self.assertIn("--paused", cmd)
                self.assertEqual([x for x in cmd if x.startswith("--geo-beacon")],
                                 [] if not flag else [flag])
            for bad in (dict(geo_tier=3), dict(geo_tier=-1), dict(battle_frames=4)):
                with self.assertRaises(ValueError):
                    invoke(**bad)
            self.assertEqual(run.call_count, 3)

    def test_geological_slices_keep_same_camera_save_and_battle_hud(self):
        from unittest.mock import patch
        root = self.log.parent
        pose = (1177, 441, 823, 842, 32, 427, 0, 41)
        def capture_slice(tier, layer):
            capture.capture_scene(root/"physical.bin", "client", root/"out", "golden",
                                  {"cut": pose}, "1920,1080", load_snapshot=True, hud=True,
                                  geo_tier=tier, geo_slice=layer)
        with patch.object(capture, "run_capture", side_effect=RuntimeError("captured")) as run:
            for layer in ("top", "mid", "deep"):
                with self.assertRaisesRegex(RuntimeError, "^captured$"):
                    capture_slice(2, layer)
                cmd, env, _ = run.call_args.args
                self.assertEqual(env["RTS_VOX_WORLD_CAMERA"], ",".join(map(str, pose)))
                self.assertIn("--load", cmd)
                self.assertIn("--paused", cmd)
                self.assertIn("--geo-beacon-demo-t2", cmd)
                self.assertNotIn("--clean-capture", cmd)
                self.assertEqual(cmd[cmd.index("--geo-slice")+1], layer)
            for tier, layer in [(0, "top"), (1, "other")]:
                with self.assertRaises(ValueError):
                    capture_slice(tier, layer)
            self.assertEqual(run.call_count, 3)

    def test_rail_views_record_the_same_save_and_reject_a_moving_source(self):
        import json
        import struct
        from unittest.mock import patch
        if __package__:
            from . import rail_views as rail
        else:
            import rail_views as rail
        root = self.log.parent
        save, exe = root/"proof.bin", root/"client.exe"
        save.write_bytes(b"fixture")
        exe.write_bytes(b"client")
        def fake(source, client, out, look, poses, size, **kwargs):
            self.assertEqual(source, save.resolve())
            self.assertTrue(kwargs["load_snapshot"] and kwargs["hud"])
            self.assertEqual(kwargs["geo_tier"], 2)
            out.mkdir(exist_ok=True)
            for name in poses:
                (out/f"{name}.png").write_bytes(
                    b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"+struct.pack(">II", 1600, 900))
                (out/f"{name}.preview.jpg").touch()
        with patch.object(rail.viewer, "capture_scene", fake), patch.object(rail.subprocess, "run"):
            rail.capture(save, exe, root/"ok", tier=2, hud=True)
        meta = json.loads((root/"ok/meta.json").read_text())
        self.assertEqual(meta["snapshot"], rail.viewer.fingerprint(save))
        self.assertEqual(meta["exe"], rail.viewer.fingerprint(exe))
        self.assertEqual(set(meta["sha256"]), set(rail.ROUTE))
        html = (root/"ok/index.html").read_text(encoding="utf-8")
        self.assertIn("consist.preview.jpg", html)
        self.assertIn('"previewOnly": true', html)
        def changed(*args, **kwargs):
            fake(*args, **kwargs)
            save.write_bytes(b"new")
        with patch.object(rail.viewer, "capture_scene", changed):
            with self.assertRaisesRegex(RuntimeError, "changed during"):
                rail.capture(save, exe, root/"bad", tier=2, hud=True)
        self.assertFalse((root/"bad/index.html").exists())

    def test_path_lighting_requires_continuous_forward_receivers(self):
        dispatch = ("PT_LIGHT pass=path_trace+temporal+spatial size=640x360 steps=2 spp=1 "
                    "stride=3 query_ceiling=205440 forward_pbr=true gloss_period=1\n")
        fallback = "PT_LIGHT fallback reason=compiling\n"
        first = "TERRAIN_FRAME index=0 ready=true\n"
        last = "TERRAIN_FRAME index=1 ready=true\n"
        finish = "CAPTURE complete: 2 images\n"
        live = fallback + dispatch + first + last + finish
        proof = capture.path_evidence(live, 2)
        self.assertEqual(proof["query_ceiling"], "205440")
        self.assertEqual(proof["size"], "640x360")
        for broken in (first + dispatch + last + finish, fallback + first + last + finish,
                       dispatch + fallback + first + last + finish,
                       dispatch + first + fallback + dispatch + last + finish,
                       live.replace("ready=true", "ready=false"),
                       live.replace("index=1", "index=0"), live.replace(finish, ""),
                       live.replace("forward_pbr=true", "forward_pbr=false"),
                       live.replace("205440", "450001"), live.replace("205440", "0"),
                       live.replace("size=640x360", "size=640,360"), live.replace("steps=2", "steps=0")):
            with self.subTest(broken=broken), self.assertRaises(ValueError):
                capture.path_evidence(broken, 2)
        with self.assertRaises(ValueError):
            capture.path_evidence(live, 1)

    def test_motion_control_requires_ordered_ready_terrain_without_paths(self):
        log = ("TERRAIN_FRAME index=0 ready=true\nTERRAIN_FRAME index=1 ready=true\n"
               "CAPTURE complete: 2 images\n")
        self.assertEqual(capture.control_evidence(log, 2), 2)
        for broken in ("", log.replace("index=1", "index=0"),
                       log.replace("ready=true", "ready=false", 1),
                       log.replace("2 images", "3 images"), "PT_LIGHT pass=path_trace\n" + log):
            with self.assertRaises(ValueError):
                capture.control_evidence(broken, 2)
        with self.assertRaises(ValueError):
            capture.control_evidence(log, 1)
        with self.assertRaises(ValueError):
            capture.path_evidence(log, 2)

    def test_path_proof_never_publishes_a_silent_fallback(self):
        from unittest.mock import patch
        out = self.log.parent / "result"
        def shoot(**kw):
            capture.capture_scene("scene", "exe", out, "golden", {"card": (1, 5, 8, 2, 2, 0, 0, 45)},
                                  "1280,720", path_tracing=True, **kw)
        def record(args, env, log):
            self.assertIn("--paused", args)
            self.assertIn("--path-tracing", args)
            self.assertIn("--profile-background", args)
            self.assertEqual(env["RTS_VOX_CAPTURE_VERIFY_STATE"], "1")
            self.assertFalse(any(k.startswith("RTS_VOX_PT") for k in env))
            self.assertNotIn("RTS_VOX_RT_WATER", env)
            self.assertEqual(args[args.index("--fps-limit") + 1], "12")
            log.write_text("PT_LIGHT disabled reason=unsupported_device\n"
                           "TERRAIN_FRAME index=0 ready=true\nCAPTURE complete: 1 images\n")
        env = dict(RTS_VOX_PT="1", RTS_VOX_PT_SPP="4", RTS_VOX_RT_WATER="1", RTS_VOX_CAPTURE_FPS="12")
        with patch.dict(os.environ, env), patch.object(capture, "run_capture", record):
            for wrong in ({"battle_frames": 20}, {"load_snapshot": True, "replay": (20, "shell")}):
                with self.assertRaisesRegex(ValueError, "still camera"):
                    shoot(**wrong)
            with self.assertRaisesRegex(RuntimeError, "Missing path lighting"):
                shoot()
            self.assertFalse((out / "card.png").exists())

    def test_material_proof_requires_uploaded_manifest_and_preserves_input(self):
        from unittest.mock import patch
        import hashlib
        root = self.log.parent
        data = b'{"schema":"earth-candidate/1"}'
        (root / "candidate.json").write_bytes(data)
        signature = hashlib.sha256(data).hexdigest()
        def render(args, env, log):
            self.assertEqual(args[args.index("--ground-materials") + 1], str(root.resolve()))
            log.write_text("CAPTURE complete\nLoaded earth candidate " + "0"*64)
        with patch.object(capture, "run_capture", render):
            with self.assertRaisesRegex(RuntimeError, "requested materials"):
                capture.capture_scene("scene", "exe", root/"result", "golden", {"zone": None},
                                      "1920,1080", materials=root)
        self.assertEqual(hashlib.sha256((root/"candidate.json").read_bytes()).hexdigest(), signature)

    def test_water_study_is_paused_only_and_checks_the_native_contact(self):
        from unittest.mock import patch
        out = self.log.parent / "result"
        def capture_study(contact, count=7, **kwargs):
            route = {str(i): (1,5,8,2,2,0,0,45) for i in range(count)}
            capture.capture_scene("scene", "exe", out, "golden", route,
                                  "1280,720", water_contact=contact, **kwargs)
        def render(args, env, log):
            self.assertIn("--paused", args)
            self.assertEqual(args[args.index("--water-contact")+1], "60,12,64,flux")
            log.write_text("CAPTURE complete\nWATER_CONTACT mode=ring pos=[60.5, 12.0, 64.5]")
        hit = (60,12,64,"flux")
        with patch.object(capture, "run_capture", render):
            for args in [(hit, 4), ((0,0,4,"flux"),), ((-1,3,7,"ring"),),
                         ((1,4,8,"other"),), ((1,3,8.0,"flux"),)]:
                with self.assertRaises(ValueError):
                    capture_study(*args)
            with self.assertRaises(ValueError):
                capture_study(hit, battle_frames=10)
            with self.assertRaisesRegex(RuntimeError, "No water contact"):
                capture_study(hit)

    def test_water_pair_requires_one_fixed_optical_reference(self):
        from unittest.mock import patch
        out = self.log.parent / "result"
        def shoot(n, *, moved=False, aa="spatial"):
            poses = {str(i): (1,5,8,2,2,0,0,45) for i in range(n)}
            if moved:
                poses["72"] = (2,5,8,2,2,0,0,45)
            capture.capture_scene("scene", "exe", out, "golden", poses, "1280,720",
                                  water_contact=(60,12,64,"pair"), interval=2, aa=aa)
        with patch.object(capture,"run_capture") as run:
            for n in (143,145):
                with self.assertRaisesRegex(ValueError, "144 identical"):
                    shoot(n)
            with self.assertRaisesRegex(ValueError, "144 identical"):
                shoot(144, moved=True)
            with self.assertRaisesRegex(ValueError, "spatial AA"):
                shoot(144, aa="temporal")
            run.assert_not_called()
            def inspect(cmd,env,log):
                self.assertIn("--paused", cmd)
                self.assertEqual(cmd[cmd.index("--water-contact")+1], "60,12,64,pair")
                self.assertEqual(len(env["RTS_VOX_WORLD_CAMERA"].split("|")), 144)
                self.assertEqual(env["RTS_VOX_CAPTURE_VERIFY_STATE"], "1")
                log.write_text("CAPTURE complete\nWATER_CONTACT mode=ring pos=[60.5, 12.0, 64.5]")
            run.side_effect = inspect
            with self.assertRaisesRegex(RuntimeError, "No water contact"):
                shoot(144)
            run.assert_called_once()

    def test_water_log_rejects_wrong_cell_or_duplicate_marker(self):
        pos = (60, 12, 64, "flux")
        hit = "WATER_CONTACT mode=flux pos=[60.5, 11.75, 64.5]"
        self.assertTrue(capture.contact_logged(hit, pos))
        for stale in (hit+hit, hit.replace("60.5", "60"), hit.replace("11.75", "11"),
                      hit.replace("11.75", "12.5"), hit.replace("64.5", "NaN")):
            self.assertFalse(capture.contact_logged(stale, pos))

    def test_log_is_fresh_and_combines_stderr(self):
        self.log.write_text("ERROR from an old run")
        self.run_child("import sys; print('CAPTURE complete', file=sys.stderr)")
        self.assertEqual(self.log.read_text().strip(), "CAPTURE complete")

    def test_fatal_message_split_across_reads_interrupts_a_stalled_capture(self):
        # The token crosses the 64 KiB reader boundary. A missed token would time out.
        with self.assertRaisesRegex(RuntimeError, "DeviceLost"):
            self.run_child("import time; print('a'*65532+'DeviceLost', flush=True); time.sleep(20)")
        self.assertTrue(self.log.read_bytes().strip().endswith(b"DeviceLost"))

    def test_error_on_normal_exit_and_explicit_failure(self):
        for message in ("panicked", "ERROR"):
            with self.assertRaisesRegex(RuntimeError, message):
                self.run_child(f"print('{message}')")
        with self.assertRaisesRegex(RuntimeError, r"failed \(9\)"):
            self.run_child("raise SystemExit(9)")

    def test_timeout_keeps_the_log_and_releases_it(self):
        with self.assertRaisesRegex(RuntimeError, "timed out"):
            self.run_child("import time; time.sleep(20)", timeout=.15)
        self.log.unlink()


if __name__ == "__main__":
    unittest.main()
