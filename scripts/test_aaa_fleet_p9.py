"""Phase 9 control checks and post-publication regressions for the asset-tools Python."""
from collections import Counter
import unittest

import numpy as np

from aaa_audit import glb_chunks, read_vxm
from aaa_fleet_breach import impact
from aaa_fleet_p6 import metres
from aaa_fleet_p9 import COUNTS, PITCH, UNITS, VIEWS, frozen, sculpt
import pack_fleet_vpak as pack
import vxm2_compile as vx
from vxm2_to_foundry import FOUNDRY, visual_stats


class Controls(unittest.TestCase):
    def test_envelopes(self):
        for kind,(_,_,dims,split,_) in UNITS.items():
            with self.subTest(kind=kind):
                frame, = frozen(kind)["frames"]
                cells = np.frombuffer(bytes.fromhex(frame["cells"]),"u1").reshape(dims[::-1])
                occupied = np.argwhere(cells)[:,::-1]
                p,n,uv,tan,f,layers,flags = sculpt(kind).arrays(dims,split)
                self.assertTrue(np.isfinite(np.c_[p,n,uv,tan]).all())
                self.assertTrue((p.min(0)>=occupied.min(0)).all())
                self.assertTrue((p.max(0)<=occupied.max(0)+1).all())
                self.assertLessEqual(p[:,1].min(),.01)
                self.assertLess(occupied[:,1].max()+1-p[:,1].max(),1)
                self.assertTrue(((uv>=0)&(uv<=1)).all())
                self.assertTrue((flags&vx.TEAM_TINT_FLAG).any())
                self.assertEqual((flags&vx.ENERGY_SHIELD_FLAG).any(),kind=="KupelT4")
                self.assertEqual(set(layers),{0,1} if split else {0})
                block = vx.intact_block(p,n,uv,tan,f,flags,dims,split)
                _,tri,_ = vx.read_intact(block,0,dims,split)
                self.assertTrue(18000<=len(tri)<=42000,len(tri))

    def test_gun_datums(self):
        expected = {
            "ArtilleryT2": [[20,15,11],[43,16,12],0],
            "ArtilleryTurretT2": [[23,16,10],[44,22,17],0],
            "NuclearSilo": [[20,16,20],[26,48,26],1],
            "RazlomT3": [[18,10,21],[36,13,24],0],
        }
        for kind,barrel in expected.items():
            self.assertEqual(frozen(kind)["frames"][0]["barrels"],[barrel])

    def test_factory_approach(self):
        kind = "KilFactoryT4"
        dims,split = UNITS[kind][2:4]
        grid = bytes.fromhex(frozen(kind)["frames"][0]["cells"])
        self.assertFalse(np.frombuffer(grid,"u1").reshape(dims[::-1])[8:52,:32,:56].any())
        p,_,_,_,f,_,_ = sculpt(kind).arrays(dims,split)
        lo,hi = p[f].min(1),p[f].max(1)
        self.assertFalse(((lo[:,0]<56)&(lo[:,1]<32)&(lo[:,2]<52)&(hi[:,2]>8)).any())

    def test_t4_openings(self):
        # The weaver's tines never bridge the central gap. The four suspended
        # bells have individual fields, with a fifth cap over the central jewel.
        dims = UNITS["PryahaT4"][2]
        p,_,_,_,f,_,_ = sculpt("PryahaT4").arrays(dims,0)
        lo,hi = p[f].min(1),p[f].max(1)
        self.assertFalse(((hi[:,1]>26)&(lo[:,2]<58)&(hi[:,2]>26)).any())
        dims = UNITS["KupelT4"][2]
        p,_,_,_,f,_,flags = sculpt("KupelT4").arrays(dims,0)
        field = p[f[flags==vx.ENERGY_SHIELD_FLAG]].reshape(-1,3)
        for x,z,h in ((25,25,49.7),(25,42,49.7),(50,25,49.7),(50,42,49.7),(38,34,56.98)):
            self.assertTrue((np.linalg.norm(field-[x,h,z],axis=1)<1e-4).any())


