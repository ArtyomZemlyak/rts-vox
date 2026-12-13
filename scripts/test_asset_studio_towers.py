import runpy
import unittest
from pathlib import Path


towers = runpy.run_path(str(Path(__file__).with_name("asset-studio-towers.py")))
studio = towers["studio"]
art = towers["ROOT"]


class TowerArtTests(unittest.TestCase):
    def test_silhouettes_are_connected_with_independent_seated_tops(self):
        for style in ("dome", "manta"):
            for tier, split in ((1, 13), (2, 17)):
                body, (nx, ny, nz) = towers["sculpt"](tier, style)
                self.assertTrue(all(0 <= x < nx and 1 <= y < ny and 0 <= z < nz
                                    for x, y, z in body))
                self.assertTrue(all(body.get((nx//2, y, nz//2)) for y in (1, split-1, split)))
                for upper in (False, True):
                    cells = {p for p in body if (p[1] >= split) == upper}
                    stack = [cells.pop()]
                    while stack:
                        x, y, z = stack.pop()
                        for q in ((x+1, y, z), (x-1, y, z), (x, y+1, z), (x, y-1, z),
                                  (x, y, z+1), (x, y, z-1)):
                            if q in cells:
                                stack.append(q)
                                cells.remove(q)
                    self.assertFalse(cells, (style, tier, upper, len(cells)))

    def test_finished_pair_preserves_shape_and_locked_accents(self):
        for tier, style in ((1, "dome"), (2, "manta")):
            body, size = towers["sculpt"](tier, style)
            nx, ny, nz = size
            folder = art / f"t{tier}"
            materials = (folder / "surface.bin").read_bytes()
            self.assertEqual(len(materials), nx * ny * nz)
            self.assertEqual(sum(map(bool, materials)), len(body))
            changed = 0
            for (x, y, z), raw in body.items():
                code = materials[x + nx*(y+ny*z)]
                self.assertTrue(1 <= code <= 14)
                if raw >> 4 in (3, 5, 9, 12):
                    self.assertEqual(code, raw >> 4)
                changed += code != raw >> 4
            self.assertGreater(changed, 100)
            micro = (folder / "tiles.txt").read_text(encoding="ascii")
            self.assertEqual(len(micro) % 10, 0)
            marks = {}
            for offset in range(0, len(micro), 10):
                index = int(micro[offset:offset+5], 16)
                pos = (index % nx, (index//nx) % ny, index//(nx*ny))
                side = int(micro[offset+5])
                codes = tuple(int(c, 16) for c in micro[offset+6:offset+10])
                self.assertNotIn(pos, marks)
                self.assertNotIn(body[pos] >> 4, (3, 5, 9, 12))
                adjacent = list(pos)
                adjacent[side//2] += 1 if side % 2 == 0 else -1
                self.assertNotIn(tuple(adjacent), body)
                marks[pos] = {side: (materials[index], codes)}
            self.assertEqual(marks, towers["cuboids"].mirror_z(marks, nz))

    def test_style_lookup_by_id_and_visual_terms(self):
        find = studio["find_styles"]
        self.assertEqual([x["id"] for x in find("manta")], ["manta"])
        self.assertEqual(find("  T2 wings  ")[0]["id"], "manta")
        self.assertEqual(find("rollers mirror")[0]["id"], "stvor")
        self.assertEqual(find("unknown-mechanism"), [])
        self.assertLessEqual(len(find("t1 t2 t3 tank tower")), 3)

    def test_style_references_resolve_to_code_and_assets(self):
        cards = studio["find_styles"]("")
        self.assertEqual(len(cards), len({card["id"] for card in cards}))
        for card in cards:
            source = studio["ROOT"] / card["source"]
            self.assertIn("def " + card["entry"] + "(", source.read_text(encoding="utf-8"))
            for key in ("preview", "check", "recipe"):
                path = art.parent / card[key]
                self.assertTrue(path.is_file(), path)
