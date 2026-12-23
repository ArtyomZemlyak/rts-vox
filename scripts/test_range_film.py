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
