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
