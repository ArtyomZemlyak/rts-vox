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
            d,level = plateau.ravine(x,z,path)
            np.testing.assert_allclose(d,0.,atol=.0001)
            np.testing.assert_allclose(level,floor)
            self.assertTrue((width > 0).all())
            self.assertLessEqual(floor[-1],floor[0]-130.)
        # Strip the design fields away to check the section operator itself.
        z,x = np.mgrid[0:10000:40.,0:10000:40.]
        stone = np.full(x.shape,455.)
        altered = plateau.carved_beds(x,z,stone,stone,np.zeros_like(x))
        self.assertTrue(np.all(np.isfinite(altered)))
        self.assertGreater(np.count_nonzero(altered > 528.),100)
        self.assertGreater(np.count_nonzero(altered < 300.),100)
        self.assertLess(np.count_nonzero(abs(altered-stone)>1.),.34*stone.size)
        np.testing.assert_array_equal(altered[80:120,60:170],455.)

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
        with TemporaryDirectory() as tmp:
            src = Path(tmp)/"bad.jpg"
            src.write_bytes(b"not a source map")
            with self.assertRaises(ValueError):
                alpine.divide(src)
            with self.assertRaises(ValueError):
                plateau.design(0., 0., src)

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
