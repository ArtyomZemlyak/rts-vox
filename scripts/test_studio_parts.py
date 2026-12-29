"""CPU contract tests. Read the published heightfield without baking or rendering it."""
from hashlib import sha256
import json
import re
import unittest
from unittest.mock import patch

if __package__:
    from . import proving_ground as pg, studio_library as lib, studio_parts as parts, world_kit
    from .world_recipes import field_parts as field
else:
    import proving_ground as pg
    import studio_library as lib
    import studio_parts as parts
    import world_kit
    from world_recipes import field_parts as field


def _field(text):
    packed = re.search(r'\bpacked:\s*"([a-fA-F0-9]+)"', text)[1]
    pattern = (r'\(origin: \((\d+),(\d+)\), cell: (\d+), size: \((\d+),(\d+)\), '
               r'offsets: "([a-fA-F0-9]+)"\)')
    patches = tuple(pg.cliffs.Patch((int(x), int(z)), int(step), (int(w), int(d)), bytes.fromhex(data))
                    for x, z, step, w, d, data in re.findall(pattern, text))
    assert len(patches) == text.count('offsets: "')
    return pg.cliffs.Surface(packed, patches)


def _table(rows, ground):
    return dict(schema="world-kit/1", ground=ground,
                blocks=[r[:7] for r in rows], kinds=[r[7] or "" for r in rows])


def _rows(blocks):
    return "\n".join(f"        (min: ({x},{y},{z}), max: ({u},{v},{w}), material: {m}),"
                     for x, y, z, u, v, w, m in blocks)


def _at(rows, x, y, z):
    # A later air cut is significant. Missing space and an explicit cut
    # have different identities even though neither obstructs the passage.
    for a, b, c, u, v, w, mat, owner in reversed(rows):
        if a <= x < u and b <= y < v and c <= z < w:
            return mat, owner
    return None


