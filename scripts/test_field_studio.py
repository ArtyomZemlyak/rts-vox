"""Executable checks for Foundry registration, actual voids, and moving attachments."""

import hashlib
import json
import unittest

import field_studio as art
import mesh_to_studio as mesh
import studio_silhouette as silhouette
from test_mesh_to_studio import box


class GeometryTests(unittest.TestCase):
    def test_registered_hole_removes_exact_volume_and_leaves_split_loops_closed(self):
        faces = [(None, p) for p in box(0, 0, 0, 4, 4, 4)]
        pieces = art.subtract(faces, ((1, 1, 1), (3, 3, 3)))
        self.assertEqual(len(pieces), 6)
        self.assertAlmostEqual(sum(mesh.volume(f) for f in pieces), 56)
        for solid in pieces:
            self.assertGreater(mesh.volume(solid), 0)
            for _, face in solid:
                for p in face:
                    self.assertFalse(all(1 < v < 3 for v in p))
            borders = {(a, b) for _, face in solid for a, b in zip(face, face[1:] + face[:1])}
            self.assertTrue(all((b, a) in borders for a, b in borders))
        self.assertIs(art.subtract(faces, ((4, 1, 1), (8, 3, 3)))[0], faces)
        self.assertEqual(art.subtract(faces, ((-2, -2, -2), (5, 5, 5))), [])

    def test_projected_grid_detects_enclosed_air(self):
        cells = [(x, 0, z) for x in range(3) for z in range(3) if (x, z) != (1, 1)]
        groups = [
            [
                (1, 1, box(x * 0.2, 0, z * 0.2, (x + 1) * 0.2, 0.2, (z + 1) * 0.2))
                for x, _, z in cells
            ]
        ]
        visual = silhouette.silhouette(groups, (3, 1, 3), 200, 8, (0, 2))
        actual = silhouette.physical(cells, (3, 1, 3), 8, (0, 2))
        self.assertEqual(visual, actual)
        self.assertEqual(silhouette.compare(visual, actual)["iou"], 1.0)
        filled = silhouette.physical(cells + [(1, 0, 1)], (3, 1, 3), 8, (0, 2))
        self.assertAlmostEqual(silhouette.compare(visual, filled)["iou"], 8 / 9, places=5)

    def test_patch_ids_cannot_overwrite_finish_or_overlap(self):
        codes = [art.panel(5, i, a) for a in range(3) for i in range(1, 5)]
        codes.extend(art.livery(5, i, a) for a in range(3) for i in range(8))
        self.assertEqual(len(set(codes)), 36)
        self.assertTrue(all(c % 16 == 5 for c in codes))
        self.assertEqual({c // 16 for c in codes}, set(range(1, 37)))
        for args in [(0, 2), (16, 2), (1, 8), (2, -1)]:
            with self.assertRaises(ValueError):
                art.livery(*args)

    def test_hinge_must_connect_both_chassis_without_touching_ground(self):
        front = {(9, 0, 1): 1, (9, 0, 11): 1, (6, 5, 6): 1}
        rear = {(1, 0, 1): 1, (1, 0, 11): 1, (5, 5, 6): 1}
        mesh.validate_rig((12, 12, 12), [front, rear])
        for bad in [
            {(6, 5, 6): 1},
            {**front, (6, 0, 6): 1},
            {(9, 0, 1): 1, (9, 0, 11): 1},
            {**front, (5, 4, 6): 1},
        ]:
            with self.assertRaises(ValueError):
                mesh.validate_rig((12, 12, 12), [bad, rear])

    def test_leg_touch_and_parentage_are_checked_before_baking(self):
        hull = {(10, 10, 10): 2}
        rig = [hull]
        for x, z in [(3, 3), (16, 3), (3, 16), (16, 16)]:
            hull[(x, 10, z)] = 1
            for low, high in [(6, 10), (2, 6), (0, 2)]:
                rig.append({(x, y, z): 1 for y in range(low, high)})
        mesh.validate_rig((20, 20, 20), rig)
        del hull[(16, 10, 16)]
        with self.assertRaisesRegex(ValueError, "does not touch"):
            mesh.validate_rig((20, 20, 20), rig)
        rig[10][(10, 9, 10)] = 1
        with self.assertRaisesRegex(ValueError, "crosses"):
            mesh.validate_rig((20, 20, 20), rig)

    def test_model_art_and_registered_sources_are_from_the_same_run(self):
        for name, groups in [("iris", 13), ("fumarole", 2)]:
            folder = art.ART / name
            manifest = json.loads((folder / "binding.json").read_text(encoding="utf-8"))
            self.assertEqual(len(manifest["groups"]), groups)
            self.assertEqual(manifest["surface_fit"], "six-views-v1")
            self.assertGreater(sum(g["surface_added"] for g in manifest["groups"]), 0)
            self.assertGreater(sum(g["surface_removed"] for g in manifest["groups"]), 0)
            self.assertEqual(sum(g["cells"] for g in manifest["groups"]), manifest["cells"])
            self.assertTrue(
                all(
                    g["max_offset_cells"] <= 1.733 and g["disconnected"] == 0
                    for g in manifest["groups"]
                )
            )
            self.assertEqual((folder / "model.vxp").read_bytes()[:4], b"VXP3")
            expected = manifest["images"]["source"]
            self.assertEqual(set(expected), {"concept", "depth", "interior", "livery", "relief"})
            for file, digest in [
                ("model.glb", manifest["source_hash"]),
                ("model.vxp", manifest["pack_hash"]),
                *((k + ".jpg", v) for k, v in expected.items()),
            ]:
                self.assertEqual(
                    hashlib.sha256((folder / file).read_bytes()).hexdigest(), digest, file
                )
            self.assertGreater(min(manifest["images"]["depth_silhouette_iou"].values()), 0.92)
            clear = manifest["comparison"]["bays"]
            self.assertGreater(clear["section_open"], 0)
            self.assertEqual(clear["section_open"], clear["preserved_open"])


if __name__ == "__main__":
    unittest.main()
