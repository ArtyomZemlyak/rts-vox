"""Integration checks on the published hero GLBs, VXM2 streams and immutable bodies."""
import json
import unittest

import numpy as np

from aaa_audit import read_vxm
from vxm2_compile import load_glb_merged
from vxm2_to_foundry import FOUNDRY, MODELS, visual_stats


class PublishedHeroes(unittest.TestCase):
    def test_owner_bounds_bores_and_glb_flags(self):
        for kind in MODELS:
            with self.subTest(kind=kind):
                folder = FOUNDRY/kind
                path = folder/"model.vxm"
                stats = visual_stats(folder,path.read_bytes())
                body = json.loads((folder/"body.json").read_bytes())
                data = read_vxm(path, include_mesh=True)
                frame = data["frames"][0]
                self.assertEqual(frame["grid"].tobytes(),bytes.fromhex(body["frames"][0]["cells"]))
                self.assertEqual(data["split"],body["split"])
                self.assertEqual(data["version"],2)
                self.assertEqual(stats["pivot_error_m"],0.)
                self.assertEqual(frame["geometry"]["max_outside_owner_cells"],0.)
                self.assertEqual(len(stats["barrels"]),2 if kind == "EclipseT1" else 1)
                for (x,y,z), end, axis in stats["barrels"]:
                    self.assertEqual(axis,0)
                    self.assertEqual(end,[stats["dims"][0],y+1,z+1])
                    self.assertTrue(frame["grid"][z,y,x:].all())
                v,t = frame["mesh_vertices"], frame["mesh_triangles"]
                h = v[t["v"],1]
                self.assertFalse(np.any((h.min(1)<body["split"]-.0001) &
                                        (h.max(1)>body["split"]+.0001)))
                shield = (t["f"] & 2)!=0
                self.assertEqual(bool(shield.any()),kind in ("NimbusT4","BehemothT3"))
                if shield.any():
                    self.assertTrue((t["l"][shield]==1).all())
                    uv = v[t["v"][shield],6:8]
                    self.assertTrue(((uv>=0) & (uv<=1)).all())
                    self.assertTrue((np.ptp(uv,axis=(0,1))>.95).all())
                p,_,_,_,indices,layers,flags,pivot = load_glb_merged(folder/"model.glb")
                np.testing.assert_allclose(pivot,stats["turret_pivot_glb"],atol=1e-6)
                order = np.argsort(t["l"]*4+t["f"],kind="stable")
                np.testing.assert_array_equal(t["l"][order],layers)
                np.testing.assert_array_equal(t["f"][order],flags)
                p = (p-pivot)*(1000*stats["scale_m"]/stats["mm"])+stats["turret_pivot_cells"]
                np.testing.assert_allclose(p[indices],v[t["v"][order],:3],atol=1e-5,rtol=0)

    def test_stale_vxm_is_rejected_even_at_identical_length(self):
        folder = FOUNDRY/"NimbusT4"
        altered = bytearray((folder/"model.vxm").read_bytes())
        altered[-1] ^= 2
        with self.assertRaisesRegex(ValueError,"digest"):
            visual_stats(folder,altered)


if __name__ == "__main__":
    unittest.main()
