"""Regression checks for the GLB to physics / render sidecar compiler."""

import hashlib
import json
import struct
import unittest
from itertools import product
from pathlib import Path
from unittest.mock import Mock, patch

import mesh_accuracy as accuracy
import mesh_to_studio as mesh
import studio_contact as contact

ASSETS = Path(__file__).resolve().parents[1] / "data/asset-studio/meridian"


def box(x0, y0, z0, x1, y1, z1):
    """Convex outward box. The compiler does not depend on the artist's script."""
    points = [(a, b, c) for c in (z0, z1) for b in (y0, y1) for a in (x0, x1)]
    return [
        [points[i] for i in face]
        for face in (
            (0, 2, 3, 1),
            (4, 5, 7, 6),
            (0, 1, 5, 4),
            (2, 6, 7, 3),
            (0, 4, 6, 2),
            (1, 3, 7, 5),
        )
    ]


def triangles(faces):
    return [(f[0], f[i - 1], f[i]) for f in faces for i in range(2, len(f))]


class ContactTests(unittest.TestCase):
    def test_six_depth_extrema_are_measured_from_the_glb(self):
        group = [(1, 1, box(0.031, 0.024, 0.012, 0.123, 0.145, 0.167))]
        for axes in contact.AXES:
            width, low, high = contact.sample([group], (1, 1, 1), 200, axes)
            sample = 2 * width + 2
            c = axes[2]
            self.assertEqual((low[sample], high[sample]), ((31, 24, 12)[c], (123, 145, 167)[c]))
            self.assertLess(high[-1], 0)

    def test_external_corner_is_fitted_without_editing_any_other_cell(self):
        corner = (1, 1, 1)
        full = {p: 17 for p in product(range(2), repeat=3)}
        partial = full.copy()
        del partial[corner]
        intact = [[(1, 1, box(0, 0, 0, 0.4, 0.4, 0.4))]]
        cut = [
            [
                (1, 1, box(0, 0, 0, 0.2, 0.4, 0.4)),
                (1, 1, box(0.2, 0, 0, 0.4, 0.2, 0.4)),
                (1, 1, box(0.2, 0.2, 0, 0.4, 0.4, 0.2)),
            ]
        ]
        for volumes, before, after in [(intact, partial, full), (cut, full, partial)]:
            mask = before.copy()
            contact.calibrate(volumes, (2, 2, 2), 200, [mask], {corner: (0, 17)})
            self.assertEqual(mask, after)

    def test_no_new_projection_joint_or_footprint(self):
        volumes = [[(1, 1, box(0, 0, 0, 0.4, 0.4, 0.4))]]
        corner = (1, 1, 1)
        mask = {(0, 1, 1): 17}
        contact.calibrate(volumes, (2, 2, 2), 200, [mask], {corner: (0, 17)})
        self.assertNotIn(corner, mask)
        floor = (1, 0, 1)
        for p in [floor, corner]:
            masks = [{q: 17 for q in product(range(2), repeat=3) if q != p}, {}]
            if p == corner:
                masks[1][floor] = masks[0].pop(floor)
            contact.calibrate(volumes, (2, 2, 2), 200, masks, {p: (0, 17)})
            self.assertNotIn(p, masks[0])

    def test_disconnecting_a_thin_support_is_forbidden(self):
        line = {(i, 1, 0): 17 for i in range(3)}
        self.assertFalse(contact.removable((1, 1, 0), line))
        self.assertTrue(contact.removable((0, 1, 0), line))
        line.update({(i, 2, 0): 17 for i in range(3)})
        self.assertTrue(contact.removable((1, 1, 0), line))

    def test_fit_does_not_override_a_custom_threshold(self):
        with self.assertRaisesRegex(ValueError, "standard coverage"):
            mesh.bake([[(1, 1, box(0, 0, 0, 0.4, 0.4, 0.4))]], 200, 0.1, fit=True)


