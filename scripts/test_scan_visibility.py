"""Analytic and shipped-asset checks for the scan visibility bake."""
from pathlib import Path
import unittest

import numpy as np

if __package__:
    from . import scan_visibility as v
else:
    import scan_visibility as v


class Visibility(unittest.TestCase):
    def test_flat_and_covered_plane(self):
        # The same surface on each side of a rock shelf. Only the underside
        # of the upper plate and the top of the lower one face each other.
        side = 81
        x, y = np.meshgrid(*([np.linspace(-.5, .5, side)] * 2))
        plane = np.column_stack((x.ravel(), y.ravel(), np.zeros(x.size)))
        k = np.arange(x.size).reshape(x.shape)[:-1, :-1].ravel()
        faces = np.vstack([np.column_stack([k, k+1, k+side]),
                           np.column_stack([k+1, k+side+1, k+side])])
        n = np.tile([0., 0., 1.], (len(plane), 1))
        clear = v.sky_access(plane, n, faces, resolution=32, count=96)
        self.assertGreater(clear.min(), .96)
        double = np.vstack([plane, plane + [0., 0., .13]])
        f = np.vstack([faces, faces + len(plane)])
        cover = v.sky_access(double, np.vstack([n, n]), f, resolution=32, count=96)
        self.assertLess(cover[len(plane)//2], .16)
        self.assertGreater(cover[len(plane)+len(plane)//2], .96)
        self.assertTrue(((0 <= cover) & (cover <= 1)).all())

    def test_uv_vertex_order_seams_and_padding(self):
        # Reversed second triangle, unused left and right columns and a
        # degenerate triangle must not affect interpolation or fill.
        uv = np.array([[.25, 0.], [.75, 0.], [.75, 1.], [.25, 1.]])
        faces = np.array([[0, 1, 2], [0, 3, 2], [0, 1, 1]])
        a = v.unwrap(uv, faces, uv[:, 0], (7, 12))
        target = np.tile((np.arange(12) + .5) / 12, (7, 1))
        np.testing.assert_allclose(a, target.clip(3.5/12, 8.5/12))
        b = v.unwrap(uv, faces, uv[:, 1], (7, 12))
        np.testing.assert_allclose(b, np.repeat((np.arange(7)+.5)/7, 12).reshape(7, 12))

    def test_reject_invalid_geometry_or_empty_charts(self):
        points = np.zeros((3, 3))
        faces = np.array([[0, 1, 2]])
        with self.assertRaises(ValueError):
            v.sky_access(points, points, faces)
        with self.assertRaises(ValueError):
            v.sky_access(points+2., points+1., faces)
        with self.assertRaises(ValueError):
            v.unwrap(points[:, :2], faces, points[:, 0], (8, 8))

    def test_shipped_chip_has_no_large_black_ao_region(self):
        # The old red channel was zero in about a quarter of this quadrant.
        path = Path(__file__).resolve().parents[1] / "data/asset-studio/world/range-rocks-arm.rgba"
        arm = np.frombuffer(path.read_bytes(), np.uint8, count=1024**2*4).reshape(1024, 1024, 4)
        chip = arm[512:, 512:]
        self.assertLess((chip[:, :, 0] < 10).mean(), .005)
        self.assertGreater(np.std(chip[:, :, 0]), 8)
        self.assertTrue((chip[:, :, 1] >= 107).all())
        self.assertFalse(chip[:, :, 2].any())


if __name__ == "__main__":
    unittest.main()
