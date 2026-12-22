"""GPU-free acceptance checks against the actual published Phase 6 assets."""
import struct
import unittest

import numpy as np

import aaa_bc
from aaa_audit import glb_chunks, read_vxm
from aaa_fleet_p6 import UNITS, frozen, metres
import vxm2_compile as vx
from vxm2_to_foundry import FOUNDRY, visual_stats


class Profiles(unittest.TestCase):
    def test_paired_profiles_and_legacy_qoi(self):
        for side in (2048,4096):
            sizes = vx.map_sizes(side,256,dict.fromkeys(("normal","albedo","orm","emissive"),1))
            self.assertTrue(vx.bc_profile(sizes))
            self.assertEqual(aaa_bc.profile(side)["burned_orm"],(145,side//2))
        self.assertFalse(vx.bc_profile(dict(albedo=2048,emissive=256)))
        with self.assertRaises(ValueError):
            aaa_bc.profile(1024)
        with self.assertRaises(ValueError):
            aaa_bc.encode(dict(albedo=np.zeros((2048,2048,3),"u1"),
                               normal=np.zeros((16,16,3),"u1")),side=2048)

    def test_bc5_cartesian_endpoint_bound(self):
        # The two extreme texels never coincide, yet their endpoint box is unsafe.
        img = np.full((4,4,3),128,"u1")
        img[0,0,0] = img[1,1,1] = 254
        raw = np.stack([aaa_bc.bc4(img[:,:,i].reshape(1,16)) for i in range(2)],1)
        self.assertTrue(aaa_bc.outside_disc(raw)[0])
        encoded = aaa_bc.compress(img,True)
        self.assertFalse(aaa_bc.outside_disc(np.frombuffer(encoded,"<u8").reshape(1,2))[0])
        blob = aaa_bc.ktx("normal",[raw.tobytes(),encoded,encoded],side=4)
        with self.assertRaisesRegex(ValueError,"disc"):
            aaa_bc.read_ktx("normal",blob,side=4)

    def test_mixed_chain_rejected(self):
        raw = (FOUNDRY/"Tank"/"model.vxm").read_bytes()
        at = 22
        for _ in range(2):
            at += 1+raw[at]
        length, = struct.unpack_from("<I",raw,at)
        albedo = raw[at+4:at+4+length]
        self.assertEqual(aaa_bc.texture_profile(albedo)["normal"],(141,2048))
        with self.assertRaises(ValueError):
            aaa_bc.read_ktx("albedo",albedo,side=4096)


class Frontline(unittest.TestCase):
    def test_frozen_grid_materials_and_fast_path(self):
        for kind,(_,_,dims,split,_) in UNITS.items():
            with self.subTest(kind=kind):
                body = frozen(kind)
                folder = FOUNDRY/kind
                path = folder/"model.vxm"
                stats = visual_stats(folder,path.read_bytes(),require_binding=True)
                data = read_vxm(path,include_mesh=True)
                self.assertEqual((data["version"],data["mm"],data["split"],len(data["frames"])),
                                 (3,200,split,1))
                self.assertEqual(stats["barrels"],body["frames"][0]["barrels"])
                self.assertEqual(stats["pivot_error_m"],0.)
                self.assertEqual(stats["turret_pivot_cells"],[dims[0]/2,split,dims[2]/2])
                sizes = dict(albedo=2048,normal=2048,orm=2048,burned_orm=1024,emissive=256)
                self.assertEqual({k:len(v) for k,v in data["maps"].items()},sizes)
                self.assertEqual(stats["map_sizes"],sizes)
                frame = data["frames"][0]
                self.assertEqual(frame["grid"].tobytes(),bytes.fromhex(body["frames"][0]["cells"]))
                self.assertEqual(frame["used"],frame["vertices"])
                for key in ("outside_owner_tris","cross_turret_y_tris","wrong_layer_tris",
                            "degenerate_tris","max_outside_owner_cells"):
                    self.assertEqual(frame["geometry"][key],0)
                self.assertEqual(stats["audit"],frame["geometry"])
                iv,it = frame["intact_vertices"],frame["intact_triangles"]
                self.assertTrue(18000<=len(it)<=45000)
                self.assertTrue(2.5<=frame["triangles"]/len(it)<=4)
                self.assertEqual(stats["intact_shield_tris"],np.count_nonzero(it["f"]&2))
                self.assertGreater(stats["liner_tris"],0)
                self.assertEqual(len(np.unique(it["v"])),len(iv))
                self.assertFalse(np.ptp(iv[it["v"],11],axis=1).any())
                self.assertTrue(((iv[:,6:8]>=0)&(iv[:,6:8]<=1)).all())
                for tri in (it,frame["mesh_triangles"]):
                    shield = (tri["f"]&vx.ENERGY_SHIELD_FLAG)!=0
                    self.assertEqual(shield.any(),kind in ("Base","EidolonTank"))
                    self.assertTrue((tri["l"][shield]==int(bool(split))).all())
                    self.assertTrue((tri["f"]&vx.TEAM_TINT_FLAG).any())
                p,_,_,_,f,layers,flags,pivot = vx.load_glb_merged(folder/"model.glb")
                order = np.argsort(it["l"]*4+it["f"],kind="stable")
                np.testing.assert_array_equal(layers,it["l"][order])
                np.testing.assert_array_equal(flags,it["f"][order])
                np.testing.assert_allclose(p[f],metres(iv,dims)[it["v"][order],:3],atol=1e-6)
                if split:
                    np.testing.assert_allclose(pivot,stats["turret_pivot_glb"],atol=1e-6)
                else:
                    self.assertIsNone(pivot)
                doc,binary = glb_chunks(folder/"model.glb")
                self.assertEqual([s["name"] for s in doc["scenes"]],["Intact","Damage"])
                self.assertEqual(doc["scene"],0)
                for mat in doc["materials"]:
                    if "shield_dome" in mat["name"]:
                        self.assertEqual(mat["alphaMode"],"BLEND")
                # Independently recover the second GLB scene and compare all CSR positions.
                sliced = frame["mesh_triangles"]
                for i in doc["scenes"][1]["nodes"]:
                    node = doc["nodes"][i]
                    layer = int(node["name"]=="turret_body")
                    for prim in doc["meshes"][node["mesh"]]["primitives"]:
                        mat = doc["materials"][prim["material"]]["name"]
                        flag = int("team" in mat)+2*int("shield_dome" in mat)
                        pos = vx._glb_read_accessor(doc,binary,prim["attributes"]["POSITION"])
                        idx = vx._glb_read_accessor(doc,binary,prim["indices"]).reshape(-1,3)
                        group = sliced[(sliced["l"]==layer)&(sliced["f"]==flag)]
                        expected = metres(frame["mesh_vertices"],dims)[group["v"],:3]
                        np.testing.assert_allclose(pos[idx]+node["translation"],expected,atol=1e-6)

    def test_stale_digest_even_if_lengths_match(self):
        folder = FOUNDRY/"Artillery"
        altered = bytearray((folder/"model.vxm").read_bytes())
        altered[-2] ^= 1
        with self.assertRaisesRegex(ValueError,"digest"):
            visual_stats(folder,altered,require_binding=True)


if __name__=="__main__":
    unittest.main()
