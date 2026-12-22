"""Wave 5 controls and binary checks. Published packages also exercise the host codecs."""
import json
import struct
import unittest
from unittest.mock import Mock

import aaa_fleet_p10a as wave
import foundry_fleet as fleet
import pack_fleet_vpak as pack
from vxm2_to_foundry import FOUNDRY, read_cells, read_frames


def sample():
    """Independent two-frame layout with identical Y coordinates on different layers."""
    raw = (FOUNDRY/"Tank/model.vxm").read_bytes()
    end = 22
    for _ in range(2):
        end += 1+raw[end]
    for _ in range(5):
        end += 4+struct.unpack_from("<I",raw,end)[0]
    data = bytearray(raw[:end])
    data[8:10] = bytes([1,2])
    vertices = b"".join(struct.pack("<12f",x,1,z,0,1,0,x,z,1,0,0,-1)
                        for x,z in ((0,0),(0,1),(1,0)))
    for layer in (1,0):
        data += struct.pack("<3BHIBI",1,2,1,1,1,17,3)+vertices
        data += struct.pack("<4IHBB",1,0,1,2,0,layer,1)
    for layer in (1,0):
        data += struct.pack("<II",3,1)+vertices+struct.pack("<3IBB",0,1,2,layer,1)
    return data


class Controls(unittest.TestCase):
    def test_frozen_forms(self):
        forms = []
        self.assertEqual(len(wave.UNITS),8)
        self.assertEqual(sum(v[2] for v in wave.UNITS.values()),38)
        for key in wave.UNITS:
            body = wave.frozen(key)
            self.assertEqual(len(fleet.compute_frame_transforms(body)),len(body["frames"]))
            self.assertEqual(len(body["legs"]),4 if key in ("Iris","Strider") else 0)
            self.assertTrue(all(any(bytes.fromhex(f["cells"])) for f in body["frames"]))
            if body["kind"]=="SkobaDrone":
                forms.append((key.partition("/")[2] or None,body))
        fleet.validate_form_set("SkobaDrone",sorted(forms,key=lambda f: (None,"compact","cargo").index(f[0])))
        self.assertEqual(len({f["frames"][0]["cells"] for _,f in forms}),3)

    def test_frame_order_and_split(self):
        data = sample()
        frames = read_frames(data,expected_frames=2)
        self.assertEqual([frame["split"] for frame in frames],[1,0])
        stats = dict(mm=200,turret_y=1,frames=[dict(dims=[1,2,1],cells=1)]*2)
        self.assertEqual(read_cells(data,stats,frame_index=1),bytes([0,17]))
        with self.assertRaises(ValueError):
            read_frames(data,expected_frames=1)
        for broken in (data[:-1],data+b"x"):
            with self.assertRaises(ValueError):
                read_frames(broken)
        for offset in (-2,-2-2*(8+144+14)):
            broken = data.copy()
            broken[offset] = 1
            with self.assertRaisesRegex(ValueError,"triangle|split"):
                read_frames(broken)
        # Move one vertex of the child's sliced mesh out of its sole cell.
        struct.pack_into("<f",data,-2*(8+144+14)-16-4-144,1.5)
        with self.assertRaisesRegex(ValueError,"outside owner"):
            read_frames(data)

    def test_catalogue(self):
        keys = pack.catalog(FOUNDRY)
        self.assertEqual(len(keys),37)
        self.assertTrue(set(wave.UNITS)<=set(keys))
        self.assertEqual(set(pack.VARIANTS),{k for k in wave.UNITS if "/" in k})


class Compiler(unittest.TestCase):
    def test_round_trip(self):
        import numpy as np
        import vxm2_compile as vx
        from aaa_fleet_p6 import published_maps
        maps = published_maps("Tank")
        # A child sitting above the root bearing still has local layer zero.
        p = np.array([[0,1.25,0],[0,1.25,1],[1,1.25,0]],float)
        n = np.tile([0.,1.,0.],(3,1))
        uv = p[:,[0,2]]
        f = np.array([[0,1,2]])
        tan = vx.compute_tangents(p,n,uv,f)
        verts = np.column_stack((p,n,uv,tan))
        dims = (1,2,1)
        frames = []
        for split in (1,0):
            block = vx.intact_block(p,n,uv,tan,f,[1],dims,split)
            frames.append(vx.MeshFrame(dims,[(0,1,0,17)],verts,[(0,1,2,0,split,1)],block))
        args = (200,1,4.5,1,1,"Test","Rig",maps["albedo"],maps["normal"],maps["orm"],maps["emissive"])
        sink = Mock()
        vx.write_vxm2_frames(sink,*args,frames,burned_orm=maps["burned_orm"])
        raw, = sink.write_bytes.call_args.args
        self.assertEqual(raw[:10],struct.pack("<4sBBHBB",b"VXM2",3,1,200,1,2))
        self.assertEqual(len(raw),44+7+sum(map(len,maps.values()))+2*(13+5+144+16+8+144+14))
        self.assertEqual([f["grid"] for f in read_frames(raw)],[bytes([0,17])]*2)
        with self.assertRaisesRegex(ValueError,"intact"):
            vx.write_vxm2_frames(sink,*args,[frames[0],vx.MeshFrame(dims,[],verts,[])],
                                 burned_orm=maps["burned_orm"])
        # The old entry point and the new one must produce identical bytes.
        vx.write_vxm2(sink,*args,dims,frames[0].cell_records,verts,frames[0].tris,
                      intact=frames[0].intact,burned_orm=maps["burned_orm"])
        single, = sink.write_bytes.call_args.args
        vx.write_vxm2_frames(sink,*args,frames[:1],burned_orm=maps["burned_orm"])
        self.assertEqual(single,sink.write_bytes.call_args.args[0])


