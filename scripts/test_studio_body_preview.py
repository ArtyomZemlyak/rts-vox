"""Memory-only checks for the standalone body transfer, no model compilation."""
from base64 import b64decode
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import numpy as np

if __package__:
    from . import studio_body_preview as preview
else:
    import studio_body_preview as preview


def unroll(encoded):
    out = []
    value = shift = previous = 0
    for b in encoded:
        value |= (b & 127) << shift
        if b < 128:
            previous += (value >> 1) ^ -(value & 1)
            out.append(previous)
            value = shift = 0
        else:
            shift += 7
    if shift:
        raise AssertionError("incomplete delta")
    return out


class BodyPreviewTest(unittest.TestCase):
    def test_two_scenes_keep_their_metric_bearing_at_each_pitch(self):
        import studio_bodies
        for key in preview.CUSTOM:
            for scale in (1,2):
                info = studio_bodies.identity(key, "default", scale)
                split = {"ranger": 12, "scout": 10}.get(key, 0)
                self.assertEqual(info["split"],split)
                info["turret_pivot_glb"] = [0,split*scale/10,0]
                roots, scenes = [], []
                for name in ("Intact","Damage"):
                    ids = [len(roots)]
                    roots.append(dict(name="hull_body", translation=[0,0,0]))
                    if split:
                        ids.append(len(roots))
                        roots.append(dict(name="turret_body", translation=info["turret_pivot_glb"]))
                    scenes.append(dict(name=name, nodes=ids))
                doc = dict(nodes=roots, scenes=scenes, extras={"vxm2":dict(info)})
                preview._check_bearing(doc,info)
                if split:
                    roots[-1]["translation"] = [0,0,0]
                    with self.assertRaisesRegex(ValueError,"bearing"):
                        preview._check_bearing(doc,info)
                    roots[-1]["translation"] = info["turret_pivot_glb"]
                    scenes[0]["nodes"].pop()
                    with self.assertRaisesRegex(ValueError,"bearing"):
                        preview._check_bearing(doc,info)
                else:
                    doc["extras"]["vxm2"]["split"] = 12
                    with self.assertRaisesRegex(ValueError,"bearing"):
                        preview._check_bearing(doc,info)

    def test_delta_preserves_large_and_decreasing_indices(self):
        data = np.array([0, 65536, 499999, 3, 2, 1, 0, 131072, 45001], dtype="<u4")
        packed = preview._indices(data)
        self.assertEqual(unroll(packed), data.tolist())
        self.assertLess(len(packed), data.nbytes)

    def test_packed_vertices_material_order_and_uv_extent(self):
        v = np.zeros((4,12),"<f4")
        v[:,:3] = [[0,0,0],[0,0,4],[12,0,0],[12,6,4]]
        v[:,4] = 1
        v[:,8] = 1
        v[:,11] = [-1,1,1,-1]
        v[:,6:8] = [[-.1,0],[0,1],[2,.25],[1,1]]
        t = np.array([([0,1,2],1),([1,3,2],0)],dtype=[("v","<u4",3),("f","u1")])
        packed = preview._mesh(v,t,[12,6,4])
        self.assertEqual(packed["counts"], [1,1,0,0])
        self.assertEqual(unroll(b64decode(packed["indices"])), [1,3,2,0,1,2])
        raw = b64decode(packed["vertices"])
        self.assertEqual(len(raw),14*len(v))
        rows = np.frombuffer(raw,"u1").reshape(-1,14)
        self.assertEqual((rows[:,13]>>7).tolist(), [1,0,0,1])
        unpacked = np.column_stack([struct.unpack_from("<5H",raw,14*i) for i in range(len(v))]).T
        np.testing.assert_allclose(unpacked[:,:3]/65535*[12,6,4],v[:,:3],atol=.0001)
        lo,span = np.reshape(packed["uv"],(2,2))
        np.testing.assert_allclose(unpacked[:,3:]/65535*span+lo,v[:,6:8],atol=.00003)

    def test_mip_extent_stops_before_allocation(self):
        raw = bytearray(512)
        raw[:12] = preview.aaa_bc.MAGIC
        struct.pack_into("<4I",raw,12,146,1,2048,2048)
        struct.pack_into("<QQQ",raw,80+2*24,400,1,2**40)
        with self.assertRaisesRegex(ValueError,"mip extent"):
            preview._mip("albedo",memoryview(raw),512)

    def test_only_known_catalog_leaves_selected(self):
        items = []
        for key in preview.STOCK+preview.CUSTOM:
            row = preview.MODELS[key][0]
            models = [dict(variant=v,scale=s,size=[1,2,3]) for v in row["variants"] for s in row["scales"]]
            items.append(dict(id=key,models=models))
        data = dict(items=items,plan={"body_dir":"never/selected"})
        with TemporaryDirectory() as tmp, patch.object(preview, "_add") as add:
            root = Path(tmp)
            leaf = root/"ranger"/"energy"/"1"
            leaf.mkdir(parents=True)
            for name in ("model.glb","model.vxm","stats.json"):
                (leaf/name).touch()
            preview.attach(data, root, root)
            keys = [call.args[2:5] for call in add.call_args_list]
            self.assertEqual(keys,[(k,"default",1) for k in preview.STOCK]+[("ranger","energy",1)])


if __name__ == "__main__":
    unittest.main()
