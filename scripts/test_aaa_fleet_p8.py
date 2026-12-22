"""Wave 3 regression tests. Run with the asset-tools Python after publishing."""
from collections import Counter
import unittest

import numpy as np

from aaa_audit import glb_chunks, read_vxm
from aaa_fleet_p6 import metres
from aaa_fleet_p8 import UNITS, PITCH, COUNTS, VIEWS, frozen, sculpt
from aaa_fleet_breach import impact
import pack_fleet_vpak as pack
import vxm2_compile as vx
from vxm2_to_foundry import FOUNDRY, visual_stats


class WaveThree(unittest.TestCase):
    def test_control_envelopes(self):
        for kind,(_,_,dims,split,_) in UNITS.items():
            with self.subTest(kind=kind):
                frozen(kind)
                p,n,uv,tan,f,layers,flags = sculpt(kind).arrays(dims,split)
                self.assertTrue(np.isfinite(np.c_[p,n,uv,tan]).all())
                self.assertTrue((p>=0).all() and (p<=dims).all())
                self.assertLessEqual(p[:,1].min(),.01)
                self.assertLess(dims[1]-p[:,1].max(),2)
                self.assertTrue((flags&vx.TEAM_TINT_FLAG).any())
                self.assertEqual((flags&vx.ENERGY_SHIELD_FLAG).any(),kind=="PowerPlantT3")
                self.assertFalse(layers.any())

    def test_loading_clearance(self):
        # No triangle may project into the air above any of the eight 16 x 8 pads.
        name = "GrebenStorage"
        p,_,_,_,f,_,_ = sculpt(name).arrays(UNITS[name][2],0)
        low,high = p[f].min(1),p[f].max(1)
        for x,h in ((3,13),(22,52)):
            for z in (5,15,25,35):
                blocked = ((low[:,0]<x+16)&(high[:,0]>x)&(high[:,1]>h)&
                           (low[:,2]<z+4)&(high[:,2]>z-4))
                self.assertFalse(blocked.any(),(x,h,z))

    def test_packages(self):
        for kind in UNITS:
            with self.subTest(kind=kind):
                self.check_package(kind)

    def check_package(self,kind):
        body = frozen(kind)
        folder = FOUNDRY/kind
        path = folder/"model.vxm"
        stats = visual_stats(folder,path.read_bytes(),require_binding=True)
        # read_ktx validates every mip, including the BC5 endpoint Cartesian product.
        data = read_vxm(path,include_mesh=True)
        self.assertEqual((data["version"],data["mm"],data["split"],len(data["frames"])),
                         (3,PITCH[kind],0,1))
        dims = UNITS[kind][2]
        self.assertEqual(stats["turret_pivot_cells"],[dims[0]/2,0,dims[2]/2])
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
        frame = data["frames"][0]
        self.assertEqual(frame["grid"].shape,dims[::-1])
        self.assertEqual(frame["grid"].tobytes(),bytes.fromhex(body["frames"][0]["cells"]))
        self.assertEqual(frame["geometry"],stats["audit"])
        for key in ("outside_owner_tris","cross_turret_y_tris","wrong_layer_tris",
                    "degenerate_tris","max_outside_owner_cells"):
            self.assertEqual(stats["audit"][key],0,key)
        self.assertEqual(frame["used"],frame["vertices"])
        self.assertGreater(stats["liner_tris"],0)
        self.assertGreater(frame["triangles"],frame["intact_tris"])
        self.assertLessEqual(frame["triangles"],vx.MAX_TRIS)
        self.assertLessEqual(frame["vertices"],vx.MAX_VERTS)
        self.assertEqual((frame["intact_tris"],frame["triangles"]),
                         (stats["intact_tris"],stats["sliced_tris"]))
        _,wound = impact(frame,VIEWS[kind][2])
        self.assertLess(len(np.unique(wound["o"])),COUNTS[kind])
        self.assertGreater(wound["v"].max(),frame["vertices"])
        doc,buf = glb_chunks(folder/"model.glb")
        self.assertEqual(doc["scene"],0)
        self.assertEqual([s["name"] for s in doc["scenes"]],["Intact","Damage"])
        for scene,key in zip(doc["scenes"],("intact","mesh")):
            v,t = frame[key+"_vertices"],frame[key+"_triangles"]
            self.assertEqual(len(np.unique(t["v"])),len(v))
            self.assertTrue(((v[:,6:8]>=0)&(v[:,6:8]<=1)).all())
            self.assertFalse(t["l"].any())
            self.assertTrue((t["f"]&vx.TEAM_TINT_FLAG).any())
            shield = np.count_nonzero(t["f"]&vx.ENERGY_SHIELD_FLAG)
            self.assertEqual(bool(shield),kind=="PowerPlantT3")
            self.assertEqual(shield,stats["intact_shield_tris"] if key=="intact"
                             else stats["audit"]["energy_shield_tris"])
            groups = set(t["f"])
            expected = metres(v,dims,PITCH[kind]/1000)
            for i in scene["nodes"]:
                node = doc["nodes"][i]
                self.assertEqual(node["translation"],[0,0,0])
                for prim in doc["meshes"][node["mesh"]]["primitives"]:
                    mat = doc["materials"][prim["material"]]
                    flag = int("team" in mat["name"])+2*int("shield_dome" in mat["name"])
                    groups.remove(flag)
                    if flag&2:
                        self.assertEqual(mat["alphaMode"],"BLEND")
                    pos = vx._glb_read_accessor(doc,buf,prim["attributes"]["POSITION"])
                    idx = vx._glb_read_accessor(doc,buf,prim["indices"]).reshape(-1,3)
                    np.testing.assert_allclose(pos[idx],expected[t["v"][t["f"]==flag],:3],atol=1e-6)
            self.assertFalse(groups)

    def test_fleet(self):
        pack.verify()
        formats = Counter()
        for kind in pack.catalog(FOUNDRY):
            with (FOUNDRY/kind/"model.vxm").open("rb") as stream:
                header = stream.read(5)
                formats[header if header.startswith(b"VXM2") else header[:4]] += 1
        self.assertEqual(formats,{b"VXM2\x03":19,b"VXM1":18})


if __name__=="__main__":
    unittest.main()