class BearingTests(unittest.TestCase):
    def test_fit_cannot_use_the_fixed_deck_to_reconnect_the_rotating_head(self):
        # The thin hub connects three arms. They also all touch a common
        # deck, but the deck can't carry load across the moving bearing.
        root = [
            (2, 2, box(0, 0, 0, 0.2, 0.2, 0.2)),
            (4, 3, box(0.2, 0, 0, 0.4, 0.2, 0.2)),
            (5, 5, box(0.4, 0, 0, 0.6, 0.2, 0.2)),
            (1, 1, box(0, 0.2, 0, 0.6, 0.4, 0.4)),
            (3, 4, box(0, 0.4, 0, 0.2, 0.6, 0.2)),
            (1, 1, box(0.4, 0.4, 0, 0.6, 0.6, 0.2)),
            (1, 1, box(0.2, 0.4, 0.2, 0.4, 0.6, 0.4)),
            (1, 1, box(0.2, 0.40, 0.11, 0.4, 0.58, 0.20)),
        ]
        for fit in [False, True]:
            rig = []
            mesh.bake([root], 200, 0.38, fit=fit, rotating_at=2, rig_out=rig)
            upper = {p for p in rig[0] if p[1] >= 2}
            self.assertEqual(len(upper), 4)
            self.assertEqual(mesh.largest_component(upper), upper)
        with self.assertRaisesRegex(ValueError, "disconnected.*bearing"):
            mesh.bake([root[:-1]], 200, 0.38, rotating_at=2)

    def test_a_single_solid_cannot_rotate_around_only_some_of_its_vertices(self):
        root = [
            (2, 2, box(0, 0, 0, 0.2, 0.2, 0.2)),
            (4, 3, box(0.2, 0, 0, 0.4, 0.2, 0.2)),
            (5, 5, box(0.4, 0, 0, 0.6, 0.2, 0.2)),
            (3, 4, box(0, 0.2, 0, 0.4, 0.4, 0.2)),
        ]
        # Even a sub-threshold projection would be attached to a different
        # frame after clipping. Reject it before choosing the nearest owner.
        for fit in [False, True]:
            with self.assertRaisesRegex(ValueError, "crosses.*bearing"):
                mesh.bake(
                    [root + [(1, 1, box(0, 0.199, 0, 1.6, 0.4, 0.2))]],
                    200,
                    0.38,
                    rotating_at=1,
                    fit=fit,
                )
            for i, role in enumerate([2, 3]):
                raised = list(root)
                raised[i] = (2, role, box(0.4, 0.2, 0, 0.6, 0.4, 0.2))
                with self.assertRaisesRegex(ValueError, "drive.*below.*bearing"):
                    mesh.bake([raised], 200, 0.38, rotating_at=1, fit=fit)

    def test_culling_does_not_hide_faces_at_a_bearing(self):
        boxes = [(1, 1, box(0, y, 0, 0.4, y + 0.2, 0.4)) for y in [0, 0.2]]
        _, pieces, *_ = mesh.cut_group(boxes, (2, 2, 2), 200, 0.38)
        self.assertEqual(sum(sum(m) for m in mesh.hidden_faces(pieces, 200)), 2)
        self.assertFalse(any(any(m) for m in mesh.hidden_faces(pieces, 200, split=1)))


