"""CPU only. No client, checker, sampler or GPU is used by this suite."""
from contextlib import redirect_stderr, redirect_stdout
from hashlib import sha256
from io import StringIO
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from PIL import Image

if __package__:
    from . import studio_world_cli as cli, world_capture as cap
else:
    import studio_world_cli as cli
    import world_capture as cap


PT = ("PT_LIGHT pass=path_trace+temporal+spatial forward_pbr=true size=960x540 "
      "steps=2 stride=2 spp=1 gloss_period=2 query_ceiling=450000")


class NativeStudioCapture(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.folder = self.root / "Северная долина"
        self.out = self.root / "frames"
        self.exe = self.root / "blast"
        self.exe.write_bytes(b"dummy executable for identity only")
        self.scene = self.folder / "scene.ron"
        self.survey = self.folder / "surface/survey.bin"
        self.kit = self.folder / "kit/manifest.json"
        self.survey.parent.mkdir(parents=True)
        self.survey.write_bytes(cli.surveys.HEADER.pack(
            b"RTSVGS10", 2048, 1536, 16, 24, 0, 0, 0x1a4f, 0, *([0.0]*8)))
        self.scene.write_text("()")
        self.plan = self.folder / "plan.json"
        self.plan.write_text(json.dumps(dict(schema=cli.maps.SCHEMA, source="src", commands=[])))
        self.zones = 0
        self.water = 0
        self.record()
        self.mock = self.enterContext(patch.object(cap, "run_capture", side_effect=self.child))
        self.native = self.enterContext(patch.object(cli, "run", side_effect=self.tools))
        self.enterContext(patch.object(cli, "validate_files", return_value=dict(
            survey_sha256=cli.world_proof.fingerprint(self.survey))))
        self.enterContext(patch.dict(os.environ, RTS_VOX_CAPTURE_FPS="90",
                                    RTS_VOX_CAPTURE_WORKERS="2", RTS_VOX_WORLD_CAMERA="stale",
                                    RTS_VOX_WORLD_INSPECT="1"))
        self.change = lambda data: data

    def record(self):
        recipe = dict(schema="studio-export/1", water=self.water, owners=int(self.kit.is_file()), commands=0,
                      source="src", state="0123456789abcdef", files=cli.file_hashes(self.folder),
                      survey=cli.world_proof.fingerprint(self.survey))
        (self.folder / "world.json").write_text(json.dumps(recipe))

    def add_kit(self):
        self.kit.parent.mkdir()
        self.kit.write_bytes(b"{}")
        (self.folder / "kit.json").write_bytes(b"{}")
        self.record()

    def tools(self, *args):
        if "--describe-land" in args:
            args[-1].write_text(json.dumps({"zones": [{}]*self.zones}))
        return "OK | tick and restore 0123456789abcdef"

    def child(self, cmd, env, log, **kwargs):
        def opt(name):
            return cmd[cmd.index(name)+1]
        self.assertEqual(opt("--scene"), str(self.scene))
        self.assertEqual(opt("--ground-survey"), str(self.survey))
        self.assertEqual(opt("--view"), "overview")
        for name in ["--skip-menu", "--clean-capture", "--profile-background", "--mute", "--paused"]:
            self.assertIn(name, cmd)
        self.assertEqual(opt("--fps-limit"), "15")
        for name in ["--compute-workers", "--nav-workers", "--physics-workers"]:
            self.assertEqual(opt(name), "1")
        self.assertEqual(env["RAYON_NUM_THREADS"], "1")
        self.assertEqual(env["RTS_VOX_CAPTURE_VERIFY_STATE"], "1")
        self.assertNotIn("RTS_VOX_WORLD_INSPECT", env)
        lines = [f"Loaded ground survey 0000000000001a4f [128, 96] from {self.survey}"]
        if self.kit.is_file():
            self.assertEqual(opt("--world-kit"), str(self.kit))
            lines.append("WORLD_KIT loaded manifest_sha256="+sha256(self.kit.read_bytes()).hexdigest())
        else:
            self.assertNotIn("--world-kit", cmd)
        if "--path-tracing" in cmd:
            lines.append(PT)
        views = env.get("RTS_VOX_WORLD_CAMERA", "").count("|")+1
        for i in range(views):
            lines.append(f"TERRAIN_FRAME index={i} origin=0,0,0 high=256 ready=true distant=1 quality=3")
            state = "regions=3 publication=Optical(true)" if self.water else "regions=0 publication=Dry"
            lines.append(f"WATER_FRAME index={i} generation=42 {state}")
            image = Image.new("RGB", tuple(map(int, opt("--window").split(","))))
            image.save(Path(opt("--capture")) / f"{i:04}.png")
        lines.append(f"CAPTURE complete: {views} images")
        log.write_text(self.change("\n".join(lines)), encoding="utf8")

    def capture(self, *extra):
        argv = ["capture", str(self.folder), "--out", str(self.out),
                "--exe", str(self.exe), "--checker", str(self.exe),
                "--sampler", str(self.exe), *extra]
        with redirect_stdout(StringIO()), redirect_stderr(StringIO()):
            cli.main(argv)
        return json.loads((self.out / "capture.json").read_bytes())

    def test_blank_no_zone_no_kit_uses_native_overview_and_never_overwrites(self):
        proof = self.capture()
        cmd, env, _ = self.mock.call_args.args
        self.assertNotIn("--zone", cmd)
        self.assertNotIn("RTS_VOX_WORLD_CAMERA", env)
        self.assertEqual(proof["dimensions"], [1600, 900])
        self.assertIsNone(proof["kit_manifest_sha256"])
        self.assertIsNone(proof["path_dispatch"])
        self.assertEqual(proof["frames"][0]["file"], "overview.png")
        self.assertEqual(proof["frames"][0]["water"]["publication"], "Dry")
        self.assertEqual(proof["verified_state"], "0123456789abcdef")
        self.assertEqual(self.native.call_count, 2)
        with self.assertRaises(SystemExit):
            self.capture()
        self.mock.assert_called_once()
        self.assertEqual(json.loads((self.out / "capture.json").read_bytes()), proof)

    def test_old_runtime_must_be_explicit_and_cannot_certify_water(self):
        self.change = lambda log: "\n".join(row for row in log.splitlines()
                                            if not row.startswith("WATER_FRAME"))
        with self.assertRaises(SystemExit):
            self.capture()
        self.out = self.root / "legacy"
        self.assertIsNone(self.capture("--allow-old-water-log")["frames"][0]["water"])

    def test_two_verified_views_and_actual_zone(self):
        self.water = 100
        self.add_kit()
        self.zones = 2
        proof = self.capture("--zone", "2", "--path-tracing", "--size", "960,540", "--look", "dusk",
                             "--camera", *"102 461 913 85 30 114 380 41".split(),
                             "--camera", "150,280,620,80,130,142,0,58")
        cmd = self.mock.call_args.args[0]
        self.assertEqual(cmd[cmd.index("--zone")+1], "2")
        self.assertEqual(proof["path_dispatch"]["stride"], "2")
        self.assertEqual(proof["kit_manifest_sha256"], cli.world_proof.fingerprint(self.kit))
        for i, row in enumerate(proof["frames"]):
            self.assertEqual(row["terrain"]["index"], str(i))
            self.assertEqual(row["water"], dict(index=i, generation=42, regions=3, publication="Optical(true)"))
            self.assertEqual(row["file"], f"view-{i+1:02d}.png")
            self.assertEqual(row["image_sha256"], cli.world_proof.fingerprint(self.out / row["file"]))
        self.assertEqual(len(proof["frames"]), 2)

    def test_reject_invalid_requests_and_changed_history_before_render(self):
        for args in [("--zone", "1"), ("--zone", "0"), ("--size", "959,540"),
                     ("--size", "4000,4000"), ("--camera", "0,1,4,0,7,4,100,50"),
                     ("--camera", "nan,0,0,1,1,2,3,44"), ("--camera", "0,1,4,2,7,4,0,95"),
                     ("--camera", "1,2,3"), ("--out", str(self.folder / "proof"))]:
            with self.subTest(args=args), self.assertRaises(SystemExit):
                self.capture(*args)
        self.plan.write_text("{}")
        with self.assertRaises(SystemExit):
            self.capture()
        self.mock.assert_not_called()

    def test_strict_kit_requires_exact_digest_once_before_frames(self):
        stamp = "f"*64
        marker = "WORLD_KIT loaded manifest_sha256="+stamp
        shot = "TERRAIN_FRAME index=0 ready=true"
        cap._kit_loaded(marker+"\n"+shot, stamp)
        for text in [shot, shot+"\n"+marker, marker+"\n"+marker+"\n"+shot,
                     marker+"x\n"+shot, marker+"\nworld-kit rejected\n"+shot,
                     "prefix "+marker+"\n"+shot]:
            with self.subTest(text=text), self.assertRaises(ValueError):
                cap._kit_loaded(text, stamp)

    def test_no_proof_on_fallback_or_stale_terrain(self):
        self.add_kit()
        for i, (old, new) in enumerate([
            ("WORLD_KIT loaded", "WORLD_KIT origin=[1,2,3]"), ("quality=3", "quality=1"),
            ("ready=true", "ready=false"), ("0000000000001a4f", "000000000000ffff"),
            ("[128, 96]", "[96, 128]"), ("index=0", "index=1"),
            (PT, "PT_LIGHT skipped=warmup"), ("CAPTURE complete", "incomplete"),
        ]):
            self.out = self.root / f"error{i}"
            self.change = lambda data: data.replace(old, new)
            with self.subTest(old=old), self.assertRaises(SystemExit):
                self.capture("--path-tracing", "--size", "960,540")
            self.assertTrue((self.out / "capture.log").is_file())
            self.assertFalse((self.out / "capture.json").exists())

    def test_postflight_rejects_map_changed_while_rendering(self):
        def change(log):
            self.scene.write_bytes(b"altered")
            return log
        self.change = change
        with self.assertRaises(SystemExit):
            self.capture()
        self.assertFalse((self.out / "capture.json").exists())


if __name__ == "__main__":
    unittest.main()