class StandaloneParts(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.parts = parts.catalog()

    def test_published_consumer_retains_exact_blocks_recipe_and_ownership_bytes(self):
        scene = pg.MAP.read_text("utf8")
        with patch.object(field, "catalog", wraps=field.catalog) as shared:
            blocks, owners = pg.structures(_field(scene))
            shared.assert_called_once_with()
        old = world_kit.blocks(scene)
        self.assertEqual(blocks, old)
        self.assertEqual(scene.split("    blocks: [\n", 1)[1].split("\n    ],", 1)[0], _rows(blocks))
        spec = json.loads(pg.RECIPE.read_bytes())
        self.assertEqual(sha256(json.dumps(blocks).encode()).hexdigest(), spec["blocks_sha256"])
        self.assertEqual(owners, spec["owners"])
        spec["owners"] = owners
        self.assertEqual((json.dumps(spec, indent=2) + "\n").encode(), pg.RECIPE.read_bytes())
        kinds = [""] * len(blocks)
        for owner, ids in owners.items():
            for i in ids:
                self.assertEqual(kinds[i], "")
                kinds[i] = owner
        table = dict(schema="world-kit/1", ground=pg.GROUND, blocks=blocks, kinds=kinds)
        self.assertEqual(json.dumps(table, separators=(",", ":")).encode(), pg.BINDINGS.read_bytes())

    def test_independent_map_and_buried_apron(self):
        other = parts.catalog("(ground_level: 105, blocks: [])", {})
        self.assertEqual(other, self.parts)
        self.assertEqual(json.loads(json.dumps(other)), self.parts)
        a = parts.stamp(other["field_hangar_low"], 196, 192, 105, 1)
        b = parts.stamp(other["studio_wall_glass"], 300, 368, 105, 2)
        c = parts.stamp(other["field_pine_47"], 378, 174, 105, 3)
        self.assertEqual(min(r[1] for r in a), 101)
        self.assertIn(12, [r[6] for r in b])
        self.assertEqual([r[6] for r in c], [5, 4, 4, 4])
        table = _table(a+b+c, 105)
        scene = "(size: (512,384,512), ground_level: 105, blocks: [\n" + _rows(table["blocks"]) + "\n])"
        self.assertEqual(world_kit.check_bindings(scene, json.dumps(table)), len(a+b+c))
        other["field_wall"]["items"][0][0] += 99
        self.assertEqual(parts.catalog(), self.parts)

    def test_source_owners_and_centre_for_every_part(self):
        for key, part in self.parts.items():
            self.assertRegex(key, r"^[a-z][a-z0-9_]*$")
            self.assertIn(part["source"], ("v2", "studio"))
            self.assertIn(part["family"], ("rock", "tree", "plant", "bank", "wall",
                                           "building", "industry", "decoration"))
            for yaw in range(4):
                for scale in (1, 2, 3):
                    with self.subTest(key=key, yaw=yaw, scale=scale):
                        rows = parts.stamp(part, 501, 439, 96, yaw, scale)
                        lo = [min(r[i] for r in rows) for i in range(3)]
                        hi = [max(r[i+3] for r in rows) for i in range(3)]
                        size = part["size"][::-1] if yaw % 2 else part["size"]
                        self.assertEqual([v-u for u, v in zip(lo, hi)], [d*scale for d in size])
                        self.assertEqual([(lo[i]+hi[i])//2 for i in (0, 2)], [501, 439])
                        for raw, row in zip(part["items"], rows, strict=True):
                            self.assertTrue(all(row[i] < row[i+3] for i in range(3)))
                            self.assertEqual(row[6], raw[6])
                            self.assertEqual(row[1], 96+raw[1]*scale)
                            if row[7]:
                                self.assertTrue(world_kit.allowed_owner(row[7], row[6]), row)
                            else:
                                self.assertEqual(row[6], 0)
                            if part["source"] == "v2":
                                self.assertEqual(row[7], raw[7])

    def test_studio_profiles_match_native_compiler_and_turn_once(self):
        for key, (card, _) in lib.MODELS.items():
            if card["type"] != "object":
                continue
            for variant in card["variants"]:
                name = "studio_" + key + ("" if variant == "default" else "_" + variant)
                part = self.parts[name]
                for yaw in range(4):
                    with self.subTest(name=name, yaw=yaw):
                        shape = lib.model(key, variant, yaw=yaw)
                        dx, _, dz = shape["size"]
                        got = parts.stamp(part, dx//2, dz//2, 0, yaw)
                        for row, box in zip(got, shape["parts"], strict=True):
                            self.assertEqual(row[:6], box["min"] + box["max"])
                            self.assertEqual(row[7], box.get("owner"))
        # An independent orientation check on an asymmetric +X wall.
        rotated = parts.stamp(self.parts["studio_wall"], 5, 16, 0, 1)
        self.assertEqual(rotated[0], [1, 0, 0, 6, 10, 32, 2, "arc_c_wall_q1"])

    def test_real_openings_bases_and_lintels_survive_four_rotations(self):
        checks = {
            "field_hangar_high": [
                (90, -2, 37, 2, "deck"), (90, 12, 125, 0, None),
                (90, 42, 188, 0, None), (43, 12, 122, 3, "frame"),
                (90, 48, 123, 3, "frame"), (90, 67, 123, 4, "window"),
                (90, 87, 200, 3, "zinc"),
            ],
            "field_casemate": [
                (55, 2, 30, 2, "wall_plain"), (55, 9, 40, 0, None),
                (55, 10, 16, 3, "door"), (1, 1, 3, 2, "pier"),
                (109, 1, 15, 2, "pier"), (55, 49, 39, 2, "stone"),
            ],
            "field_watchtower": [
                (42, 10, 4, 3, "door"), (56, 24, 65, 0, None),
                (56, 120, 90, 4, "window"), (28, 180, 119, 3, "rail"),
            ],
        }
        for name, points in checks.items():
            part = self.parts[name]
            width, _, depth = part["size"]
            for yaw in range(4):
                rows = parts.stamp(part, 512, 512, 120, yaw)
                for x, y, z, material, owner in points:
                    a, c = x-width//2, z-depth//2
                    i, j = [(a, c), (-1-c, a), (-1-a, -1-c), (c, -1-a)][yaw]
                    self.assertEqual(_at(rows, 512+i, 120+y, 512+j), (material, owner))

    def test_tree_group_and_invalid_transforms(self):
        for h in {h for _, _, h in pg.GROVES}:
            rows = parts.stamp(field.pine(h), 212, 316, 84)
            self.assertEqual([r[6:] for r in rows], [[5, "pine"]] + [[4, "pine"]]*3)
            self.assertEqual([r[4] for r in rows], [84+h*t//10 for t in (4, 7, 9, 10)])
            self.assertEqual([r[1] for r in rows[1:]], [r[4] for r in rows[:-1]])
            self.assertTrue(all(r[0]+r[3] == 424 and r[2]+r[5] == 632 for r in rows))
        for kw in (dict(yaw=True), dict(yaw=4), dict(scale=0), dict(scale=4), dict(scale=1.0)):
            with self.assertRaises(ValueError):
                parts.stamp(self.parts["field_wall"], 0, 0, 80, **kw)
        unknown = field.asset("Контроль", "wall", "studio", [[0, 0, 0, 6, 2, 4, 2, "unknown"]])
        with self.assertRaisesRegex(ValueError, "rotation"):
            parts.stamp(unknown, 0, 0, 80, 1)


if __name__ == "__main__":
    unittest.main()
