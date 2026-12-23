"""An atlas can keep its overall coverage while severing every seed head."""
import unittest
import numpy as np
from PIL import Image
from scipy.ndimage import label

if __package__:
    from . import range_foliage as foliage
else:
    import range_foliage as foliage


def connected(alpha, n, lower):
    labels,_ = label(alpha>106, np.ones((3,3)))
    return labels[n] != 0 and labels[n]==labels[lower]


class FoliageTests(unittest.TestCase):
    def test_connections_require_a_real_stem_and_do_not_cross_the_atlas(self):
        a = np.zeros((128,128,4),dtype=np.uint8)
        a[17:25,25:34,3] = 255
        a[25:100,29,3] = 64
        a[100:120,25:34,3] = 255
        a[27:35,43:51,3] = 255
        a[:,64:] = a[:,:64]
        source = Image.fromarray(a)
        baseline = foliage.bake(source, (2,1))
        encoded = foliage.bake(source, (2,1), [(0,0)])
        def alpha(raw):
            return np.frombuffer(raw,'u1',128**2*4).reshape(128,128,4)[...,3]
        self.assertFalse(connected(alpha(baseline),(20,29),(110,29)))
        actual = alpha(encoded)
        self.assertTrue(connected(actual,(20,29),(110,29)))
        self.assertFalse(connected(actual,(30,47),(110,29)))
        np.testing.assert_array_equal(alpha(baseline)[:,64:], actual[:,64:])
        np.testing.assert_array_equal(a, np.asarray(source))

    def test_exported_cattail_heads_stay_rooted_at_native_scale(self):
        tex = np.fromfile(foliage.ROOT/"range-scrub.rgba",np.uint8,count=1024**2*4)
        alpha = tex.reshape(1024,1024,4)[512:,256:512,3]
        ids,_ = label(alpha>106, np.ones((3,3)))
        anchored = set(np.unique(ids[384:])) - {0}
        for pos in [(66,92),(110,160),(122,87),(150,149),(180,72)]:
            self.assertIn(ids[pos], anchored)
        self.assertTrue(.09 < (alpha>106).mean() < .16)
