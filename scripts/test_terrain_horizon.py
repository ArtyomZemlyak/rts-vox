"""Analytic controls for exterior illumination, independent of Rust or a GPU."""
import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import numpy as np

if __package__:
    from . import terrain_horizon as hz, world_survey as ws, terrain_belt, range_escarpments as rock
else:
    import terrain_horizon as hz, world_survey as ws, terrain_belt, range_escarpments as rock


def fixture():
    flat = np.full((52, 74), 200., dtype="f")
    t = ws.Terrain(0xabcd, flat, np.full_like(flat, 7, dtype="u2"), np.zeros_like(flat, dtype="u2"),
                   np.zeros_like(flat, dtype="u2"), [])
    return t


class Horizon(unittest.TestCase):
    def test_sun_and_terrain_exchange_use_the_far_side_of_each_edge(self):
        height = np.full((64,64),272.,dtype='f')
        suns = ((math.radians(26.),math.pi/2),(.42,math.pi))
        x = np.indices(height.shape)[1]
        for raised in (False,True):
            outer = height+np.where((x>40)&raised,530.,0.)
            profile = hz.Surroundings(height,ws.outer_relief(outer,height.shape),
                                       terrain_belt.encode(outer,height.shape,16),16)
            gold,dusk = [profile.sun(*s) for s in suns]
            transfer = ws.terrain_light.transfer(height, np.full(height.shape,6),
                                         np.zeros_like(height,dtype=bool),16,suns,
                                         (gold,dusk),surroundings=profile)
            sky = transfer[0,...,3]
            np.testing.assert_allclose(sky+profile.excluded/profile.total,1.,atol=2.e-6)
            np.testing.assert_allclose(dusk,1.)
            if not raised:
                np.testing.assert_allclose(sky,1.)
                np.testing.assert_allclose(gold,1.)
                self.assertEqual(float(np.max(transfer[...,:3])),0.)
                continue
            self.assertGreater(float(sky[:,0].mean()),float(sky[:,-1].mean())+.10)
            np.testing.assert_array_equal(gold[:,-1],0.)
            np.testing.assert_array_equal(gold[:,0],1.)
            self.assertLess(float(transfer[1,:,-4,3].mean()),.49)
            planes = np.zeros((16,64,64,4),dtype='u1')
            planes[0,...,2:] = [16,1]
            planes[[11,13],...,:2] = [16,1]
            planes[[11,13],...,2:] = 128
            planes[14:16,...] = 255
            profile.reflect(planes,suns)
            self.assertGreater(int(np.max(planes[8:11,...,:3])),0)

    def test_diagonal_sun_does_not_extrude_the_last_column_into_an_invisible_wall(self):
        flat = np.full((64,64),272.,dtype='f')
        ridge = flat.copy()
        ridge[40:,63] += 428.
        raw = ws.outer_relief(flat,flat.shape)
        belt = terrain_belt.encode(flat,flat.shape,16)
        rays = hz.Surroundings(ridge,raw,belt,16)
        sun = (.42,math.pi/4)
        legacy = ws.exposure(ridge,(sun,sun))[1]
        self.assertEqual(float(legacy[31,62]),0.)
        image = rays.sun(*sun)
        self.assertEqual(float(image[31,62]),1.)
        self.assertEqual(float(image[42,62]),0.)

    def test_snow_fills_cold_shelves_and_leaves_sheer_walls_exposed(self):
        normal = np.uint8([[[127,127],[255,127],[127,127],[127,127]]])
        horizon = np.uint8([[[255,255,255,127]]*4])
        cover = hz.ice_share(normal,horizon,np.float32([[2000,2000,-4300,0]]))
        self.assertGreater(float(cover[0,0]),.95)
        self.assertEqual(float(cover[0,1]),0.)
        self.assertEqual(float(cover[0,2]),0.)
        self.assertTrue(0.<cover[0,3]<1.)

    def test_isolated_crests_keep_diagonal_rock_beds_and_broad_mesas(self):
        field = np.zeros((151, 151), dtype='f')
        field[74, 75] = 900.
        field[12, 14] = 700.
        field[14, 17:19] = [680., 700.]
        field[29:31, 31:33] = 460.
        field[21, 21] = field[22, 22] = field[23, 23] = 765.
        before = field.copy()
        cuts = rock.unsupported_tips(field, 80., 400.)
        np.testing.assert_array_equal(field, before)
        self.assertEqual(cuts[74, 75], 0.)
        self.assertGreater(cuts[12, 14], 650.)
        self.assertTrue(np.all(cuts[14, 17:19] > 640.))
        self.assertTrue(np.all(cuts[29:31, 31:33] == 0.))
        self.assertEqual(cuts[22, 22], 0.)
        z, x = np.indices(field.shape, dtype='f')
        plane = x * 28. + z * 19.
        self.assertFalse(np.any(rock.unsupported_tips(plane, 80., 400.)))

    def test_eastern_skyline_preserves_the_rim_and_never_repeats_the_source(self):
        # Linear gradient source makes swapped axes, reflection or wrap visible.
        zz, xx = np.indices((625, 625), dtype=np.float32)
        uplift = 55.0 + 0.3*xx + 0.6*zz
        ledges = np.full_like(uplift, 4.)
        x = np.array([10001., 12000., -10000., 20000., 47000., 20000.])
        z = np.array([6500., 12000., -8000., 18000., 45000., -9000.])
        run = np.hypot(np.maximum(0., np.abs(x-5000.)-5000.),
                       np.maximum(0., np.abs(z-5000.)-5000.))
        ground = np.array([3., 40., 1000., 900., 1300., 650.])
        before = ground.copy()
        after = rock.eastern_basin(x, z, run, ground, uplift, ledges)
        np.testing.assert_array_equal(ground, before)
        fixed = [0, 1, 2, 4, 5]
        np.testing.assert_array_equal(after[fixed], before[fixed])
        # Along and across the axis of the valley at (2000 m, 1800 m).
        i = 370. + .004*19851. - .019*53.
        j = 121. + .0148*19851. + .00094*53.
        target = 4.8*(.3*i + .6*j) + 1.4*4.
        self.assertAlmostEqual(after[3], 0.02*ground[3]+0.98*target, places=3)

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

    def test_return_and_open_sky_partition_the_hemisphere(self):
        class Wall:
            n = 72
            def at(self,x,z):
                return np.where((x>2.) & (x<4.), 96., np.where(x>4., 80., 0.)).astype("f")

        def senders(x,z):
            # A second lamp behind the higher near wall must remain invisible.
            values = np.zeros((len(x),4),dtype="f")
            values[:,:3] = [.13,.06,.22]
            values[:,3] = x>4.
            return values

        flat = np.zeros(2,dtype="f")
        args = Wall(), flat, flat, flat, 1., 16., ws.SUNS
        block = 1.-hz.integrate(*args)[:,2]
        response = hz.integrate(*args, senders=senders)
        self.assertGreater(float(block[0]),.17)
        np.testing.assert_allclose(response,block[:,None]*[.13,.06,.22,0.],atol=2.e-6)
        np.testing.assert_array_equal(response[:,3],0.)

        flat = fixture().height
        x = np.array([-.5],dtype="f")
        z = np.array([12.5],dtype="f")
        r = hz.integrate(hz.Relief(flat,flat,flat), x,z, flat[0,:1], 1.,16.,ws.SUNS, senders=senders)
        np.testing.assert_array_equal(r,0.)

    def test_only_the_lit_side_of_a_visible_wall_returns_sun(self):
        normal = np.empty((1,2,2),dtype="u1")
        normal[:]=[0,128]   # Face toward -X.
        suns = ((.24,-math.pi/2),(.24,math.pi/2))
        vis = np.ones((1,2,3),dtype="f")
        vis[0,1,0] = 0.
        result = hz.outgoing(normal,vis,np.zeros((1,2),dtype="f"),suns)
        self.assertGreater(result[0,0,0],.09)
        np.testing.assert_array_equal(result[0,:,1],0.)
        np.testing.assert_array_equal(result[0,1,0],0.)
        self.assertGreater(result[0,1,2],.04)
        np.testing.assert_allclose(result[...,3],result[...,:3].sum(axis=-1))

    def test_floodplain_channels_extend_only_a_complete_ridge_and_never_its_heights(self):
        t = fixture()
        coarse = np.full_like(t.height,200.)
        RGBA = np.broadcast_to(np.array([1.,.5,.25,0.],dtype='f'), (*coarse.shape,4))

        def recipe(*args):
            return dict(ws.ecological_fields(*args),hinterland=coarse,
                        exterior_detail=lambda a,b: 200. + np.zeros_like(a+b),
                        detailed_ridge=True,surroundings=True,bake_horizon=True,
                        bake_return=True,floodplain=RGBA)

        layers = ws.compile_layers(t,recipe=recipe)
        self.assertEqual(layers.shape,(23,52,74,4))
        self.assertEqual(ws.HEADER.unpack_from(ws.encode(t,layers))[:5],
                         (b"RTSVGS09",1184,832,16,23))
        extended = ws.compile_layers(t, recipe=lambda *a: dict(recipe(*a),scree_transport=True))
        self.assertEqual(extended.shape,(24,52,74,4))
        self.assertEqual(ws.HEADER.unpack_from(ws.encode(t,extended))[:5],
                         (b"RTSVGS10",1184,832,16,24))
        np.testing.assert_array_equal(extended[:23],layers)
        self.assertEqual(hz.audit_seams(extended),hz.audit_seams(layers))
        with self.assertRaisesRegex(ValueError, 'Scree'):
            ws.compile_layers(t,recipe=lambda *a: dict(recipe(*a),floodplain=None,scree_transport=True))
        np.testing.assert_array_equal(layers[22,4,5],[255,128,64,0])
        self.assertEqual(hz.audit_seams(layers),hz.audit_seams(layers[:22]))
        for changes in (dict(detailed_ridge=False), dict(floodplain=RGBA[1:]),
                        dict(floodplain=RGBA[...,:3]),dict(floodplain=RGBA+np.nan),
                        dict(floodplain=RGBA*1.1)):
            with self.subTest(settings=list(changes)):
                with self.assertRaisesRegex(ValueError,'[Ff]loodplain'):
                    ws.compile_layers(t,recipe=lambda *a: dict(recipe(*a),**changes))

    def test_subsampled_ridge_preserves_light_receivers_and_closes_every_quadrant(self):
        t = fixture()
        coarse = np.full_like(t.height, 200.)

        def rock(a,b):
            return 200. + 36.*np.sin(np.pi*a)**2 + 23.*np.sin(np.pi*b)**2

        def recipe(*args):
            return dict(ws.ecological_fields(*args), hinterland=coarse, exterior_detail=rock,
                        detailed_ridge=True, surroundings=True, bake_horizon=True, bake_return=True)

        layers = ws.compile_layers(t, recipe=recipe)
        self.assertEqual(layers.shape, (22,52,74,4))
        raw = ws.encode(t,layers)
        self.assertEqual(ws.HEADER.unpack_from(raw)[:5], (b"RTSVGS08",1184,832,16,22))
        ridge = ws.terrain_crags.decode(layers[18:],coarse)
        self.assertEqual(ridge.shape, (103,147))
        np.testing.assert_array_equal(ridge[::2,::2],coarse)
        self.assertEqual(ridge[1,1],259.)
        relief = hz.Relief(t.height,coarse,coarse,ridge)
        x,z = np.array([5.-2*74],dtype="f"),np.array([5.-2*52],dtype="f")
        self.assertAlmostEqual(float(relief.at(x,z)[0]),259.,places=3)
        # Rounding of normals and duplicate edges must be identical.
        for layer,z,x,k in [(18,-1,15,2),(19,7,0,3),(20,0,0,0),(21,0,0,1),(18,4,4,0)]:
            bad = layers.copy()
            bad[layer,z,x,k] ^= 1
            with self.assertRaises(ValueError):
                ws.encode(t,bad)
        with self.assertRaises(ValueError):
            ws.compile_layers(t,recipe=lambda *a: dict(recipe(*a),surroundings=False))
        with self.assertRaises(ValueError):
            ws.terrain_crags.encode(coarse, lambda a,b: a*np.nan,16,12)

    def test_bounce_keeps_all_old_layers_and_checks_its_own_edges(self):
        t = fixture()
        z,x = np.indices(t.height.shape)
        outer = 202.+np.rint(np.sin(x/4.)*32.+np.cos(z/7.)*38.)
        def recipe(*args):
            return dict(ws.ecological_fields(*args),hinterland=outer,bake_horizon=True)
        a = ws.compile_layers(t, recipe=recipe)
        b = ws.compile_layers(t, recipe=lambda *a: dict(recipe(*a),bake_return=True))
        self.assertEqual(b.shape,(18,*t.height.shape,4))
        np.testing.assert_array_equal(a,b[:16])
        self.assertGreater(int(b[17,:,:,1].max()),5)
        self.assertEqual(ws.HEADER.unpack_from(ws.encode(t,b))[:5],(b"RTSVGS07",1184,832,16,18))
        self.assertEqual(len(hz.audit_seams(b)["max_channel_error_unorm8"]),8)
        with self.assertRaises(ValueError):
            ws.compile_layers(t, recipe=lambda *a: dict(recipe(*a),bake_return=True,bake_horizon=False))
        with self.assertRaises(ValueError):
            hz.bake_return(b, ws.PITCH, ws.SUNS, t.mat, t.water>0)
        with self.assertRaises(ValueError):
            hz.bake_return(a, ws.PITCH, ws.SUNS, t.mat[:-1], t.water>0)
        for channel in range(4):
            rows = t.height.shape[0]//4
            for y,x,reason in ((rows+2,-1,"corner"),(3*rows-1,12,"outer rim")):
                c = b.copy()
                c[17,y,x,channel] ^= 16
                with self.assertRaisesRegex(ValueError,reason):
                    ws.encode(t,c)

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
