"""GPU-free tests of the Wave 2 packages, including both GLB render paths."""
import unittest

import numpy as np

from aaa_audit import glb_chunks, read_vxm
from aaa_fleet_p6 import metres
from aaa_fleet_p7 import UNITS, PITCH, frozen
from vxm2_to_foundry import FOUNDRY, read_cells, visual_stats
import vxm2_compile as vx

SHIELDED = {"TurretT2","PowerPlantT1","LightningTank"}
MAPS = dict(albedo=2048,normal=2048,orm=2048,burned_orm=1024,emissive=256)


class WaveTwo(unittest.TestCase):
    def test_pitch_and_volume(self):
        self.assertEqual(vx.ALLOWED_MM,(100,200,250,300,400,500))
        self.assertEqual(vx.MAX_VOLUME,96**3)
        self.assertEqual(vx.MAX_TRIS,500000)

    def test_foundry_pitch_guard(self):
        # Exercise the standard-library catalog reader separately from the codec.
        folder = FOUNDRY/"PowerPlantT1"
        data = bytearray((folder/"model.vxm").read_bytes())
        stats = visual_stats(folder,data,require_binding=True)
        expected = bytes.fromhex(frozen("PowerPlantT1")["frames"][0]["cells"])
        for mm in vx.ALLOWED_MM:
            data[6:8] = mm.to_bytes(2,"little")
            self.assertEqual(read_cells(data,dict(stats,mm=mm)),expected)
        data[6:8] = (251).to_bytes(2,"little")
        with self.assertRaisesRegex(ValueError,"pitch"):
            read_cells(data,dict(stats,mm=251))

    def test_autocannon(self):
        self.check_unit("TurretT1")

    def test_railgun(self):
        self.check_unit("TurretT2")

    def test_induction_plant(self):
        self.check_unit("PowerPlantT1")

    def test_foundry(self):
        self.check_unit("KilFactoryT1")

    def test_lightning(self):
        self.check_unit("LightningTank")

    def check_unit(self,kind):
        body = frozen(kind)
        _,_,dims,split,_ = UNITS[kind]
        folder = FOUNDRY/kind
        path = folder/"model.vxm"
        stats = visual_stats(folder,path.read_bytes(),require_binding=True)
        data = read_vxm(path,include_mesh=True)
        self.assertEqual((data["version"],data["mm"],data["split"],len(data["frames"])),
                         (3,PITCH[kind],split,1))
        self.assertEqual(stats["barrels"],body["frames"][0]["barrels"])
        self.assertEqual(stats["pivot_error_m"],0.)
        self.assertEqual(stats["turret_pivot_cells"],[dims[0]/2,split,dims[2]/2])
        self.assertEqual(stats["map_sizes"],MAPS)
        self.assertEqual({k:v.shape[:2] for k,v in data["maps"].items()},
                         {k:(n,n) for k,n in MAPS.items()})
        self.assertTrue(data["maps"]["emissive"].any())
        self.assertEqual(sum(stats["sections"].values()),path.stat().st_size)
        a = data["frames"][0]
        self.assertEqual(a["grid"].shape,dims[::-1])
        self.assertEqual(a["grid"].tobytes(),bytes.fromhex(body["frames"][0]["cells"]))
        self.assertEqual(a["used"],a["vertices"])
        self.assertEqual(a["geometry"],stats["audit"])
        for key in ("outside_owner_tris","cross_turret_y_tris","wrong_layer_tris",
                    "degenerate_tris","max_outside_owner_cells"):
            self.assertEqual(a["geometry"][key],0,key)
        self.assertTrue(20000<=a["intact_tris"]<=45000)
        self.assertTrue(2.5<=a["triangles"]/a["intact_tris"]<=4)
        self.assertEqual((a["intact_tris"],a["triangles"]),
                         (stats["intact_tris"],stats["sliced_tris"]))
        self.assertLess(a["triangles"],vx.MAX_TRIS)
        self.assertGreater(stats["liner_tris"],0)
        self.assertGreater(np.ptp(a["intact_vertices"][a["intact_triangles"]["v"],:3],axis=1).max(),1)
        self.assertEqual(stats["intact_shield_tris"],
                         np.count_nonzero(a["intact_triangles"]["f"]&vx.ENERGY_SHIELD_FLAG))

        doc,binary = glb_chunks(folder/"model.glb")
        self.assertEqual(doc["scene"],0)
        self.assertEqual([s["name"] for s in doc["scenes"]],["Intact","Damage"])
        pitch = PITCH[kind]/1000
        for scene,key in zip(doc["scenes"],("intact","mesh")):
            v,t = a[key+"_vertices"],a[key+"_triangles"]
            self.assertEqual(len(np.unique(t["v"])),len(v))
            self.assertFalse(np.ptp(v[t["v"],11],axis=1).any())
            self.assertTrue(((v[:,6:8]>=0)&(v[:,6:8]<=1)).all())
            self.assertTrue((t["f"]&vx.TEAM_TINT_FLAG).any())
            shield = (t["f"]&vx.ENERGY_SHIELD_FLAG)!=0
            self.assertEqual(shield.any(),kind in SHIELDED)
            self.assertTrue((t["l"][shield]==int(bool(split))).all())
            if split:
                heights = v[t["v"],1]
                self.assertTrue((heights[t["l"]==0]<=split).all())
                self.assertTrue((heights[t["l"]==1]>=split).all())
            expected = metres(v,dims,pitch)
            groups = set(zip(t["l"],t["f"]))
            for i in scene["nodes"]:
                node = doc["nodes"][i]
                layer = int(node["name"]=="turret_body")
                self.assertEqual(node["translation"],[0,layer*split*pitch,0])
                for prim in doc["meshes"][node["mesh"]]["primitives"]:
                    mat = doc["materials"][prim["material"]]
                    flag = int("team" in mat["name"])+2*int("shield_dome" in mat["name"])
                    groups.remove((layer,flag))
                    if flag&2:
                        self.assertEqual(mat["alphaMode"],"BLEND")
                    pos = vx._glb_read_accessor(doc,binary,prim["attributes"]["POSITION"])
                    idx = vx._glb_read_accessor(doc,binary,prim["indices"]).reshape(-1,3)
                    subset = t[(t["l"]==layer)&(t["f"]==flag)]
                    np.testing.assert_allclose(pos[idx]+node["translation"],
                                               expected[subset["v"],:3],atol=1e-6)
            self.assertFalse(groups)


if __name__=="__main__":
    unittest.main()