class SolidTests(unittest.TestCase):
    def test_near_grid_tetrahedron_tip_survives_two_consecutive_clips(self):
        a, b = (0.0, 0.00005, 0.1), (0.203999, 5.099974, 0.1)
        c, d = (0.0, 10.0, 0.098), (0.0, 10.0, 0.102)
        faces = mesh.solid_faces([(a, d, c), (a, b, d), (a, c, b), (b, c, d)])
        # This very thin part alone covers no complete cell. Its clipped
        # chunks still have to conserve volume before assigning an owner.
        original = [(None, [tuple(v * 5 for v in p) for p in f]) for f in faces]
        chunks = dict(mesh.partition(original))
        self.assertAlmostEqual(
            mesh.volume(original), sum(map(mesh.volume, chunks.values())), places=9
        )
        self.assertGreater(len(chunks), 40)

    def test_micro_sliver_keeps_a_positive_owner_and_no_extra_faces(self):
        # A long bevel leaves a tiny strip just above two cell planes.
        xy = [(0.0, 0.999995), (1.000005, 1.0), (0.0, 1.01)]
        p = [(x, y, z) for z in (0.0, 1.0) for x, y in xy]
        faces = [
            (None, [p[j] for j in indices])
            for indices in ((2, 1, 0), (3, 4, 5), (0, 1, 4, 3), (1, 2, 5, 4), (2, 0, 3, 5))
        ]
        cuts = dict(mesh.partition(faces))
        self.assertIn((1, 1, 0), cuts)
        self.assertNotIn((1, 0, 0), cuts)
        self.assertAlmostEqual(mesh.volume(faces), sum(map(mesh.volume, cuts.values())), places=9)
        for owner, cut in cuts.items():
            for side, poly in cut:
                if side is not None and len(set(poly)) >= 3:
                    self.assertIn(mesh.neighbor(owner, side), cuts)

    def test_tip_smaller_than_absolute_area_tolerance_can_be_cut(self):
        tip = [(1.0, 0.1, 0.2), (1.0, 0.1000005, 0.2), (1.0, 0.1, 0.2000005)]
        self.assertEqual(set(mesh.cap(tip, 0)), set(tip))

    def test_thin_convex_tetrahedron_is_not_merged_as_a_planar_fan(self):
        a, b, c, d = (0, 0, 0), (1, 0, 0), (0, 1, 0), (1, 1, 0.0001)
        faces = mesh.solid_faces([(a, c, b), (a, b, d), (a, d, c), (b, c, d)])
        self.assertEqual(len(faces), 4)

    def test_nearly_collinear_first_three_vertices_do_not_turn_paint_into_a_wall(self):
        for length in (0.0, 0.000001):
            plate = box(0.0, 0.0, 0.0, 0.20, 1.0, 1.0)
            plate[-1][1:1] = [(0.2, 0.000001, 0), (0.2, 0.000002, length)]
            clip = [(None, f) for f in plate]
            self.assertEqual(mesh.select([(17, 0.2, clip)] * 2, 0.38), 0)

    def test_complementary_plane_cuts_match_in_both_directions(self):
        faces = [(None, f) for f in box(0.06, 0.069, 0.11, 2.4, 1.9, 1.4)]
        for axis in range(3):
            a, b = mesh.bisect(faces, axis, 1)
            self.assertEqual(a[-1][1], list(reversed(b[-1][1])))
            self.assertTrue(all(v[axis] == 1 for v in a[-1][1]))
            self.assertAlmostEqual(mesh.volume(faces), mesh.volume(a) + mesh.volume(b))
        pieces = dict(mesh.partition(faces))
        self.assertEqual(len(pieces), 12)
        for p, cut in pieces.items():
            for side, f in cut:
                if side is None:
                    continue
                q = mesh.neighbor(p, side)
                other = next(g for i, g in pieces[q] if i == side ^ 1)
                self.assertEqual(sorted(other), sorted(f))

    def test_rejects_missing_inverted_and_duplicate_faces(self):
        tri = triangles(box(0.0, 0.0, 0.0, 1.0, 1.0, 1.0))
        self.assertEqual(len(mesh.solid_faces(tri)), 6)
        for invalid in [tri[:-1], [t[::-1] for t in tri], tri + tri[:1], tri + [(tri[0][0],) * 3]]:
            with self.assertRaises(ValueError):
                mesh.solid_faces(invalid)

    def test_repeated_thin_paint_does_not_fill_empty_space(self):
        plate = [(None, face) for face in box(0.0, 0.0, 0.0, 0.20, 1.0, 1.0)]
        self.assertEqual(mesh.select([(17, 0.2, plate)] * 5, 0.38), 0)
        far = [(None, face) for face in box(0.8, 0.0, 0.0, 1.0, 1.0, 1.0)]
        self.assertEqual(mesh.select([(17, 0.2, plate), (17, 0.2, far)], 0.38), 17)

    def test_independent_geometry_and_core_checks(self):
        root = [
            (2, 2, box(0, 0, 0, 0.2, 0.2, 0.2)),
            (4, 3, box(0.2, 0, 0, 0.4, 0.2, 0.2)),
            (5, 5, box(0.4, 0, 0, 0.6, 0.2, 0.2)),
        ]
        size, side, cells, pack, _ = mesh.bake([root], 200, 0.38)
        self.assertEqual((size, side, cells), ((3, 1, 1), 1, bytes([34, 67, 85])))
        self.assertTrue(pack.startswith(b"VXP2"))
        with self.assertRaisesRegex(ValueError, "filled cube"):
            mesh.bake([root + [(2, 2, box(0.6, 0, 0, 2.0, 0.2, 0.2))]], 200, 0.38)
        with self.assertRaisesRegex(ValueError, "detached"):
            mesh.bake([[root[0], root[1], (5, 5, box(0.8, 0, 0, 1.0, 0.2, 0.2))]], 200, 0.38)
        with self.assertRaisesRegex(ValueError, "unbound"):
            mesh.bake([root + [(1, 1, box(2.0, 0, 0, 2.2, 0.2, 0.2))]], 200, 0.38)

    def test_exact_grid_aligned_projection(self):
        fixture = [[(1, 1, box(0.2, 0, 0.2, 0.4, 0.2, 0.6))]]
        ratings = accuracy.measure(accuracy.projections(fixture), [{(1, 0, 1), (1, 0, 2)}], 200)
        for score in ratings.values():
            self.assertEqual((score["iou"], score["extra"], score["missed"]), (1, 0, 0))


class ImportTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = (ASSETS / "meridian.glb").read_bytes()

    def edit_glb(self, mutate):
        offset = struct.unpack_from("<I", self.raw, 12)[0]
        doc = json.loads(self.raw[20 : 20 + offset])
        mutate(doc)
        head = json.dumps(doc).encode()
        head += b" " * (-len(head) % 4)
        data = self.raw[20 + offset :]
        return (
            struct.pack("<4sIII4s", b"glTF", 2, 20 + len(head) + len(data), len(head), b"JSON")
            + head
            + data
        )

    def test_loader_refuses_misregistered_or_corrupt_glb(self):
        for bad in [
            self.raw[:-1],
            self.raw + b"four",
            self.edit_glb(lambda d: d["nodes"][0].update(translation=[1, 0, 0])),
            self.edit_glb(lambda d: d["buffers"][0].update(uri="denied.bin")),
            self.edit_glb(lambda d: d["accessors"][0].update(byteOffset=2)),
            self.edit_glb(lambda d: d["bufferViews"][0].update(byteLength=12)),
            self.edit_glb(lambda d: d["meshes"][0]["primitives"][0]["extras"].update(ends=[9])),
            self.edit_glb(lambda d: d.update(extensionsRequired=["unsupported"])),
        ]:
            with self.assertRaises(ValueError):
                mesh.parse_glb(bad)

    def test_import_budget_applies_before_file_read_and_after_accessor_reuse(self):
        source = Mock()
        source.stat.return_value.st_size = mesh.MAX_GLB_BYTES + 1
        with self.assertRaisesRegex(ValueError, "exceeds"):
            mesh.load_glb(source)
        source.open.assert_not_called()
        with patch.object(mesh, "MAX_SAMPLES", 1), self.assertRaisesRegex(ValueError, "accessor"):
            mesh.parse_glb(self.raw)

        def duplicate(doc):
            p = doc["meshes"][0]["primitives"][0]
            ix = doc["accessors"][p["indices"]]["count"]
            doc["meshes"][0]["primitives"] = [p] * (1 + mesh.MAX_SAMPLES // ix)

        with (
            patch.object(mesh, "MAX_SAMPLES", 160_000),
            self.assertRaisesRegex(ValueError, "repeats|convexity"),
        ):
            mesh.parse_glb(self.edit_glb(duplicate))

    def test_sub_micrometre_negative_origin_is_clamped(self):
        def cube(x):
            vertices = [p for tri in triangles(box(x, 0, 0, 1, 1, 1)) for p in tri]
            data = b"".join(struct.pack("<3f", *pt) for pt in vertices) + bytes(range(36))
            doc = {
                "asset": {"version": "2.0"},
                "scenes": [{"nodes": [0]}],
                "nodes": [{"mesh": 0}],
                "meshes": [
                    {"primitives": [{"attributes": {"POSITION": 0}, "indices": 1, "material": 0}]}
                ],
                "buffers": [{"byteLength": len(data)}],
                "bufferViews": [
                    {"buffer": 0, "byteLength": 432},
                    {"buffer": 0, "byteOffset": 432, "byteLength": 36},
                ],
                "accessors": [
                    {"bufferView": 0, "type": "VEC3", "count": 36, "componentType": 5126},
                    {"bufferView": 1, "type": "SCALAR", "count": 36, "componentType": 5121},
                ],
                "materials": [{"extras": {"finish": 1}}],
            }
            head = json.dumps(doc).encode()
            head += b" " * (-len(head) % 4)
            return (
                struct.pack("<4sIII4s", b"glTF", 2, 28 + len(head) + len(data), len(head), b"JSON")
                + head
                + struct.pack("<I4s", len(data), b"BIN\0")
                + data
            )

        self.assertEqual(mesh.parse_glb(cube(0)), mesh.parse_glb(cube(-0.0000008)))
        with self.assertRaisesRegex(ValueError, "outside"):
            mesh.parse_glb(cube(-0.000002))

    def test_generated_physics_and_sidecar_match_the_distributed_model(self):
        meta = {}
        groups = mesh.parse_glb(self.raw, meta)
        report = json.loads((ASSETS / "binding.json").read_text(encoding="utf-8"))
        self.assertEqual(report["source_hash"], hashlib.sha256(self.raw).hexdigest())
        mm = report["pitch_mm"]
        self.assertEqual(report["coverage"], mesh.DEFAULT_COVERAGE)
        size, core, body, pack, metrics = mesh.bake(groups, mm, mesh.DEFAULT_COVERAGE, meta)
        self.assertEqual(report["groups"], metrics)
        self.assertEqual(len(groups), 5)
        self.assertTrue(
            all(g["disconnected"] == 0 and g["max_volume_error"] < 0.00001 for g in metrics)
        )
        self.assertEqual(report["cells"], sum(map(bool, body)))
        self.assertEqual(report["pack_hash"], hashlib.sha256(pack).hexdigest())
        self.assertTrue((ASSETS / "model.vxp").read_bytes() == pack)
        text = mesh.scene(size, core, body, mm, True, [(208, 256, True, 2)])
        self.assertTrue((ASSETS / "scene.ron").read_text(encoding="utf-8") == text)
        # Daylight in the arch and air inside the service bay. Validate
        # physical occupancy across the whole arch, including both ribs.
        for z in range(size[2]):
            self.assertEqual(body[mesh.cell_id((18, 21, z), size)], 0)
        self.assertEqual(body[mesh.cell_id((18, 13, 14), size)], 0)
        self.assertTrue(body[mesh.cell_id((6, 7, 13), size)])


if __name__ == "__main__":
    unittest.main()
