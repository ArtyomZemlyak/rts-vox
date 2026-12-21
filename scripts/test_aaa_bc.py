import unittest

import numpy as np

from aaa_bc import bc7, compress, decode, mip_bytes
from aaa_micro import grain


class ArmorTests(unittest.TestCase):
    def test_mode6_anchor_reversal_and_opaque_alpha(self):
        p = np.arange(16,dtype=np.uint8)[None,:,None]*np.array([15,10,5],np.uint8)
        p = np.concatenate((p,p[:,::-1]))
        blocks = bc7(p)
        self.assertTrue(np.all(blocks[:,0] >> 49 == 32767))
        self.assertTrue(np.all(blocks[:,1] & 1 == 1))
        self.assertLessEqual(abs(decode(blocks,False).astype(int)-p).max(),3)

    def test_horizon_and_tiny_mips(self):
        for size in (1,2,4,8):
            p = np.zeros((size,size,3),np.uint8)
            p[::2,:,:2] = (255,128)
            p[1::2,:,:2] = (128,255)
            blocks = np.frombuffer(compress(p,True),'<u8').reshape(-1,2)
            self.assertEqual(len(blocks),max(1,size//4)**2)
            xy = decode(blocks,True)[:,:,:2].astype(float)/127.5-1
            self.assertLessEqual((xy**2).sum(2).max(),1.)
        self.assertEqual(mip_bytes(4096),22369648)
        self.assertEqual(mip_bytes(2048),5592432)

    def test_shared_detail(self):
        tile = grain()
        self.assertEqual(tile.shape,(512,512,4))
        np.testing.assert_array_equal(grain(),tile)
        # XY must have no directional bias. B/A permit < 0.0013 mean
        # material shift after their respective .16 and .08 gains.
        mean = abs(tile.mean((0,1))-127.5)
        self.assertTrue(np.all(mean[:2]<.02))
        self.assertTrue(np.all(mean[2:]<2))
        weights = np.arange(1,tile.size+1,dtype="uint64")
        self.assertEqual((tile.ravel()*weights).sum(),69681985046819)
        self.assertGreater(tile[:,:,1].std(),tile[:,:,0].std())
