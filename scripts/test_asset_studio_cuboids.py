import json
import re
import runpy
import unittest
from collections import defaultdict
from pathlib import Path


studio = runpy.run_path(str(Path(__file__).with_name("asset-studio.py")))
cuboids = studio["cuboids"]
STVOR = Path(__file__).resolve().parents[1] / "data/asset-studio/stvor"


class CuboidPaintTests(unittest.TestCase):
    def test_project_keeps_passages_and_separate_front_and_rear_owners(self):
        parts = [
            dict(min=[0, 0, 0], max=[1, 1, 1], role="Armour", finish="Steel"),
            dict(min=[0, 0, 0], max=[1, 1, 1], role="Core"),
            dict(min=[2, 0, 0], max=[3, 1, 1], role="Armour", finish="Plate"),
        ]
        body = cuboids.volume_of(parts)
        self.assertEqual(body[(0, 0, 0)], 0x62)
        _, views, owners = cuboids.project(body, (3, 1, 1))
        self.assertEqual(views[1], [[6, 0, 1]])
        self.assertEqual(owners[0][0, 0], (2, 0, 0))
        self.assertEqual(owners[3][0, 0], (0, 0, 0))
        self.assertNotIn((1, 0), owners[2])

    def test_mirror_transforms_all_signed_faces_and_is_reversible(self):
        original = {(2, 1, 0): {i: (i+1, (1, 2, 3, 4)) for i in range(6)}}
        flipped = cuboids.mirror_z(original, 5)
        faces = flipped[2, 1, 4]
        self.assertEqual(faces[0], (1, (2, 1, 4, 3)))
        self.assertEqual(faces[3], (4, (3, 4, 1, 2)))
        self.assertEqual(faces[4], (6, (1, 2, 3, 4)))
        self.assertEqual(cuboids.mirror_z(flipped, 5), original)

    def test_group_rejects_bad_indices_and_mismatched_mirror_before_loading(self):
        parts = [dict(min=[0, 1, z], max=[1, 2, z+1], role=role)
                 for z, role in enumerate(("Armour", "Engine"))]
        for indices in ([1, 1], [], [-1], [True], [2]):
            with self.assertRaises(ValueError):
                cuboids.group(parts, indices)
        with self.assertRaisesRegex(ValueError, "mirror_z"):
            cuboids.paint_groups(parts, {}, {}, [(None, [0], [1], None)], None)
        with self.assertRaisesRegex(ValueError, "overlapping"):
            cuboids.paint_groups(parts, {}, {}, [(None, [0], [0], None)], None)

    def test_group_cannot_cover_neighbour_or_later_owner(self):
        a, b = (3, 0, 0), (4, 0, 0)
        tile = (8, (8, 2, 8, 2))
        patch = {(0, 0, 0): {0: tile, 1: tile}, (1, 0, 0): {0: tile}}
        samples = {}
        cuboids.apply_group({a: 1, b: 1}, samples, a, patch, {a: 0, b: 1}, [0])
        self.assertEqual(samples, {a: {1: tile}})

    def test_two_faces_preserve_plain_base_and_detailed_face(self):
        p = (0, 0, 0)
        samples = {p: {2: (9, (9, 8, 8, 9)), 0: (2, (2,)*4)}}
        volume, micro = cuboids.encode({p: 0x81}, (1, 1, 1), samples)
        self.assertEqual(volume, b"\x21")
        self.assertEqual(micro, "0000029889")
        sheet = cuboids.combined_sheet(b"\x22"*2, 2, {(1, 0): p}, 2, samples)
        self.assertEqual(sheet, b"\x22\x22\x98\x89")
        for code in (0x62, 0x23, 0x34, 0x35, 0x31, 0x51, 0x71):
            self.assertEqual(cuboids.encode({p: code}, (1, 1, 1), samples), (bytes([code]), ""))

    def test_rollers_pool_both_sides_without_repainting_surroundings(self):
        dims = (8, 4, 2)
        samples = {(x, y, z): {5-z: (4, (4,)*4)}
                   for x in range(8) for y in range(4) for z in range(2)}
        pixels = defaultdict(lambda: (241, 122, 34))
        cuboids.align_rollers(samples, dims, pixels, 2, 3)
        for z in (0, 1):
            for x in (1, 5):
                self.assertEqual(samples[x, 1, z][5-z], (9, (9,)*4))
                self.assertEqual(samples[x, 3, z][5-z], (4, (4,)*4))
        for args in ((2, 5), (3, 3)):
            with self.assertRaises(ValueError):
                cuboids.align_rollers(samples, dims, pixels, *args)

    def test_recipe_rejects_external_art_and_invalid_repeats(self):
        for path in ("../outside.png", "art.bmp"):
            with self.assertRaises(ValueError):
                studio["paint_inputs"]({"grid": path}, STVOR)
        group = dict(grid="part.png", parts=[0], rollers=dict(height=4, count=0))
        with self.assertRaises(ValueError):
            studio["paint_inputs"](dict(grid="art.png", groups=[group]), STVOR)

    def test_stvor_keeps_original_shape_roles_and_protected_finishes(self):
        asset = json.loads((STVOR / "stvor.json").read_text(encoding="utf-8"))["assets"][0]
        scene = (STVOR / "stvor.ron").read_text(encoding="utf-8")
        volume = bytes.fromhex(re.search(r'voxels:Some\("([a-f0-9]+)"\)', scene)[1])
        micro = re.search(r'micro:"([a-f0-9]+)"', scene)[1]
        nx, ny, nz = asset["size"]
        roles = ["", "Armour", "Core", "Engine", "Weapon", "Sensor"]
        finishes = ["", "Plate", "Gun", "Optic", "Rubber", "Core", "Steel", "Energy", "Ivory"]
        expected = bytearray(nx*ny*nz)
        protected = {}
        for part in asset["parts"]:
            x0, y0, z0 = part["min"]
            x1, y1, z1 = part["max"]
            role = roles.index(part["role"])
            for z in range(z0, z1):
                for y in range(y0, y1):
                    for x in range(x0, x1):
                        i = x + nx*(y+ny*z)
                        expected[i] = role
                        if "finish" in part:
                            protected[i] = finishes.index(part["finish"])
        self.assertEqual(sum(map(bool, expected)), 25530)
        self.assertEqual(bytes(v & 15 for v in volume), expected)
        for i, v in enumerate(volume):
            if expected[i] != 1 or protected.get(i) in (3, 5, 7):
                self.assertEqual(v >> 4, protected.get(i, 0))
        marked = set()
        self.assertEqual(len(micro) % 10, 0)
        for start in range(0, len(micro), 10):
            i, side = int(micro[start:start+5], 16), int(micro[start+5])
            self.assertNotIn(i, marked)
            marked.add(i)
            self.assertEqual(expected[i], 1)
            self.assertNotIn(protected.get(i), (3, 5, 7))
            self.assertLess(side, 6)
            self.assertTrue(all(1 <= int(c, 16) <= 14 for c in micro[start+6:start+10]))
            x, y, z = i % nx, (i//nx) % ny, i//(nx*ny)
            boundary = (x == nx-1, x == 0, y == ny-1, y == 0, z == nz-1, z == 0)
            if not boundary[side]:
                self.assertEqual(expected[i+(1, -1, nx, -nx, nx*ny, -nx*ny)[side]], 0)
        self.assertGreater(len(marked), 3000)
