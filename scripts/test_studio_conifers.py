"""The editor's three placements use precisely the published woodland forms."""
import base64
import json
from pathlib import Path
import re
import struct
import unittest

if __package__:
    from . import studio_conifers as trees, studio_parts, studio_world_assets as assets
    from .world_recipes import conifers, field_parts
else:
    import studio_conifers as trees
    import studio_parts
    import studio_world_assets as assets
    from world_recipes import conifers, field_parts


class StudioConifers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.models = studio_parts.catalog()

    def test_all_poses_scales_and_every_owned_coordinate(self):
        self.assertEqual(set(trees.PROFILES), {"default", "fir", "young"})
        for variant, name in trees.PROFILES.items():
            key = "studio_pine" + ("" if variant == "default" else "_" + variant)
            source = self.models[key]
            for yaw in range(4):
                for k in (1, 2, 3):
                    x = next(28*i for i in range(1, 500) if trees.growth(28*i, 455) == 100)
                    items = studio_parts.stamp(source, x, 455, 105, yaw, k)
                    self.assertEqual([r[6:] for r in items], [[5, "pine"]] + [[4, "pine"]]*3)
                    self.assertEqual(trees.match(items), name)
                    self.assertEqual(trees.match(items*2, 4), name)
                    self.assertEqual([p[0] for p in assets._pieces(items)], [name+"_limbs", name])
                    self.assertIsNone(trees.match(items[:3]))
                    self.assertIsNone(trees.match(items + [items[-1]]))
                    for index in range(4):
                        for field in range(8):
                            copy = [list(r) for r in items]
                            copy[index][field] = None if field == 7 else copy[index][field]+1
                            self.assertIsNone(trees.match(copy), (key, index, field))

    def test_seeded_grove_uses_a_single_known_vertical_factor(self):
        for variant, name in trees.PROFILES.items():
            key = "studio_pine" + ("" if variant == "default" else "_" + variant)
            for i in range(1, 128):
                x, z = i*28, 120
                items = studio_parts.stamp(self.models[key], x, z, 0, i % 4)
                percent = trees.growth(x, z)
                for row in items:
                    for side in (1, 4):
                        row[side] = (row[side]*percent+50)//100 + 27
                self.assertEqual(trees.match(items), name)
                items[1][4] += 1
                self.assertIsNone(trees.match(items))

    def test_legacy_and_non_tree_catalogue_entries_do_not_collide(self):
        for height in range(16, 181):
            self.assertIsNone(trees.match(field_parts.pine(height)["items"]))
        for key, m in self.models.items():
            if key not in ("studio_pine", "studio_pine_fir", "studio_pine_young"):
                for i in range(len(m["items"])):
                    self.assertIsNone(trees.match(m["items"], i), key)
        old = self.models["field_pine_56"]["items"]
        self.assertEqual([p[0] for p in assets._pieces(old)], ["pine_trunk", "pine_close"])

    def test_rust_profiles_are_the_actual_studio_sources(self):
        root = Path(__file__).resolve().parents[1]/"crates/render/src/bin/blast/world_bindings"
        raw = (root/"studio_trees.rs").read_text(encoding="utf8").split("const FORMS:", 1)[1]
        raw = raw.split("pub(super) type Profiles", 1)[0]
        groups = re.findall(r"\((\d+),\s*\[((?:\s*\[[\d,\s-]+\],?)+)\s*\]\s*,?\s*\)", raw)
        self.assertEqual(len(groups), 3)
        names = re.findall(r'crown:\s*\["([^"]+)"', root.with_suffix(".rs").read_text(encoding="utf8"))
        for i, rows in groups:
            actual = [tuple(map(int, re.findall(r"-?\d+", r))) for r in re.findall(r"\[([^\]]+)\]", rows)]
            self.assertEqual(tuple(actual), trees.templates()[names[int(i)]])

    def test_map_geometry_and_materials_match_the_named_crown_and_limb_streams(self):
        parts = {k: m for k, m in self.models.items() if k.startswith("studio_pine")}
        bundle = assets.bundle([], parts)
        self.assertEqual(bundle["textures"]["pine"]["profiles"], trees.templates())
        self.assertEqual(set(trees.PARTS), set(bundle["shapes"]) & set(trees.PARTS))
        self.assertEqual(len(trees.PARTS), 12)
        json.dumps(bundle["textures"]["pine"]["profiles"])
        seen = set()
        for name, rough, metal, surface, flags, vertices in conifers.modules():
            if name not in trees.PARTS:
                continue
            seen.add(name)
            self.assertEqual(bundle["finish"][name], [rough, metal, surface, flags])
            self.assertEqual(base64.b64decode(bundle["shapes"][name]),
                             b"".join(struct.pack("<8fI", *v) for v in vertices))
        self.assertEqual(seen, set(trees.PARTS))


if __name__ == "__main__":
    unittest.main()
