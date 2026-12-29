"""Small in-memory mesh fixtures for Studio's optional CPU previews."""

import base64
from io import BytesIO
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

try:
    import numpy as np
    from PIL import Image, features
except ModuleNotFoundError as error:
    raise unittest.SkipTest("Studio previews require numpy and Pillow") from error

if __package__:
    from . import studio_previews as previews
else:
    import studio_previews as previews


def triangle_glb():
    """A blue-team panel in a translated node plus an unusable Damage scene."""
    payload = bytearray()
    views, accessors, images = [], [], []

    def append(raw):
        views.append(dict(buffer=0, byteOffset=len(payload), byteLength=len(raw)))
        payload.extend(raw)
        payload.extend(b"\0"*((-len(payload)) % 4))
        return len(views)-1

    def attribute(values, kind):
        index = kind == "SCALAR"
        data = np.asarray(values, "<u4" if index else "<f4")
        accessors.append(dict(bufferView=append(data.tobytes()), count=len(data),
                              type=kind, componentType=5125 if index else 5126))
        return len(accessors)-1

    for pixel in ((112, 112, 112), (128, 128, 255), (255, 131, 77), (0, 0, 0)):
        stream = BytesIO()
        Image.new("RGB", (2, 2), pixel).save(stream, "WEBP", lossless=True)
        images.append(dict(bufferView=append(stream.getvalue()), mimeType="image/webp"))
    attrs = dict(POSITION=attribute([(0, 0, 0), (1, 0, 0), (0, 1, 0)], "VEC3"),
                 NORMAL=attribute([(0, 0, 1)]*3, "VEC3"),
                 TEXCOORD_0=attribute([(.5, .5)]*3, "VEC2"),
                 TANGENT=attribute([(1, 0, 0, 1)]*3, "VEC4"))
    prim = dict(attributes=attrs, indices=attribute([0, 1, 2], "SCALAR"), material=0)
    doc = dict(asset=dict(version="2.0"), scene=1, accessors=accessors, images=images,
               buffers=[dict(byteLength=len(payload))], bufferViews=views,
               materials=[dict(name="team")], meshes=[dict(primitives=[prim])],
               scenes=[dict(nodes=[1], name="Damage"), dict(nodes=[0], name="Intact")],
               nodes=[dict(mesh=0, translation=[3, 2, 1]), dict(mesh=999)])
    meta = json.dumps(doc).encode()
    meta += b" "*((-len(meta)) % 4)
    return (struct.pack("<4sIII4s", b"glTF", 2, 28+len(meta)+len(payload), len(meta), b"JSON")
            + meta + struct.pack("<I4s", len(payload), b"BIN\0") + payload)


def triangle_rsh(offset=0):
    rail = previews.rail_sculpt
    vertices = np.zeros(3, rail.VERTEX)
    vertices["position"] = [(0, 0, 0), (200+offset, 0, 0), (0, 200, 0)]
    vertices["normal"] = (0, 0, 127)
    vertices["tangent"] = (127, 0, 0, 1)
    vertices["ao"] = 255
    vertices["uv"] = (8192, 8192)
    return rail.encode(vertices, np.array([[0, 1, 2]], "<u4"))


class StudioPreviews(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.cache = self.root / "cache"

    def source(self, family, name, raw):
        target = previews._sources(self.root, family, name)[0]
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(raw)
        return target

    def test_raster_occlusion_and_shared_edges(self):
        p = np.array([[0, 0, 1], [0, 4, 1], [4, 0, 1], [4, 4, 1],
                      [0, 0, 3], [0, 4, 3], [4, 0, 3]], "f")
        faces = np.array([[4, 5, 6], [0, 1, 2], [2, 1, 3], [0, 0, 0]], "i")
        depth, winners, _ = previews._raster(p, faces, 4, 4)
        self.assertTrue((winners >= 0).all())
        self.assertEqual(depth[0], 3)
        self.assertEqual(depth[-1], 1)
        self.assertEqual(winners[0], 0)

    @unittest.skipUnless(features.check("webp"), "Pillow needs WebP support")
    def test_default_scene_textures_team_and_determinism(self):
        source = self.source("foundry", "Tank", triangle_glb())
        mesh = previews._foundry(source)
        points, faces, flags, maps = mesh
        np.testing.assert_allclose(points[0, :3], [3, 2, 1])
        self.assertEqual(faces.tolist(), [[0, 1, 2]])
        self.assertEqual(flags.tolist(), [previews.vxm.TEAM_TINT_FLAG])
        self.assertEqual(len(maps), 4)
        with patch.multiple(previews, SIZE=(64, 40), WIDTH=96, HEIGHT=60, SUN_SIZE=80):
            image = previews._render(mesh, "Tank")
            self.assertEqual(image.tobytes(), previews._render(mesh, "Tank").tobytes())
        pixels = np.array(image)
        solid = pixels[pixels[:, :, 3] == 255]
        self.assertGreater(len(solid), 100)
        self.assertGreater(solid[:, 2].mean(), solid[:, 0].mean())

    def test_rail_bogie_and_trucks(self):
        bogie = self.source("rail", "Bogie", triangle_rsh())
        loco = self.source("rail", "RailLoco", triangle_rsh())
        data, _, _, _ = previews._rail("Bogie", [bogie])
        self.assertAlmostEqual(data[1, 0], 1)
        data, faces, _, _ = previews._rail("RailLoco", [loco, bogie])
        self.assertEqual(len(faces), 3)
        self.assertGreater(data[:, 0].max(), 95)

    @unittest.skipUnless(features.check("webp"), "Pillow needs WebP support")
    def test_selection_cache_invalidation_and_repair(self):
        bogie = self.source("rail", "Bogie", triangle_rsh())
        self.source("rail", "RailLoco", triangle_rsh())
        rows = [dict(family="rail", id="RailLoco"), dict(family="foundry", id="Tank"),
                dict(family="world", id="test")]

        def attach():
            return previews.attach_previews(rows, root=self.root, cache_dir=self.cache,
                                            only=["rail:RailLoco"])

        image = Image.new("RGBA", previews.SIZE, (60, 80, 90, 127))
        with patch.object(previews, "_render", return_value=image) as render:
            self.assertEqual(attach(), 1)
            self.assertFalse(any("preview" in row for row in rows[1:]))
            prefix, payload = rows[0]["preview"].split(",")
            self.assertEqual(prefix, "data:image/webp;base64")
            with Image.open(BytesIO(base64.b64decode(payload, validate=True))) as im:
                self.assertEqual(im.size, previews.SIZE)
                self.assertEqual(im.mode, "RGBA")
            attach()
            self.assertEqual(render.call_count, 1)
            next(self.cache.glob("*.webp")).write_bytes(b"damaged")
            attach()
            self.assertEqual(render.call_count, 2)
            bogie.write_bytes(triangle_rsh(5))  # same length, different shared mesh
            attach()
            self.assertEqual(render.call_count, 3)

    def test_unknown_selection_and_unsafe_id(self):
        for rows, only in (([], ["foundry:Tyop"]), ([dict(family="rail", id="../escape")], None)):
            with self.assertRaises(ValueError):
                previews.attach_previews(rows, root=self.root, cache_dir=self.cache, only=only)
        self.assertFalse(self.cache.exists())


if __name__ == "__main__":
    unittest.main()
