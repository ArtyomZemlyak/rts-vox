"""Camera continuity, file completeness and event matching without the GPU."""
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

if __package__:
    from . import range_film as film
else:
    import range_film as film


class FilmTests(unittest.TestCase):
    def test_authored_cameras_keep_moving_and_fit_in_windows_env(self):
        for _, sec, a, b in film.RAILS.values():
            route = film.path(a, b, sec*30)
            points = list(route.values())
            self.assertEqual(len(route), sec*30)
            self.assertEqual(points[0], (*a[:6],0,a[-1]))
            self.assertEqual(points[-1], (*b[:6],0,b[-1]))
            self.assertEqual(len(set(points)), len(points))
            speed = [math.dist(x[:3], y[:3]) for x,y in zip(points, points[1:])]
            self.assertLess(max(speed)/min(speed), 2)
            self.assertLess(len("|".join(",".join(map(str,p)) for p in points)), 32000)
        with self.assertRaises(ValueError):
            film.path(a, b, 1)
        with self.assertRaises(ValueError):
            film.path(a, (*b[:-1], float("nan")), 7)

    def test_event_ticks_ignore_non_battle_and_misaligned_markers(self):
        log = ("FX_SHOT 00-ready frame=44 tick=44 seconds=2.2\n"
               "FX_SHOT 01-aim frame=45 tick=44 seconds=2.2\n"
               "FX_SHOT 06-smoke frame=134 tick=134 seconds=6.7\n"
               "FX_SHOT 08-skip frame=140 tick=140 seconds=7.0\n")
        self.assertEqual(film.events(log), {"00-ready":44, "06-smoke":134})

    def test_invalid_film_cannot_launch_encoder_or_overwrite_previous_video(self):
        with TemporaryDirectory() as td:
            out = Path(td)/"test.mp4"
            out.write_bytes(b"previous")
            with self.assertRaises(ValueError):
                film.encode("invalid", out, [], 30, (1920,1080))
            self.assertEqual(out.read_bytes(), b"previous")

    def test_recording_requires_both_authoritative_states_at_exact_ticks(self):
        plan = dict(ticks=45, start="1123456789012345", end="2123456789012345")
        a = "REPLAY_STATE start tick=0 hash=1123456789012345"
        b = "REPLAY_STATE frame=45 tick=45 hash=2123456789012345"
        log = f"{a}\nCAPTURE first removal\n{b}\nCLOCK realtime=false\n"
        self.assertEqual(film.verify_replay_state(log, plan), [a,b])
        for bad in [log.replace("tick=45","tick=46"), log.replace("frame=45","frame=44"),
                    log.replace("2123456","0123456"), log.replace(a,""), log+f"{b}\n",
                    log.replace(a,b), f"{b}\n{a}", ""]:
            with self.assertRaisesRegex(ValueError, "state mismatch"):
                film.verify_replay_state(bad, plan)

    def test_damage_cases_keep_the_camera_and_prefix_of_the_matching_replay(self):
        with TemporaryDirectory() as td:
            root = Path(td)
            (root/"start.bin").write_bytes(b"synthetic")
            plans = {}
            for name in ("blast", "annihilation", "open", "walk", "shin", "salvo"):
                n = 92 if name in ("walk","shin") else 110 if name=="salvo" else 45
                last = n+320 if n==45 else n
                (root/"verified.txt").write_text(
                    f"case {name.title()}\nrate 20\nstart a123456789012345\n"
                    f"frame {n} f123456789012345\nfinal {last} f123456789012345\n",
                    encoding="utf-8")
                (root/"ticks.csv").write_text("tick\n"+"".join(f"{i}\n" for i in range(last+1)),
                                               encoding="utf-8")
                p = plans[name] = film.fixture_plan(root)
                self.assertEqual(p["ticks"], n)
                self.assertEqual(p["weapon"], "anni" if name == "annihilation" else "shell")
                self.assertEqual(len(p["inputs"]), 3)
                self.assertEqual(set(p["inputs"]), {"verified.txt","ticks.csv","start.bin"})
                self.assertEqual(p["framing"], "detail")
                for name_view, pose in [
                    ("opening", [5725.439,961.393,2706.433,5563.439,269.393,3816.433,590.256,40]),
                    ("command", [5838.803,1481.938,1849.68,5560,291,3760,1416.615,40]),
                ]:
                    self.assertEqual(film.fixture_plan(root, name_view),
                                     dict(p, framing=name_view, camera=pose))
                with self.assertRaisesRegex(ValueError, "framing"):
                    film.fixture_plan(root, "bad")
            self.assertEqual(plans["walk"]["camera"], plans["shin"]["camera"])
            self.assertEqual(plans["blast"]["camera"], plans["annihilation"]["camera"])
            self.assertNotEqual(plans["walk"]["camera"], plans["blast"]["camera"])

    def test_ridge_frames_follow_the_high_cut_and_have_no_drive_suffix(self):
        with TemporaryDirectory() as td:
            root = Path(td)
            (root/"start.bin").write_bytes(b"synthetic")
            proof = ("case Ridge\nrate 20\nstart a123456789012345\n"
                     "frame 6 c123456789012345\nfinal 6 c123456789012345\n")
            (root/"verified.txt").write_text(proof, encoding="utf-8")
            (root/"ticks.csv").write_text("tick\n"+"".join(f"{i}\n" for i in range(7)), encoding="utf-8")
            for name, span in [("detail",247), ("opening",590.256), ("command",1416.615)]:
                plan = film.fixture_plan(root, name)
                self.assertEqual((plan["weapon"], plan["ticks"]), ("anni",6))
                self.assertEqual(plan["camera"][3:], [6440,513,7960,span,40])
            (root/"verified.txt").write_text(proof.replace("final 6","final 326"), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "duration"):
                film.fixture_plan(root)

    def test_a_missing_tick_or_a_mismatched_hash_stops_the_film_before_capture(self):
        from unittest.mock import patch
        with TemporaryDirectory() as td:
            root = Path(td)
            (root/"start.bin").write_bytes(b"synthetic")
            proof = "case Walk\nrate 20\nstart a123456789012345\nframe 92 c123456789012345\nfinal 92 c123456789012345\n"
            rows = "tick\n"+"".join(f"{i}\n" for i in range(93))
            with patch.object(film, "capture_scene") as run:
                for text, ticks in [
                    (proof.replace("Walk","Other"),rows),
                    (proof.replace("20","30"),rows),
                    (proof.replace("final 92 c","final 92 d"),rows),
                    (proof.replace("frame 92","frame 90"),rows),
                    (proof,rows.replace("34\n","33\n")),
                    (proof,rows.replace("34\n","")),
                ]:
                    (root/"verified.txt").write_text(text, encoding="utf-8")
                    (root/"ticks.csv").write_text(ticks, encoding="utf-8")
                    with self.assertRaises(ValueError):
                        film.replay_fixture(root, root/"game", root, "golden", "spatial", (1600,900), None)
                run.assert_not_called()
