"""Cross-check exported liquid against the authored terrain and units."""

import base64
import struct
import unittest
from unittest.mock import patch
import zlib

import numpy as np

from scripts import water_lab as lab


def binary(cells, units=4096):
    return struct.pack("<8sQ4I", b"RTSWATR1", 71, 100, 40, 100, units) + b"".join(
        struct.pack("<4I", *cell) for cell in cells
    )


class Study(unittest.TestCase):
    def setUp(self):
        self.raw = binary([(22, 8, 24, 4096), (22, 9, 24, 4096), (23, 9, 24, 4096)])
        self.cells = lab.water(self.raw, 71)

    def test_header_bounds_and_contents(self):
        for raw in [self.raw[:30], self.raw[:-1], self.raw[:32], b"X"+self.raw[1:],
                    self.raw+self.raw[-16:], binary([(26, 40, 20, 4096)]),
                    binary([(99, 39, 101, 4096)]), binary([(12, 12, 23, 3000)]),
                    binary([(12, 12, 23, 0)], units=0)]:
            with self.subTest(length=len(raw)), self.assertRaises(ValueError):
                lab.water(raw, 71)
        with self.assertRaises(ValueError):
            lab.water(self.raw, 72)
        np.testing.assert_equal(self.cells[:, 1], [8, 9, 9])

    def basins(self, cells, maximum=2):
        def surface(_, x, z):
            return {(22, 24): 8, (23, 24): 9}.get((x, z), 11)

        with (patch.object(lab, "TITLES", ["Pool"]),
              patch.object(lab.pg, "BASINS", [((19, 20, 26, 27), 10, [maximum])]),
              patch.object(lab.pg, "surface_y", surface)):
            return list(lab.sample_basins("", cells))

    def test_columns(self):
        b, = self.basins(self.cells)
        self.assertEqual((b["litres"], b["max_dm"], b["wet"]), (3, 2, 2))
        d = np.frombuffer(zlib.decompress(base64.b64decode(b["depth"])), "u1")
        deep = np.unravel_index(d.argmax(), (b["nz"], b["nx"]))
        self.assertEqual(list(deep[::-1]), b["deep"])
        self.assertEqual((deep[1]+b["x"], deep[0]+b["z"]), (22, 24))
        self.assertEqual(d.sum(), 3)
        self.assertEqual((b["nx"], b["nz"]), (35, 35))
        self.assertGreater(d.reshape(b["nz"], b["nx"])[tuple(b["rim"][::-1])], 0)

    def test_no_holes_or_stray_cells(self):
        for c in [self.cells[:2], self.cells[1:], self.cells[:0],
                  np.vstack([self.cells, [2, 9, 2]]),
                  np.vstack([self.cells, [22, 10, 24]])]:
            with self.assertRaises(ValueError):
                self.basins(c)
        gap = self.cells.copy()
        gap[0, 1] = 7
        with self.assertRaises(ValueError):
            self.basins(gap)
        with self.assertRaises(ValueError):
            self.basins(self.cells, 3)


if __name__ == "__main__":
    unittest.main()
