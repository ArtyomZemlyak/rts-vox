"""Fixture-only tests for cross-build and cross-camera contamination."""
from copy import deepcopy
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

if __package__:
    from . import range_review as review
else:
    import range_review as review


class ReviewInputs(unittest.TestCase):
    def test_native_contacts_are_a_matched_pair(self):
        if __package__:
            from . import water_contact as c
        else:
            import water_contact as c
        with TemporaryDirectory() as tmp, patch.object(c, "analyze") as measure:
            root = Path(tmp)
            (root/"index.html").write_bytes(b"native")
            inputs = {"engine": "ae", "field": "bc"}
            data = dict(inputs=inputs, size=list(c.SIZE), fps=c.RATE, first=c.FIRST,
                        end=c.END, samples=c.N, threshold=12, row_split=336,
                        page=review.fingerprint(root/"index.html"), trials={})
            rows = {k: [{"upper_changed": int(k == "ring")}]*c.N for k in c.METHODS}
            measure.return_value = rows
            for name, (_,cell,pose) in c.TESTS.items():
                movies = {}
                x,y,z = cell
                for mode in c.METHODS:
                    folder = root/name/mode
                    folder.mkdir(parents=True)
                    (folder/"capture.log").write_text(
                        f"WATER_CONTACT mode={mode} pos={[x+.5, y, z+.5]}\nCAPTURE complete")
                    movie = root/name/f"{mode}.mp4"
                    movie.write_bytes(mode.encode())
                    movies[mode] = review.fingerprint(movie)
                    for i in c.MARKS:
                        (folder/f"{i:04}.preview.jpg").write_bytes(b"preview")
                data["trials"][name] = dict(cell=cell,pose=pose,rows=rows,movies=movies)
            path = root/"results.json"
            path.write_text(json.dumps(data))
            result = review.check_contact(root, inputs)
            self.assertEqual((result["ring"],result["flux"]), (1,0))
            self.assertEqual(measure.call_count, 2)
            with self.assertRaises(ValueError):
                review.check_contact(root, dict(inputs,engine="aa"))
            for name, (_,cell,_) in c.TESTS.items():
                x,y,z = cell
                log = root/name/"capture.log"
                log.write_text(f"WATER_CONTACT mode=pair pos={[x+.5, y, z+.5]}\nCAPTURE complete: 144 images")
                data["trials"][name]["paired_log"] = review.fingerprint(log)
            path.write_text(json.dumps(data))
            self.assertEqual(review.check_contact(root, inputs), result)
            original = log.read_text()
            for stale in (original.replace("144","72"), original.replace("pair","ring")):
                log.write_text(stale)
                data["trials"][name]["paired_log"] = review.fingerprint(log)
                path.write_text(json.dumps(data))
                with self.assertRaises(ValueError):
                    review.check_contact(root, inputs)
            log.write_text(original)
            with self.assertRaises(ValueError):
                review.check_contact(root, inputs)
            data["trials"][name]["paired_log"] = review.fingerprint(log)
            path.write_text(json.dumps(data))
            measure.return_value = {"different": []}
            with self.assertRaises(ValueError):
                review.check_contact(root, inputs)
            measure.return_value = rows
            data["trials"].pop("split")
            path.write_text(json.dumps(data))
            with self.assertRaises(ValueError):
                review.check_contact(root, inputs)

    def test_water_matches_page_sky_and_exact_scene(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/"index.html").write_bytes(b"water")
            names = ("water_lab.html", "water_lab.frag", "water_waves.js",
                     "range-earth-color.ktx2", "range-earth-normal.ktx2", "range-sky.bin")
            data = dict(scene="abc", key="123", cells=100,
                        inputs={n: "sha" for n in names}, page="sha",
                        basins=[dict(litres=20, wet=15) for _ in range(5)])
            path = root/"water.json"
            path.write_text(json.dumps(data))
            with patch.object(review, "fingerprint", return_value="sha"):
                self.assertEqual(review.check_water(root, "abc", "123")["cells"], 100)
                for scene, key in [("def", "123"), ("abc", "456")]:
                    with self.assertRaises(ValueError):
                        review.check_water(root, scene, key)
                for change in (dict(cells=99), dict(inputs={}), dict(page="old"),
                               dict(inputs={**data["inputs"], "range-sky.bin": "old"})):
                    path.write_text(json.dumps({**data, **change}))
                    with self.assertRaises(ValueError):
                        review.check_water(root, "abc", "123")

    def test_action_includes_last_exposure_and_rejects_stale_frames(self):
        from hashlib import sha256
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            stage = root/"action"
            stage.mkdir()
            (stage/"index.html").write_bytes(b"output")
            mode = dict(changing=3, changing_mae=2., earlier_share=0.)
            rows = [dict(tick=t, changing=1, changing_error=2., previous_preferred=0) for t in (2,3,4)]
            combat = dict(count=4)
            seq = {}
            for key, path in [("spatial", root/"film"), ("temporal", stage/"history"), ("high",stage/"high")]:
                folder = path/"battle"
                folder.mkdir(parents=True)
                chain = sha256()
                for n in range(1,5):
                    frame = folder/f"{n:04}.png"
                    frame.write_bytes(f"{key}{n}".encode())
                    chain.update(bytes.fromhex(review.fingerprint(frame)))
                seq[key] = chain.hexdigest()
            report = dict(inputs={"blast":"aa"}, page=review.fingerprint(stage/"index.html"),
                          combat=combat, sequence_sha256=seq,
                          settings=dict(block_size=4, reference_scale=2, change_above=24,
                                        stable_at_most=1, preference_margin=3, skip_first_tick=True),
                          results=dict(spatial=mode, temporal=mode),
                          rows=dict(spatial=rows, temporal=rows))
            (stage/"motion.json").write_text(json.dumps(report))
            with patch.object(review, "validate_clip", return_value=combat):
                self.assertEqual(review.check_action(root,report["inputs"]), report["results"])
                broken = deepcopy(report)
                broken["rows"]["spatial"] = rows[:-1]
                (stage/"motion.json").write_text(json.dumps(broken))
                with self.assertRaisesRegex(ValueError, "spatial ticks"):
                    review.check_action(root,report["inputs"])
                (stage/"motion.json").write_text(json.dumps(report))
                (stage/"history/battle/0004.png").write_bytes(b"stale")
                with self.assertRaisesRegex(ValueError, "temporal sequence"):
                    review.check_action(root,report["inputs"])

    def setUp(self):
        self.size = (1920, 1080)
        self.info = dict(Scenario="world-battle", BinarySha256="FB",
                         RequestedWindow=list(self.size),
                         InputHashes=[dict(Path="profile-scene", Sha256="AE")],
                         WorldView=dict(Zone=7, Camera=None, Look="golden", Model="mesh", AA="spatial"),
                         Arguments=["--ai-vs-ai", "--start-battle", "--profile-background"])
        self.tested = dict(valid_for_comparison=True, measured_steps=20, state_hash="test",
                           actual_adapter='PROFILE adapter_name="Test adapter" adapter_backend=Vulkan',
                           actual_render_context=dict(initial="physical_size: [1920, 1080], camera_sweep: false"),
                           frame_ms=dict(samples=100, mean=10., p99=12., max=13.),
                           meets_simulation_rate=True, realtime_ratio=1.)

    def check(self, key="zone7", data=None, info=None):
        return review.check_profile(data or self.tested, info or self.info,
                                    key, self.size, "fb", "ae")

    def test_timeline_assigns_intervals_to_the_update_at_their_start(self):
        def row(tick, ms, dt, waves):
            return dict(tick=str(tick), frame_start_ns=str(ms*10**6),
                        observed_frame_ms=str(dt), live_waves=str(waves))
        rows = [row(0,0,"",0), row(1,10,10,2), row(1,74,64,1), row(3,84,10,0), row(4,100,16,0)]
        p = dict(frames=4, fps=40, longest=64., ticks=4)
        result = review.frame_timeline(rows, p)
        self.assertEqual(result["by_tick"], [[10.,1,0], [64.,2,2], None, [16.,1,0], None])
        self.assertEqual(result["over_50"], 1)
        self.assertEqual(result["within_budget"], 75.)
        with self.assertRaises(ValueError):
            review.frame_timeline(rows, {**p, "fps": 45})
        rows[1]["observed_frame_ms"] = "27"
        with self.assertRaises(ValueError):
            review.frame_timeline(rows, p)

    def test_require_matched_build_scene_camera_and_render_context(self):
        self.assertEqual(self.check()["fps"], 100)
        for override in [dict(Scenario="paused"), dict(BinarySha256="0a"), dict(InputHashes=[]),
                         dict(RequestedWindow=[1280,720]),
                         dict(Arguments=self.info["Arguments"]+["--paused"])]:
            with self.subTest(override=override), self.assertRaises(ValueError):
                self.check(info={**self.info, **override})
        for item in [dict(valid_for_comparison=False), dict(state_hash=""), dict(measured_steps=0),
                     dict(actual_render_context=dict(initial="physical_size: [960, 540]")),
                     dict(frame_ms=dict(samples=10, mean=float("nan"), p99=17., max=18.))]:
            with self.subTest(item=item), self.assertRaises(ValueError):
                self.check(data={**self.tested, **item})
        for key, value in [("AA","temporal"), ("Look","dusk"), ("Zone",1), ("Camera","0")]:
            other = deepcopy(self.info)
            other["WorldView"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.check(info=other)

    def test_frontline_does_not_pass_for_a_regular_deployment(self):
        with self.assertRaises(ValueError):
            self.check("front")
        pose = review.VIEWS["live"][1]
        self.info["WorldView"].update(Zone=0, Camera=",".join(map(str, pose[:7])), Fov="41")
        self.assertEqual(self.check("front")["id"], "front-1080")
        with self.assertRaises(ValueError):
            self.check()
        self.info["WorldView"]["Fov"] = "75"
        with self.assertRaises(ValueError):
            self.check("front")

    def test_profile_pair_must_reach_identical_simulation_state(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            for size in review.SIZES.values():
                base = root/f"zone7-{size[1]}"
                base.mkdir()
                (base/"world-battle.analysis.md").write_bytes(b"fixture")
                self.info["RequestedWindow"] = list(size)
                self.tested["actual_render_context"]["initial"] = f"physical_size: {list(size)}, camera_sweep: false"
                self.tested["state_hash"] = str(size[1])
                for name, value in [("manifest", self.info), ("analysis", self.tested)]:
                    (base/f"world-battle.{name}.json").write_text(json.dumps(value), encoding="utf-8-sig")
            with self.assertRaisesRegex(ValueError, "different simulation states"):
                review.profiles(root, "fb", {"zone7": "ae"})

    def test_offline_page_escapes_data_and_verify_never_repairs_files(self):
        with TemporaryDirectory() as tmp, patch.object(review, "assemble", return_value={"GPU": "</script>"}):
            root = Path(tmp)
            page = root/"index.html"
            review.build(root, Path("mock"))
            self.assertIn(b"\\u003c/script>", page.read_bytes())
            review.build(root, Path("mock"), verify=True)
            page.write_bytes(b"stale")
            with self.assertRaisesRegex(ValueError, "stale"):
                review.build(root, Path("mock"), verify=True)
            self.assertEqual(page.read_bytes(), b"stale")
