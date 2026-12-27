"""Source and composition checks for the one-kilometre range."""

import unittest
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
import zlib

import numpy as np

if __package__:
    from . import range_alpine as alpine, range_highlands as plateau
else:
    import range_alpine as alpine, range_highlands as plateau


class AlpineRange(unittest.TestCase):
    def test_asymmetric_ledge_tapers_and_keeps_the_wash_open(self):
        # Midpoint of a real east-bank stratum. Equal offsets across the
        # strike must leave a short face on one side and a long apron opposite.
        a, b = np.asarray(plateau.SCARPS[0], dtype='f')[2:4]
        du, dv = (b-a)[:2]
        x, z, width, top = .5*(a+b)
        t = np.array([-.91, 0., .91], 'f')
        shift = t*width/np.hypot(du, dv)
        u, v = x-dv*shift, z+du*shift
        plain = np.zeros_like(u)
        shape = plateau.exposed_seams(u, v, plain+170., plain, plain)
        self.assertGreater(shape[1], .95*top)
        self.assertLess(shape[0], .50*top)
        self.assertGreater(shape[2], .67*top)
        self.assertTrue(np.all(plateau.exposed_seams(u, v, plain+22., plain, plain) == 0.))

    def test_controlled_cuts_grade_downstream_and_clear_the_rims(self):
        for _, poly in plateau.CAPS:
            for i, (a, b) in enumerate(poly):
                c, d = poly[(i+1) % len(poly)]
                for u,v in poly:
                    self.assertGreaterEqual((c-a)*(v-b)-(d-b)*(u-a),0)
            x, z = np.mean(np.asarray(poly), axis=0)
            self.assertGreater(plateau.ledges(np.array([x]),np.array([z]),poly)[0],95.)
        for path in plateau.DRAWS:
            x,z,width,floor = np.asarray(path,dtype=float).T
            d,level,reach = plateau.ravine(x,z,path)
            np.testing.assert_allclose(reach,width)
            np.testing.assert_allclose(d,0.,atol=.0001)
            np.testing.assert_allclose(level,floor)
            self.assertTrue((width > 0).all())
            self.assertLessEqual(floor[-1],floor[0]-130.)
            self.assertTrue(np.all(np.diff(floor) <= 0.), path)
        # Strip the design fields away to check the section operator itself.
        z,x = np.mgrid[0:10000:40.,0:10000:40.]
        stone = np.full(x.shape,455.)
        altered = plateau.carved_beds(x,z,stone,stone,np.zeros_like(x))
        self.assertTrue(np.all(np.isfinite(altered)))
        self.assertGreater(np.count_nonzero(altered > 528.),100)
        self.assertGreater(np.count_nonzero(altered < 300.),100)
        self.assertLess(np.count_nonzero(abs(altered-stone)>1.),.34*stone.size)
        np.testing.assert_array_equal(altered[80:120,60:170],455.)

    def test_scanned_outlet_follows_the_north_bank_and_tapers_off_to_the_sides(self):
        z,x = np.mgrid[8:10000:32.,8:10000:32.]
        base = np.full(x.shape,355.)
        a,b = np.indices((625,625))
        sample = 1450.+.91*a-.45*b
        input_copy = sample.copy()
        after = plateau.north_fork(x,z,base,sample)
        np.testing.assert_array_equal(input_copy,sample)
        np.testing.assert_array_equal(after[(x<1200)|(x>6450)|(z<5900)],355.)
        self.assertTrue(np.isfinite(after).all())
        # A channel runs diagonally down the registered survey. The floor
        # and both lips must move with it, even on a flat starting surface.
        channel = sample.copy()
        channel[:,274:301] -= 135.
        lower = plateau.north_fork(x,z,base,channel)
        above = (z>8500)&(z<9400)
        centre = 283.+.053*(x-3114.)-.023*(z-8110.)
        mouth = above & (abs(centre-287)<7.)
        lip = above & (centre>322) & (centre<329)
        self.assertGreater(mouth.sum(),40)
        self.assertGreater(np.mean(after[mouth]-lower[mouth]),48.)
        self.assertLess(float(abs(after[lip]-lower[lip]).max()),7.)

    def test_two_washes_stay_local_and_have_independent_outlets(self):
        z,x = np.mgrid[8:10000:32.,8:10000:32.]
        guide = plateau.outcrops()
        self.assertTrue(np.all(np.isfinite(guide)))
        uplift, coverage = plateau.stepped_fans(x,z,guide)
        self.assertTrue(np.all((coverage >= 0.) & (coverage <= 1.)))
        self.assertTrue(np.all((uplift >= 0.) & (uplift < 697.)))
        west = (x < 3900) & (z > 2450) & (z < 7700)
        north = (x > 3800) & (z > 6500)
        self.assertFalse(coverage[~(west | north)].any())
        for part in (west, north):
            active = (coverage > .99) & part
            self.assertGreater(active.sum(), 80)
            heights = uplift[active]
            self.assertGreater(np.percentile(heights,90)-np.percentile(heights,10),140.)
        # Nothing gets remapped to the firing lanes, mine or either deployment.
        for cx,cz in [(5510,3675),(3320,4320),(1420,1420),(8580,8580)]:
            core = (abs(x-cx)<300) & (abs(z-cz)<300)
            self.assertFalse((coverage*plateau.protected(x,z))[core].any())

    def test_scanned_banks_face_the_road_without_lifting_the_base(self):
        z,x = np.mgrid[8:10000:32.,8:10000:32.]
        base = np.full(x.shape,292.)
        lid = np.full((625,625),1711.)
        field = plateau.counterforts(x,z,base,lid)
        fixed = ((x>7800)&(z>7800))|((x>3000)&(z<6760))
        np.testing.assert_array_equal(field[fixed],base[fixed])
        east = (x>5600)&(x<6600)&(z>8950)
        west = (x<1100)&(z>5450)&(z<5850)
        self.assertGreater((field[east]-base[east]).mean(),15.)
        self.assertLess((field[west]-base[west]).mean(),-1.)
        near = plateau.haul_bank(x,z,field,lid)
        np.testing.assert_array_equal(near[(x<3000)|(z<6250)],field[(x<3000)|(z<6250)])
        lid[:,469:510] -= 170.
        opening = plateau.haul_bank(x,z,field,lid)
        bank = (abs(x-5230)<88)&(abs(z-7510)<35)
        self.assertGreater((near[bank]-opening[bank]).mean(),97.)

    def test_rock_roofs_keep_open_gullies_and_large_basins(self):
        raw = np.full((62,78),.63)
        weight = np.ones_like(raw)
        # A shallow crack curves into the study from the upper border.
        raw[:23,48] = .42
        raw[21,49:59] = .49
        raw[30:35,8:13] = .52
        raw[33:55,38:57] = .43
        raw[17:19,11:13] = .39
        weight[17,10] = 0.
        # An unpainted area between the two headwaters also acts as an outlet.
        filled = plateau.rock_roof(raw,weight)
        np.testing.assert_array_equal(raw[:23],filled[:23])
        np.testing.assert_array_equal(raw[33:55,38:57],filled[33:55,38:57])
        self.assertGreater(float(filled[32,12]),.61)
        self.assertLess(float(filled[32,12]),.63)
        self.assertTrue(np.all(filled>=raw))
        np.testing.assert_array_equal(plateau.rock_roof(raw,np.zeros_like(weight)),raw)

    def test_flood_spills_through_lowest_pass_in_either_orientation(self):
        raw = np.full((9,11),.8)
        raw[2:6,3:8] = .25
        raw[1,2],raw[0,1] = .51,.32
        raw[6:,5] = .62
        for n in range(4):
            grid = np.rot90(raw,n)
            depth = plateau.spill_depth(grid, np.ones_like(grid, bool))
            expected = np.where(grid==.25,.26,0.)
            np.testing.assert_allclose(depth,expected)

    def test_strata_use_height_follow_dip_and_leave_flats_alone(self):
        # A vertical gradient should move up the wall with the contact.
        # Along strike, a matching elevation change cancels the apparent dip.
        stripes = np.repeat(np.linspace(-1.,1.,80)[:,None],80,axis=1)
        wall = (stripes,stripes)
        x = np.array([0.,0.,300.,250.,50.,50.,1190.,10.])
        z = np.array([0.,0.,0.,250.,0.,0.,0.,0.])
        y = np.array([250.,470.,280.,300.,325.,325.,256.,30.])
        g = np.array([2.,2.,2.,2.,0.,.31,2.,5.])
        def sample(x,z,y,g,tangent):
            return plateau.strata(x,z,y,g,wall,0.,0.,tangent,(.10,.10))
        actual = sample(x,z,y,g,(1.,0.))
        self.assertGreater(actual[0],0.)
        self.assertLess(actual[1],0.)
        np.testing.assert_allclose(actual[[2,3]],actual[0],rtol=0,atol=1.e-6)
        np.testing.assert_array_equal(actual[4:],0.)
        np.testing.assert_allclose(sample(-z,x,y,g,(0.,1.)),actual,rtol=0,atol=1.e-6)
        for q in (np.s_[0::2],np.s_[1::2]):
            np.testing.assert_allclose(sample(x[q],z[q],y[q],g[q],(1.,0.)),actual[q])

    def test_registered_headwaters_leave_the_middle_of_the_map_untouched(self):
        z,x = np.mgrid[8:10000:32.,8:10000:32.]
        base = np.full(x.shape,394.)
        stone = plateau.slickrock()
        self.assertEqual(stone.shape, (1024,1024))
        after = plateau.headwaters(x,z,base,stone)
        west = (x<3150.) & (z>6500.)
        east = (x>7750.) & (z<3400.)
        np.testing.assert_array_equal(after[~(west|east)],base[~(west|east)])
        self.assertTrue(np.isfinite(after).all())
        for part in (west,east):
            self.assertGreater(np.count_nonzero(after[part]<base[part]-70.), 112)
            self.assertGreater(np.count_nonzero(after[part]>base[part]+70.), 112)
        # A directional slope in the source must turn with the two
        # catchments. Changing the eastern source must leave the west alone.
        a = stone.copy()
        a[:, :144] = .42
        other = plateau.headwaters(x,z,base,a)
        np.testing.assert_array_equal(other[west],after[west])
        self.assertGreater(np.count_nonzero(abs(other[east]-after[east])>5.),20)

    def test_survey_ignores_voids_and_keeps_the_highest_watershed(self):
        field = alpine.granite.read()
        # The western fringe really is incomplete. Rotating or filling the
        # whole tile would put missing heights into the airborne panorama.
        self.assertTrue(np.all(field[:,440:] > 0.))
        self.assertTrue(np.any(field[:,:440] == 0.))
        row, col = np.unravel_index(field.argmax(), field.shape)
        self.assertLessEqual(abs(row-856), 2)
        self.assertLessEqual(abs(col-738), 2)
        self.assertAlmostEqual(float(field.max()), 4196.5, places=1)
        low = np.zeros((64,64), dtype="f")
        beds = np.zeros((625,625), dtype="f")
        field[row,col] = 0.
        with self.assertRaisesRegex(ValueError, "Incomplete coverage"):
            alpine.sculpt(low, field, beds)
        with TemporaryDirectory() as tmp:
            src = Path(tmp)/"broken.bin"
            src.write_bytes(zlib.compress(b"\0\1"))
            with self.assertRaisesRegex(ValueError, "size"):
                alpine.granite.read(src)

    def test_input_images_are_pinned_before_interpolation(self):
        for module in (alpine, plateau):
            self.assertEqual(sha256(module.SOURCE.read_bytes()).hexdigest(), module.DIGEST)
        self.assertEqual(sha256(plateau.JOINTS.read_bytes()).hexdigest(),plateau.JOINTS_DIGEST)
        self.assertEqual(sha256(plateau.WALL.read_bytes()).hexdigest(),plateau.STRATA_DIGEST)
        self.assertEqual(sha256(plateau.BENCHES.read_bytes()).hexdigest(),plateau.BENCHES_DIGEST)
        with TemporaryDirectory() as tmp:
            src = Path(tmp)/"bad.jpg"
            src.write_bytes(b"not a source map")
            with self.assertRaises(ValueError):
                alpine.divide(src)
            with self.assertRaises(ValueError):
                plateau.design(0., 0., src)
            with self.assertRaises(ValueError):
                plateau.slickrock(src)
            with self.assertRaises(ValueError):
                plateau.face_depth(src)
            with self.assertRaises(ValueError):
                plateau.outcrops(src)

    def test_authored_fan_connects_without_an_edge_step(self):
        v,u = np.indices((32,32), dtype="f")
        mountain = 10.*v + 20.*u + 650.
        x = np.full(1201, 5400., dtype="f")
        run = np.arange(len(x), dtype="f")
        hill = 230.+run*.02
        mixed = alpine.splice(x, -run, run, hill, mountain)
        np.testing.assert_array_equal(mixed[:320], hill[:320])
        self.assertLess(np.abs(np.diff(mixed)).max(), 2.)
        z = np.full_like(x, 10000.+7200.)
        new = alpine.splice(x,z,z-10000.,hill,mountain)
        self.assertGreater(float(new.min()), 850.)

    def test_western_discharge_excludes_protected_soil_and_roads(self):
        pg = plateau.pg
        rows, cols = range(292, 397), range(112, 171)
        flat = (pg.GROUND+308, 6)
        grid = {j: {i: flat for i in cols} for j in rows}
        pg.open_west_wash(grid)
        x,z = np.meshgrid(np.array(cols)*pg.CELL+pg.CELL//2,
                          np.array(rows)*pg.CELL+pg.CELL//2)
        grades = np.array([[grid[j][i][0] for i in cols] for j in rows])
        self.assertTrue(np.all(grades <= flat[0]))
        self.assertTrue(np.all(grades[plateau.protected(x,z) == 0] == flat[0]))
        for road in pg.ROADS:
            for i,j,d in pg.road_distances(road, 96):
                if i in cols and j in rows and d <= 96:
                    self.assertEqual(grid[j][i], flat)
        for channel in (pg.WEST_WASH, pg.WEST_FORK):
            y = [grid[cz//pg.CELL][cx//pg.CELL][0] for cx,cz,_,_ in channel]
            self.assertTrue(np.all(np.diff(y) <= 0), y)
            self.assertLess(y[-1], flat[0]-120)

    def test_western_basin_drains_after_road_grading_and_erosion(self):
        # The source profile alone can pass while the final survey traps
        # several metres of water at the seam between two heightfields.
        if __package__:
            from . import terrain_repeats
        else:
            import terrain_repeats
        surface = terrain_repeats.unpack((plateau.pg.HOME/"range-ground.bin").read_bytes())[0]
        heights = surface[:,:,2].astype(float) + surface[:,:,3]*256.
        zone = np.s_[275:430, 68:200]
        z,x = np.indices(heights.shape)*16+8
        west = (x > 1810)&(x < 2340)&(z > 4900)&(z < 6010)
        reach = plateau.spill_depth(heights[zone], np.ones_like(heights[zone], bool))
        self.assertLessEqual(reach[west[zone]].max(), 10.)

    def test_firing_positions_and_mine_approach_keep_their_grades(self):
        x,z = np.meshgrid(np.arange(8,10000,16), np.arange(8,10000,16))
        cover = plateau.protected(x,z)
        self.assertGreaterEqual(cover.min(), 0.)
        self.assertLessEqual(cover.max(), 1.)
        self.assertGreater(np.count_nonzero(cover == 1.), 80000)
        for cx, cz, rx, rz in [(5510,3675,1265,1185), (3320,4320,795,835)]:
            core = (abs(x-cx)<=rx) & (abs(z-cz)<=rz)
            np.testing.assert_array_equal(cover[core], 0.)
        np.testing.assert_array_equal(cover[abs(x-z)<470], 0.)
        old = np.frombuffer(zlib.decompress(plateau.measured.DEST.read_bytes()),"u1")
        new = np.frombuffer(zlib.decompress(plateau.DEST.read_bytes()),"u1")
        self.assertEqual(len(old), cover.size * 3)
        self.assertEqual(len(new), len(old))
        def unpack(a):
            return a[:2*cover.size].view(">u2").reshape(cover.shape), a[2*cover.size:].reshape(cover.shape)
        before, after = unpack(old), unpack(new)
        for a,b in zip(before, after):
            np.testing.assert_array_equal(a[cover==0.], b[cover==0.])
        self.assertGreater(np.count_nonzero(before[0] != after[0]), 100000)