class Published(unittest.TestCase):
    def test_wave(self):
        from PIL import Image
        import numpy as np
        from aaa_audit import read_vxm
        for key in wave.UNITS:
            with self.subTest(key=key):
                folder = FOUNDRY/key
                body = wave.frozen(key)
                stats = json.loads((folder/"stats.json").read_bytes())
                actual = read_vxm(folder/"model.vxm",include_mesh=True)
                self.assertEqual(actual["labels"],list(wave.UNITS[key][:2]))
                self.assertEqual(actual["version"],3)
                self.assertEqual(actual["mm"],200)
                self.assertEqual(stats["pivot_error_m"],0.)
                self.assertGreater(stats["audit"]["team_tint_tris"],0)
                self.assertEqual(stats["map_sizes"],dict(albedo=2048,normal=2048,orm=2048,
                                                        burned_orm=1024,emissive=256))
                self.assertEqual(stats["texture_bytes"],actual["qoi_bytes"])
                for name,side in stats["map_sizes"].items():
                    self.assertEqual(actual["maps"][name].shape[:2],(side,side))
                self.assertGreater(actual["maps"]["emissive"][:,:,:3].max(),100)
                for i,(frame,src) in enumerate(zip(actual["frames"],body["frames"],strict=True)):
                    self.assertEqual(frame["grid"].tobytes(),bytes.fromhex(src["cells"]))
                    self.assertEqual(frame["used"],frame["vertices"])
                    self.assertEqual(frame["mixed_w"],0)
                    self.assertEqual(frame["geometry"]["max_outside_owner_cells"],0)
                    self.assertEqual(stats["frames"][i]["attach"],src["attach"])
                    self.assertGreater(frame["intact_tris"],0)
                    occ = np.argwhere(frame["grid"])[:,::-1]
                    p = frame["intact_vertices"][:,:3]
                    self.assertTrue((p.min(0)>=occ.min(0)).all())
                    self.assertTrue((p.max(0)<=occ.max(0)+1).all())
                    layers = {0,1} if i==0 and body["split"] else {0}
                    for stream in ("intact","mesh"):
                        self.assertEqual(set(frame[stream+"_triangles"]["l"]),layers)
                intact,err = wave.assemble(body,actual["frames"],"intact")
                self.assertAlmostEqual(err,0.,places=9)
                sliced,_ = wave.assemble(body,actual["frames"],"mesh")
                doc,_,error = wave.check_glb(folder/"model.glb",intact,sliced,stats)
                self.assertEqual(error,0.)
                self.assertEqual(doc["extras"]["vxm2"],stats)
                self.assertEqual(doc["extras"]["body_sha256"],wave.UNITS[key][3])
                for view in ("front","rear","damage"):
                    for ext in ("png","preview.jpg"):
                        with Image.open(wave.PROOF/f"{wave.stem(key)}-{view}.{ext}") as image:
                            image.verify()

    def test_pack_and_variants(self):
        published = set()
        legacy = set()
        for key in pack.catalog(FOUNDRY):
            with (FOUNDRY/key/"model.vxm").open("rb") as stream:
                head = stream.read(5)
            if head[:4]==b"VXM1":
                legacy.add(key)
            else:
                self.assertEqual(head,b"VXM2\x03",key)
                published.add(key)
        self.assertGreaterEqual(len(published),34)
        self.assertLessEqual(len(legacy),3)
        self.assertTrue(wave.UNITS.keys()<=published)
        self.assertGreaterEqual(sum("/" not in k for k in published),32)
        fleet.validate_existing_kind(FOUNDRY,"SkobaDrone")
        pack.verify()


if __name__=="__main__":
    unittest.main()
