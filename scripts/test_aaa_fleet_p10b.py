"""Wave 6 rig, package, studio and final FLPK acceptance tests."""
import json
import math
import unittest

import aaa_fleet_p10b as wave
import foundry_fleet as fleet
import pack_fleet_vpak as pack
from vxm2_to_foundry import FOUNDRY, read_frames, visual_stats


class Controls(unittest.TestCase):
    def test_dimensional_masters(self):
        for kind,count,mm,legs,cells in (("Commander",19,200,2,22114),
                                        ("Spider",25,200,8,52166),
                                        ("Walker04",31,500,2,23771)):
            with self.subTest(kind=kind):
                body = wave.frozen(kind)
                self.assertEqual(len(body["frames"]),count)
                self.assertEqual(len(body["legs"]),legs)
                self.assertEqual(len(fleet.compute_frame_transforms(body)),count)
                self.assertEqual(body["mm"],mm)
                grids = [bytes.fromhex(f["cells"]) for f in body["frames"]]
                self.assertEqual(sum(len(g)-g.count(0) for g in grids),cells)
                # The damage demo must strike the physical body even at minimum jitter.
                x,y,_ = body["frames"][0]["size"]
                hit = wave.VIEWS[kind][2]
                self.assertTrue(any(c and math.dist((i%x+.5,i//x%y+.5,i//(x*y)+.5),hit[:3])
                                    < hit[3]-.52 for i,c in enumerate(grids[0])))
                if kind=="Walker04":
                    self.assertEqual([body["frames"][j]["attach"]["carrier"]
                                      for j in (11,15,19,23)],[27,28,29,30])

    def test_strict_limits(self):
        small = dict.fromkeys(wave.COUNTS,100)
        wave.check_budget(small,1024)
        for key in wave.COUNTS:
            with self.subTest(key=key),self.assertRaisesRegex(ValueError,"Engine mesh"):
                wave.check_budget({**small,key:750_000},1024)
        with self.assertRaisesRegex(ValueError,"Engine byte"):
            wave.check_budget(small,64*1024**2)
        with self.assertRaisesRegex(ValueError,"Studio"):
            wave.check_budget(small,55*1024**2)


class Published(unittest.TestCase):
    def test_titans(self):
        import numpy as np
        from PIL import Image
        from aaa_audit import read_vxm
        for kind,(title,call,count,sha) in wave.UNITS.items():
            with self.subTest(kind=kind):
                folder = FOUNDRY/kind
                body = wave.frozen(kind)
                raw = (folder/"model.vxm").read_bytes()
                self.assertEqual(raw[:5],b"VXM2\x03")
                self.assertLess(len(raw),64*1024*1024)
                self.assertLess(len(raw),55*1024*1024)
                frames = read_frames(raw,expected_frames=count)
                stats = visual_stats(folder,raw,require_binding=True,frames=frames)
                self.assertEqual(stats,json.loads((folder/"stats.json").read_bytes()))
                for key in ("sliced_verts","sliced_tris","intact_verts","intact_tris"):
                    total = sum(f[key] for f in frames)
                    self.assertEqual(stats[key],total)
                    self.assertLess(total,750_000,key)
                    self.assertLess(total,650_000,key)
                self.assertEqual(stats["pivot_error_m"],0.)
                self.assertGreater(stats["audit"]["team_tint_tris"],0)
                self.assertEqual(stats["audit"]["outside_owner_tris"],0)
                self.assertEqual(stats["audit"]["max_outside_owner_cells"],0)
                self.assertEqual(stats["cells"],wave.PHYSICS[kind][1])
                actual = read_vxm(folder/"model.vxm",include_mesh=True)
                self.assertEqual(actual["labels"],[title,call])
                self.assertEqual(actual["mm"],body["mm"])
                self.assertEqual(actual["qoi_bytes"],stats["texture_bytes"])
                sizes = dict(albedo=2048,normal=2048,orm=2048,burned_orm=1024,emissive=256)
                self.assertEqual(stats["map_sizes"],sizes)
                for name,side in sizes.items():
                    self.assertEqual(actual["maps"][name].shape[:2],(side,side))
                self.assertGreater(actual["maps"]["emissive"][:,:,:3].max(),100)
                meshes = actual["frames"]
                for i,(frame,src,spec) in enumerate(zip(meshes,body["frames"],stats["frames"],strict=True)):
                    self.assertEqual(frame["grid"].tobytes(),bytes.fromhex(src["cells"]))
                    self.assertEqual(frame["used"],frame["vertices"])
                    self.assertEqual(frame["mixed_w"],0)
                    self.assertEqual(frame["geometry"]["max_outside_owner_cells"],0)
                    self.assertEqual(spec["attach"],src["attach"])
                    self.assertEqual(spec["barrels"],src["barrels"])
                    self.assertGreater(frame["intact_tris"],0)
                    occ = np.argwhere(frame["grid"])[:,::-1]
                    p = frame["intact_vertices"][:,:3]
                    self.assertTrue((p.min(0)>=occ.min(0)).all())
                    self.assertTrue((p.max(0)<=occ.max(0)+1).all())
                    layers = {0,1} if i==0 and body["split"] else {0}
                    for stream in ("intact","mesh"):
                        self.assertEqual(set(frame[stream+"_triangles"]["l"]),layers)
                intact,err = wave.assemble(body,meshes,"intact")
                self.assertAlmostEqual(err,0.,places=9)
                sliced,_ = wave.assemble(body,meshes,"mesh")
                doc,_,error = wave.check_glb(folder/"model.glb",intact,sliced,stats)
                self.assertEqual(error,0.)
                self.assertEqual(doc["extras"]["body_sha256"],sha)
                self.assertTrue(doc["extras"]["intact_scene"])
                self.assertEqual(doc["scene"],0)
                for view in ("front","rear","damage"):
                    for ext in ("png","preview.jpg"):
                        with Image.open(wave.PROOF/f"{kind}-{view}.{ext}") as image:
                            image.verify()

    def test_complete_pack(self):
        self.assertEqual(set(wave.inventory()),set(fleet.CANONICAL_KINDS))
        pack.verify()
        with pack.OUTPUT.open("rb") as stream:
            magic,version,count,_,_ = pack.HEADER.unpack(stream.read(pack.HEADER.size))
            self.assertEqual((magic,version,count),(b"FLPK",1,37))
            rows = list(pack.ROW.iter_unpack(stream.read(count*pack.ROW.size)))
            self.assertEqual([name.rstrip(b"\0").decode() for name,*_ in rows],pack.catalog(FOUNDRY))
            for name,offset,length,_ in rows:
                stream.seek(offset)
                self.assertEqual(stream.read(5),b"VXM2\x03",name)
                self.assertLess(length,64*1024**2)


if __name__=="__main__":
    unittest.main()