class Published(unittest.TestCase):
    def test_packages(self):
        for kind in UNITS:
            with self.subTest(kind=kind):
                self.check_package(kind)

    def check_package(self,kind):
        body = frozen(kind)
        dims,split = UNITS[kind][2:4]
        folder = FOUNDRY/kind
        path = folder/"model.vxm"
        stats = visual_stats(folder,path.read_bytes(),require_binding=True)
        data = read_vxm(path,include_mesh=True)
        self.assertEqual((data["version"],data["mm"],data["split"],len(data["frames"])),
                         (3,PITCH[kind],split,1))
        self.assertEqual(stats["turret_pivot_cells"],[dims[0]/2,split,dims[2]/2])
        self.assertEqual(stats["pivot_error_m"],0.)
        self.assertEqual(stats["barrels"],body["frames"][0]["barrels"])
        self.assertEqual(sum(stats["sections"].values()),path.stat().st_size)
        self.assertEqual(stats["cells"],COUNTS[kind])
        sizes = dict(albedo=2048,normal=2048,orm=2048,burned_orm=1024,emissive=256)
        self.assertEqual(stats["map_sizes"],sizes)
        self.assertEqual({k:v.shape[:2] for k,v in data["maps"].items()},
                         {k:(n,n) for k,n in sizes.items()})
        self.assertGreater(data["maps"]["albedo"].std(),30)
        self.assertTrue(data["maps"]["emissive"].any())
        self.assertGreaterEqual(data["maps"]["burned_orm"][:,:,1].mean(),195)
        frame, = data["frames"]
        self.assertEqual(frame["grid"].shape,dims[::-1])
        self.assertEqual(frame["grid"].tobytes(),bytes.fromhex(body["frames"][0]["cells"]))
        self.assertEqual(frame["geometry"],stats["audit"])
        for key in ("outside_owner_tris","cross_turret_y_tris","wrong_layer_tris",
                    "degenerate_tris","max_outside_owner_cells"):
            self.assertEqual(stats["audit"][key],0,key)
        self.assertEqual(frame["used"],frame["vertices"])
        self.assertGreater(stats["liner_tris"],0)
        self.assertLessEqual(frame["triangles"],vx.MAX_TRIS)
        self.assertLessEqual(frame["vertices"],vx.MAX_VERTS)
        self.assertEqual((frame["intact_tris"],frame["triangles"]),
                         (stats["intact_tris"],stats["sliced_tris"]))
        vertices,wound = impact(frame,VIEWS[kind][2])
        self.assertLess(len(np.unique(wound["o"])),COUNTS[kind])
        self.assertGreater(wound["v"].max(),frame["vertices"])
        self.assertLess(wound["v"].max(),len(vertices))
        doc,buf = glb_chunks(folder/"model.glb")
        self.assertEqual(doc["scene"],0)
        self.assertEqual([s["name"] for s in doc["scenes"]],["Intact","Damage"])
        for scene,key in zip(doc["scenes"],("intact","mesh")):
            v,t = frame[key+"_vertices"],frame[key+"_triangles"]
            self.assertEqual(len(np.unique(t["v"])),len(v))
            self.assertTrue(((v[:,6:8]>=0)&(v[:,6:8]<=1)).all())
            self.assertTrue((t["f"]&vx.TEAM_TINT_FLAG).any())
            shield = np.count_nonzero(t["f"]&vx.ENERGY_SHIELD_FLAG)
            self.assertEqual(bool(shield),kind=="KupelT4")
            self.assertEqual(shield,stats["intact_shield_tris"] if key=="intact"
                             else stats["audit"]["energy_shield_tris"])
            groups = set(zip(t["l"],t["f"]))
            expected = metres(v,dims,PITCH[kind]/1000)
            self.assertEqual(len(scene["nodes"]),1+bool(split))
            for i in scene["nodes"]:
                node = doc["nodes"][i]
                layer = int(node["name"]=="turret_body")
                offset = node["translation"]
                np.testing.assert_allclose(offset,[0,layer*split*PITCH[kind]/1000,0],atol=1e-7)
                for prim in doc["meshes"][node["mesh"]]["primitives"]:
                    mat = doc["materials"][prim["material"]]
                    flag = int("team" in mat["name"])+2*int("shield_dome" in mat["name"])
                    groups.remove((layer,flag))
                    if flag&2:
                        self.assertEqual(mat["alphaMode"],"BLEND")
                    pos = vx._glb_read_accessor(doc,buf,prim["attributes"]["POSITION"])
                    idx = vx._glb_read_accessor(doc,buf,prim["indices"]).reshape(-1,3)
                    ids = t["v"][(t["l"]==layer)&(t["f"]==flag)]
                    np.testing.assert_allclose(pos[idx]+offset,expected[ids,:3],atol=1e-6)
            self.assertFalse(groups)

    def test_fleet(self):
        pack.verify()
        formats = Counter()
        for kind in pack.catalog(FOUNDRY):
            with (FOUNDRY/kind/"model.vxm").open("rb") as stream:
                header = stream.read(5)
                formats[header if header.startswith(b"VXM2") else header[:4]] += 1
        self.assertEqual(formats,{b"VXM2\x03":26,b"VXM1":11})


if __name__=="__main__":
    unittest.main()
