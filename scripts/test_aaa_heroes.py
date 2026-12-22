"""Integration checks on the published hero GLBs, VXM2 streams and immutable bodies."""
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import numpy as np
from PIL import Image

import aaa_bc
from aaa_audit import read_vxm
from vxm2_compile import (append_intact_frames, encode_qoi, intact_block,
                          load_glb_merged, read_intact, write_vxm2)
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
                self.assertEqual(data["version"],3)
                self.assertEqual(frame["intact_tris"], stats["intact_tris"])
                self.assertEqual(frame["intact_verts"], stats["intact_verts"])
                self.assertGreater(frame["triangles"]/frame["intact_tris"], 2.5)
                iv, it = frame["intact_vertices"], frame["intact_triangles"]
                self.assertEqual((iv.strides[0], it.itemsize), (48, 14))
                self.assertEqual(len(np.unique(it["v"])), len(iv))
                self.assertEqual(set(it["f"]), set(frame["mesh_triangles"]["f"]))
                self.assertTrue((it["l"][(it["f"] & 2) != 0] == 1).all())
                tri = iv[it["v"], :3].astype(float)
                heights = tri[..., 1]
                self.assertTrue(np.all(heights[it["l"] == 0] <= body["split"]))
                self.assertTrue(np.all(heights[it["l"] == 1] >= body["split"]))
                self.assertGreater(np.ptp(tri, axis=1).max(), 1.001)
                self.assertFalse(np.ptp(iv[it["v"], 11], axis=1).any())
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


class IntactFrames(unittest.TestCase):
    dims = (8, 8, 8)

    def build(self, pos, split=3):
        return intact_block(np.array(pos, float), np.tile([0., 0., 1.], (3, 1)),
                            np.array([[0, 0], [1, 0], [0, 1]]),
                            np.tile([1., 0., 0., -1.], (3, 1)), np.array([[0, 1, 2]]),
                            np.array([3], "u1"), self.dims, split)

    def test_only_bearing_is_cut(self):
        block = self.build([[0, 1, 0], [6, 1, 0], [0, 7, 0]])
        v, t, end = read_intact(block, 0, self.dims, 3)
        self.assertEqual((len(v), len(t), end), (5, 3, 8+5*48+3*14))
        np.testing.assert_array_equal(t["l"], [0, 0, 1])
        self.assertTrue((t["f"] == 3).all())
        np.testing.assert_allclose(v[:, 6:8], (v[:, :2]-[0, 1])/6, atol=1e-6)
        a, b, c = v[t["v"], :3].transpose(1, 0, 2)
        self.assertAlmostEqual(np.cross(b-a, c-a)[:, 2].sum(), 36)

    def test_coplanar_and_empty_frames(self):
        block = self.build([[0, 3, 0], [2, 3, 0], [0, 3, 2]])
        data = block+bytes(8)
        _, t, offset = read_intact(data, 0, self.dims, 3)
        self.assertEqual(t["l"].item(), 1)
        v, t, end = read_intact(data, offset, self.dims, 0)
        self.assertEqual((len(v), len(t), end), (0, 0, len(data)))

    def test_v2_prefix_and_multiframe_order(self):
        # Exercise the real mip codec on small fixtures. The published test above
        # independently checks the production 4K/2K profiles.
        profiles = {name: (fmt, 16) for name, (fmt, _) in aaa_bc.PROFILE.items()}
        with patch.dict(aaa_bc.PROFILE, profiles), tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)/"test.vxm"
            maps = {key: aaa_bc.ktx(key, [
                aaa_bc.compress(np.full((side, side, 3), 128, "u1"), key == "normal")
                for side in (16, 8, 4, 2, 1)]) for key in profiles}
            glow = encode_qoi(Image.new("RGB", (256, 256)), channels=3)
            v = np.zeros((3, 12))
            v[1, 0] = v[2, 1] = v[:, 5] = v[:, 8] = v[:, 11] = 1.
            args = (path, 200, 3, 1, 1, 1, "A", "B", maps["albedo"], maps["normal"],
                    maps["orm"], glow, self.dims, [(0, 0, 0, 17)], v, [(0, 1, 2, 0, 0, 3)])
            write_vxm2(*args, burned_orm=maps["burned_orm"])
            v2 = path.read_bytes()
            self.assertEqual(read_vxm(path)["version"], 2)
            block = self.build([[0, 1, 0], [6, 1, 0], [0, 7, 0]])
            write_vxm2(*args, burned_orm=maps["burned_orm"], intact=block)
            self.assertEqual(path.read_bytes(), v2[:4]+b"\x03"+v2[5:]+block)
            frame = v2[-(5+5+8+48*3+16):]
            pair = v2[:9]+b"\x02"+v2[10:]+frame
            with self.assertRaises(ValueError):
                append_intact_frames(pair, [block])
            path.write_bytes(append_intact_frames(pair, [block, bytes(8)]))
            self.assertEqual([f["intact_tris"] for f in read_vxm(path)["frames"]], [3, 0])

    def test_malformed_intact_blocks(self):
        block = self.build([[0, 1, 0], [6, 1, 0], [0, 2, 0]])
        for at, fmt, value in [(0, "I", 0), (8, "f", -1), (32, "f", float("nan")),
                               (52, "f", 0), (-14, "I", 3), (-2, "B", 1), (-1, "B", 4),
                               (-14, "I", struct.unpack_from("<I", block, -10)[0])]:
            data = bytearray(block)
            struct.pack_into("<"+fmt, data, at, value)
            with self.assertRaises(ValueError):
                read_intact(data, 0, self.dims, 3)
        with self.assertRaises(ValueError):
            read_intact(block[:-1], 0, self.dims, 3)


if __name__ == "__main__":
    unittest.main()
