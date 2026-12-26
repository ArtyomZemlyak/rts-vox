"""An alluvial deposit guides ecology but cannot alter support or traffic."""
from pathlib import Path
import tempfile
import unittest

import numpy as np

if __package__:
    from . import range_fan as fan
else:
    import range_fan as fan


class DeploymentBasin(unittest.TestCase):
    def test_colour_is_not_height_and_labels_are_distinct(self):
        g, s, vegetation = fan.deposits()
        self.assertEqual(g.shape, (256, 256))
        for layer in (g, s, vegetation):
            self.assertTrue(((layer>=0.) & (layer<=1.)).all())
            self.assertGreater((layer>.58).sum(), 1800)
            self.assertGreater((layer<.08).sum(), 4000)
        self.assertLess(float(np.corrcoef(g.ravel(), vegetation.ravel())[0,1]), -.25)
        self.assertLess(((g>.5)&(s>.5)).sum(), 64)
        with tempfile.TemporaryDirectory() as d:
            wrong = Path(d)/"other"
            wrong.write_bytes(b"bad")
            with self.assertRaisesRegex(ValueError, "alluvial"):
                fan.deposits(wrong)

    def test_paused_hardstands_and_water_do_not_sprout(self):
        z, x = np.indices((81, 81),dtype="f")*16+504
        h = np.full(x.shape, 272., dtype="f")
        h[:9] += 150.
        wet = np.zeros_like(h, dtype=bool)
        wet[9:16] = True
        verge = np.full_like(h,128.)
        verge[16:21] = -12.
        service = np.zeros((*x.shape,4),dtype="f")
        service[25:28,:,0] = 1.
        service[29:33,:,1:3] = 1.
        service[35:48,:,3] = 1.
        before = (h.copy(), service.copy(), wet.copy())
        data = fan.guides(x,z,10000,h,272.,wet,verge,service)
        self.assertTrue((data[0][:21]==0.).all())
        zero = np.zeros_like(x)
        grass, stone, water, lee = fan.mix(data, zero, zero, zero, zero)
        for mask in (grass, stone, water, lee):
            self.assertTrue((mask[:21]==0.).all())
            self.assertGreater((mask[51:]>.04).sum(), 200)
        self.assertTrue((grass[data[1]>=1.]==0.).all())
        for a,b in zip(before,(h,service,wet)):
            np.testing.assert_array_equal(a,b)

    def test_opposite_bank_and_middle_are_distinct(self):
        x,z = np.meshgrid(np.arange(32,2820,32), np.arange(32,2820,32))
        def layer(u,v):
            return fan.guides(u,v,10000,np.full(x.shape,272),272,
                np.zeros_like(x,bool),np.full(x.shape,128.),np.zeros((*x.shape,4),"f"))
        a, b = layer(x,z), layer(10000-x, 10000-z)
        self.assertTrue((layer(3800+x,3800+z)[0]==0.).all())
        self.assertGreater(np.mean(np.abs(a[-1]-b[-1])),.14)
        np.testing.assert_allclose(a[-1],b[-1].T,atol=.00002)


if __name__ == "__main__":
    unittest.main()
