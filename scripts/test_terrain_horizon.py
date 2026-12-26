"""Analytic controls for exterior illumination, independent of Rust or a GPU."""
import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import numpy as np

if __package__:
    from . import terrain_horizon as hz, world_survey as ws, terrain_belt
else:
    import terrain_horizon as hz, world_survey as ws, terrain_belt


def fixture():
    flat = np.full((52, 74), 200., dtype="f")
    t = ws.Terrain(0xabcd, flat, np.full_like(flat, 7, dtype="u2"), np.zeros_like(flat, dtype="u2"),
                   np.zeros_like(flat, dtype="u2"), [])
    return t


class Horizon(unittest.TestCase):
    def test_flat_land_and_matching_sun_axis(self):
        # Azimuth zero means +Z, pi/2 means +X in look::sun_dir_at.
        h = fixture().height
        x = np.array([-.5],dtype="f")
        z = np.array([12.5],dtype="f")
        suns = ((.24,0.), (.24,math.pi/2))
        relief = hz.Relief(h,h,h)
        value = hz.integrate(relief,x,z,np.array([200.],dtype="f"),1.,16.,suns)[0]
        np.testing.assert_allclose(value,[1.,1.,1.,.5],atol=1.e-5)
        # Rays from outside must see the interior ridge, not just the belt.
        wall = h.copy()
        wall[:,3:6] = 540.
        relief = hz.Relief(wall,h,h)
        value = hz.integrate(relief,x,z,np.array([200.],dtype="f"),1.,16.,suns)[0]
        self.assertAlmostEqual(value[0],1.)
        self.assertAlmostEqual(value[1],0.)
        self.assertLess(value[2],.80)
        self.assertLess(value[3],.5)

    def test_corners_and_coarse_join(self):
        t = fixture()
        z,x = np.indices(t.height.shape)
        outer = 202.+np.rint(np.sin(x/4.)*32.+np.cos(z/7.)*38.)
        def recipe(*args):
            return dict(ws.ecological_fields(*args),hinterland=outer, bake_horizon=True)
        a = ws.compile_layers(t, recipe=recipe)
        self.assertEqual(a.shape,(16,*t.height.shape,4))
        np.testing.assert_array_equal(a[:14],ws.compile_layers(t,recipe=lambda *args:dict(ws.ecological_fields(*args),hinterland=outer)))
        self.assertEqual(ws.HEADER.unpack_from(ws.encode(t,a))[:5],(b"RTSVGS06",1184,832,16,16))
        nz,nx = t.height.shape
        rows = nz//4
        sides = a[15,:4*rows].reshape(4,rows,nx,4)
        for i,k,j,l in [(0,0,2,0),(0,-1,3,0),(1,0,2,-1),(1,-1,3,-1)]:
            np.testing.assert_array_equal(sides[i,:,k],sides[j,:,l])
        v,u = np.indices((4,nx))
        px,pz = terrain_belt.coordinates((v+1)*rows-1,u,nz,nx)
        for k in range(4):
            far = hz.sample(a[14,:,:,k].astype("f"),(.4+.2*px)*nx-.5,(.4+.2*pz)*nz-.5)
            np.testing.assert_allclose(sides[:,-1,:,k],far,atol=1.01)
        with self.assertRaises(ValueError):
            ws.encode(t,a[:-1])
        with self.assertRaises(ValueError):
            hz.encode(np.zeros_like(a[:14]),16.,ws.SUNS)

    def test_every_rim_vertex_and_corner_is_checked_even_for_one_bad_byte(self):
        terrain = fixture()
        def recipe(*args):
            return dict(ws.ecological_fields(*args), hinterland=terrain.height, bake_horizon=True)

        layers = ws.compile_layers(terrain, recipe=recipe)
        nz, nx = terrain.height.shape
        rows = nz//4
        stats = hz.audit_seams(layers)
        self.assertEqual(stats["rim_vertices"], 4*nx)
        self.assertEqual(stats["corner_pairs"], 4*rows)
        for channel in range(4):
            for plane, row, col, reason in (
                (13, 2*rows+3, -1, "corner"),
                (15, rows+5, 0, "corner"),
                (15, 3*rows-1, nx//2, "outer rim"),
            ):
                damaged = layers.copy()
                damaged[plane, row, col, channel] ^= 16
                with self.subTest(plane=plane, channel=channel, vertex=(row, col)):
                    with self.assertRaisesRegex(ValueError, reason):
                        ws.encode(terrain, damaged)
        damaged = layers.copy()
        damaged[13, rows-1, 5, 0] += 1
        with self.assertRaisesRegex(ValueError, "height mismatch at outer rim"):
            hz.audit_seams(damaged)

        with TemporaryDirectory() as tmp:
            out = Path(tmp)
            scene = out / "fixture.ron"
            scene.write_text("fixture", encoding="utf-8")
            ws.diagnostics(out, scene, terrain, ws.encode(terrain, layers), layers, ws.SUNS)
            report = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
            self.assertEqual(report["exterior_seams"], stats)
            self.assertEqual(report["out_step_dm"], 5 * ws.PITCH)
            page = (out / "index.html").read_text(encoding="utf-8")
            for name in (*hz.FIELDS[0], *hz.FIELDS[1]):
                self.assertIn(name, report["fields"])
                self.assertTrue((out / (name + ".png")).is_file())
                self.assertIn(name + ":", page)

    def test_unoccluded_tilt_does_not_block_its_own_sky(self):
        class Plane:
            n = 20
            def at(self,x,z):
                return 120.+16.*(.42*x-.16*z)
        x,z = np.indices((3,4),dtype="f")
        a = hz.integrate(Plane(),x,z,Plane().at(x,z),1.,16.,ws.SUNS)
        np.testing.assert_allclose(a[...,2],1.,atol=1.e-5)
        np.testing.assert_allclose(a[...,3],.5,atol=1.e-5)


if __name__ == "__main__":
    unittest.main()
