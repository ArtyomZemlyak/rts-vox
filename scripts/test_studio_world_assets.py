"""Focused CPU acceptance of real WKM3 geometry, WPK3 sampling and icon output."""
import base64
from io import BytesIO
import json
import unittest

from PIL import Image

if __package__:
    from . import studio_parts as parts, studio_world_assets as art
else:
    import studio_parts as parts
    import studio_world_assets as art


class WorldArt(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        source = parts.catalog()
        cls.models = {key: source[key] for key in (
            "field_hangar_high", "field_watchtower", "field_pine_56",
            "studio_crag", "studio_wall_glass", "studio_gantry")}
        cls.blocks = parts.stamp(source["studio_cistern"], 512, 242, 91, yaw=3)

    def test_granite_grade_and_legacy_surfaces(self):
        import numpy as np
        old = np.array([[[162, 129, 55, 32], [208, 172, 74, 255]]], dtype="u1")
        grade = art._granite(old)
        self.assertTrue(np.array_equal(old[..., 3], grade[..., 3]))
        self.assertTrue(np.all(grade[..., 2] >= grade[..., 0]))
        self.assertTrue(np.all(grade[0, 1, :3] > grade[0, 0, :3]))
        self.assertEqual([art._finish(k)[2] for k in ["stone", "pier", "deck", "masonry"]],
                         [11, 12, 12, 1])

    def test_all_required_modules_use_one_canonical_stream(self):
        pack = art.bundle(self.blocks, self.models)
        self.assertEqual(set(pack), {"finish", "shapes", "textures"})
        self.assertEqual(set(pack["finish"]), set(pack["shapes"]))
        self.assertIn("gable_zinc", pack["shapes"])
        self.assertIn("pine_far", pack["shapes"])
        for name, stream in pack["shapes"].items():
            self.assertNotRegex(name, r"_q[1-3]$")
            data = base64.b64decode(stream, validate=True)
            self.assertEqual(len(data) % 108, 0)
            self.assertGreater(len(data), 0)
            tag = art._TAGS[pack["finish"][name][2]]
            self.assertIn(tag, pack["textures"])
        for row in self.blocks:
            self.assertIn(art._id(row[7]), pack["shapes"])
        self.assertEqual(pack["finish"]["pine"], list(art.kit.MATERIALS["pine_mid"]))
        for key, texture in pack["textures"].items():
            n = texture["side"]
            self.assertEqual(len(base64.b64decode(texture["rgba"])), 4*n*n, key)
            if "detail" in texture:
                self.assertEqual(len(base64.b64decode(texture["detail"]["maps"][0])), 5*n*n)
        json.dumps(pack)

    def test_alpha_thumbnails_and_ground_tiles(self):
        models = {key: dict(value) for key, value in self.models.items()}
        before = json.dumps([m["items"] for m in models.values()])
        materials = [dict(id=kind, name=str(kind)) for kind in (0, 1, 2, 6, 7, 8, 10)]
        art.decorate(models, materials)
        self.assertEqual(before, json.dumps([m["items"] for m in models.values()]))
        for row in [*models.values(), *materials]:
            tag, data = row["thumb"].split(",", 1)
            self.assertIn(tag, ("data:image/webp;base64", "data:image/png;base64"))
            with Image.open(BytesIO(base64.b64decode(data, validate=True))) as im:
                if "items" in row:
                    self.assertEqual(im.size, (144, 108))
                    self.assertEqual(im.convert("RGBA").getchannel("A").getextrema(), (0, 255))
                else:
                    self.assertEqual(im.size, (96, 96))
                self.assertGreater(im.convert("L").getextrema()[1]-im.convert("L").getextrema()[0], 1)

    def test_portal_and_roof_survive_thumbnail_assembly(self):
        pieces = list(art._pieces(self.models["field_hangar_high"]["items"]))
        self.assertEqual(pieces[-1][0], "gable_zinc")
        self.assertEqual(pieces[-1][1][4], 90)
        self.assertFalse(any(b[0] <= 90 < b[3] and b[1] <= 20 < b[4] and b[2] <= 125 < b[5]
                             for key, b, yaw, rooted in pieces))
        trunk, crown = art._pieces(self.models["field_pine_56"]["items"])
        self.assertEqual((trunk[0], crown[0]), ("pine_trunk", "pine_close"))
        self.assertEqual(trunk[1], crown[1])


if __name__ == "__main__":
    unittest.main()
