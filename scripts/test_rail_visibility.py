"""Sight lines on the published RSH1 surfaces. Run from the repository root
with python -B scripts/test_rail_visibility.py after a stock export.
"""
from pathlib import Path
import sys
import unittest

import numpy as np

SCRIPTS = str(Path(__file__).resolve().parent)
if SCRIPTS not in sys.path:
    sys.path.insert(0, SCRIPTS)

from rail_finish import ROOT, bounds
from rail_review import mounted_bogie
from rail_sculpt import SCALE, LEFT_FAN, RIGHT_FAN, REAR, FRONT, TREAD_A, TREAD_B, read


def surface(name, axes, sign=1, mount=None):
    """Nearest outward face at each sample, with a right-handed view basis."""
    vertices, faces = read((ROOT / (name+".rsh")).read_bytes())
    points = mounted_bogie(vertices, mount)[0] if mount else vertices["position"] / SCALE
    p = points[:, axes] * [1, 1, sign]
    a, b, c = np.moveaxis(p[faces], 1, 0)
    u, v = b-a, c-a
    det = u[:, 0]*v[:, 1] - u[:, 1]*v[:, 0]
    valid = det*sign > 1.e-8
    origin, du, dv, area = a[valid], u[valid], v[valid], det[valid]
    first = faces[valid, 0]

    def sample(x, y):
        dx, dy = x-origin[:, 0], y-origin[:, 1]
        i = (dv[:, 1]*dx-dv[:, 0]*dy)/area
        j = (du[:, 0]*dy-du[:, 1]*dx)/area
        hit = (i >= 0) & (j >= 0) & (i+j <= 1)
        if not hit.any():
            raise AssertionError(f"{name} hole at {(x, y)} along {axes[2]} from {sign}")
        depth = origin[:, 2] + i*du[:, 2] + j*dv[:, 2]
        return vertices[first[np.where(hit, depth, -np.inf).argmax()]]
    return sample


class StockSightLines(unittest.TestCase):
    def test_fixed_journal_is_round_after_mounting(self):
        vertices, _ = read((ROOT / "Bogie.rsh").read_bytes())
        for mount in (6, 7, 8):
            p, normal = mounted_bogie(vertices, mount)
            q = mounted_bogie(vertices, mount, registration=True)
            k = 1-2/mount
            q[:, 1] += 2*np.maximum(0., 1-q[:, 1]/mount)
            np.testing.assert_allclose(q, p, atol=2.e-6)
            np.testing.assert_allclose(np.linalg.norm(normal, axis=1), 1., atol=2.e-6)
            for group, axis in ((REAR, -6.), (FRONT, 6.)):
                for side in (-1, 1):
                    # Isolate the back rim of the 462 mm fixed bearing.
                    rim = p[(vertices["group"] == group) &
                            (vertices["position"][:, 2] == side*round(14.2*SCALE)), :2]
                    self.assertGreaterEqual(len(rim), 16)
                    diameter = np.ptp(rim, axis=0)
                    self.assertAlmostEqual(diameter[0]/diameter[1], 1., places=4)
                    np.testing.assert_allclose(diameter, 4.62*k, atol=.001)
                    np.testing.assert_allclose((rim.max(0)+rim.min(0))*.5,
                                               [axis, 2+4.5*k], atol=.001)

    def test_rotors_visible_from_above(self):
        top = surface("RailLoco", (2, 0, 1))
        for x, group in ((46.5, LEFT_FAN), (67.5, RIGHT_FAN)):
            angles = (np.arange(72)+.27)*np.pi/36
            count = sum(top(.5+5*np.cos(a), x+5*np.sin(a))["group"] == group
                        for a in angles)
            self.assertGreaterEqual(count, 8, f"obstructed rotor at {x}")

    def test_witness_visible_below_both_bearings(self):
        for mount in (6, 7, 8):
            for side in (-1, 1):
                sample = surface("Bogie", (0, 1, 2), side, mount)
                for x, group in ((-6., TREAD_A), (6., TREAD_B)):
                    k = 1-2/mount
                    phase = np.deg2rad(np.copysign(20., x))
                    for off, material in ((-.46, "gold"), (.31, "frost")):
                        dx = off*np.cos(phase)+3.28*np.sin(phase)
                        dy = off*np.sin(phase)-3.28*np.cos(phase)
                        hit = sample(x+k*dx, 2+k*(4.5+dy))
                        self.assertEqual(hit["group"], group, (mount, side, x))
                        u, v, w, h = bounds(material)
                        a, b = hit["uv"] * (2048./65535.)
                        self.assertTrue(u-1 <= a <= u+w+1 and v-1 <= b <= v+h+1,
                                        (mount, side, x, material, "mark obscured"))

    def test_turning_profile_and_rail_contact_at_all_mounts(self):
        vertices, faces = read((ROOT / "Bogie.rsh").read_bytes())
        # Per bogie before the redesign, with the live 64-byte PBR layout.
        self.assertLessEqual(len(faces), 9544)
        self.assertLessEqual(64*len(vertices) + 12*len(faces), 64*16122 + 12*9544)
        angles = np.deg2rad(np.arange(360))
        vertical = np.stack([np.sin(angles), np.cos(angles)])
        for mount in (6, 7, 8):
            k = 1-2/mount
            p, _ = mounted_bogie(vertices, mount)
            for group, axis in ((TREAD_A, -6.), (TREAD_B, 6.)):
                for side in (-1, 1):
                    for depth, radius in ((7.8, 4.49), (12.05, 4.43)):
                        strip = p[(vertices["group"] == group) &
                                  (vertices["position"][:, 2] == side*round(depth*SCALE)), :2]
                        local = strip-[axis, 2+4.5*k]
                        # Rotating the wheel by -distance/radius is equivalent
                        # to rotating the support direction about its pivot.
                        support = -(local @ vertical).min(axis=0)
                        self.assertAlmostEqual(support[0], radius*k, delta=.001)
                        self.assertLessEqual(support.max(), (radius+.004)*k)
                        self.assertGreaterEqual(support.min(), (radius-.022)*k)
                        if depth == 7.8:
                            self.assertAlmostEqual(strip[:, 1].min(), 2+.01*k, delta=.001)

    def test_visor_wraps_around_nose(self):
        front = surface("RailLoco", (1, 2, 0))
        u, v, w, h = bounds("ice")
        for offset in (2.5, 8.62, 11.94):
            for side in (-1, 1):
                hit = front(29.49, side*offset)
                a, b = hit["uv"] * (2048./65535.)
                self.assertTrue(u-1 <= a <= u+w+1 and v-1 <= b <= v+h+1,
                                (side, offset, "visor obscured"))


if __name__ == "__main__":
    unittest.main()
