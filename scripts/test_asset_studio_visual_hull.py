"""Unit tests for deterministic strict visual hull reconstruction."""

import json
import unittest

try:
    import asset_studio_visual_hull as visual_hull
except ModuleNotFoundError:
    from scripts import asset_studio_visual_hull as visual_hull


def voxel_index(size: tuple[int, int, int], x: int, y: int, z: int) -> int:
    nx, ny, _ = size
    return x + nx * (y + ny * z)


def make_volume(size: tuple[int, int, int], cells) -> bytes:
    nx, ny, nz = size
    buf = bytearray(nx * ny * nz)
    for x, y, z in cells:
        assert 0 <= x < nx and 0 <= y < ny and 0 <= z < nz
        buf[x + nx * (y + ny * z)] = 1
    return bytes(buf)


def project_orthos(size: tuple[int, int, int], volume: bytes) -> tuple[bytes, bytes, bytes]:
    nx, ny, nz = size
    front = bytearray(nz * ny)
    side = bytearray(nx * ny)
    top = bytearray(nx * nz)
    for z in range(nz):
        for y in range(ny):
            v = ny - 1 - y
            base = nx * (y + ny * z)
            for x in range(nx):
                if volume[base + x]:
                    front[z + nz * v] = 1
                    side[x + nx * v] = 1
                    top[x + nx * z] = 1
    return bytes(front), bytes(side), bytes(top)


class TestAssetStudioVisualHull(unittest.TestCase):
    def test_contract_axes_and_row_major_orientation(self):
        # Asymmetric 4-voxel corner in size=(2, 3, 4):
        # (1,0,3), (0,0,3), (1,1,3), (1,0,2)
        size = (2, 3, 4)
        # front: width nz=4, height ny=3 (z right, y up -> row 0 is y=2, row 2 is y=0)
        front = bytes([
            0, 0, 0, 0,
            0, 0, 0, 1,
            0, 0, 1, 1,
        ])
        # side: width nx=2, height ny=3 (x right, y up -> row 0 is y=2, row 2 is y=0)
        side = bytes([
            0, 0,
            0, 1,
            1, 1,
        ])
        # top: width nx=2, height nz=4 (x right, z DOWN -> row 0 is z=0, row 3 is z=3)
        top = bytes([
            0, 0,
            0, 0,
            0, 1,
            1, 1,
        ])

        body, metrics = visual_hull.reconstruct(size, front, side, top)
        self.assertIsInstance(body, bytes)
        self.assertEqual(len(body), 2 * 3 * 4)

        expected = make_volume(size, [(1, 0, 3), (0, 0, 3), (1, 1, 3), (1, 0, 2)])
        self.assertEqual(body, expected)
        self.assertEqual(metrics["removed"], 0)
        self.assertEqual(metrics["iou"], {"front": 1.0, "side": 1.0, "top": 1.0})
        self.assertEqual(json.loads(json.dumps(metrics)), metrics)

    def test_single_voxel_minimum_grid(self):
        body, metrics = visual_hull.reconstruct((1, 1, 1), b"\x01", b"\x01", b"\x01")
        self.assertEqual(body, b"\x01")
        self.assertEqual(metrics["removed"], 0)
        self.assertEqual(metrics["iou"], {"front": 1.0, "side": 1.0, "top": 1.0})

    def test_holes_vertical_courtyard_window_and_arch(self):
        # 1. Vertical hollow courtyard shaft (hole in top mask).
        size_ring = (5, 4, 5)
        ring_cells = [
            (x, y, z)
            for z in range(5)
            for y in range(4)
            for x in range(5)
            if not (1 <= x <= 3 and 1 <= z <= 3)
        ]
        expected_ring = make_volume(size_ring, ring_cells)
        front, side, top = project_orthos(size_ring, expected_ring)
        body_ring, metrics_ring = visual_hull.reconstruct(size_ring, front, side, top)
        self.assertEqual(body_ring, expected_ring)
        self.assertEqual(metrics_ring["removed"], 0)
        self.assertEqual(metrics_ring["iou"], {"front": 1.0, "side": 1.0, "top": 1.0})

        # 2. Enclosed horizontal window + open ground arch along Z (overhangs supported via pillars).
        size_arch = (7, 6, 4)
        arch_cells = [
            (x, y, z)
            for z in range(4)
            for y in range(6)
            for x in range(7)
            if not (1 <= x <= 2 and 3 <= y <= 4)
            and not (4 <= x <= 5 and 0 <= y <= 2)
        ]
        expected_arch = make_volume(size_arch, arch_cells)
        front, side, top = project_orthos(size_arch, expected_arch)
        body_arch, metrics_arch = visual_hull.reconstruct(size_arch, front, side, top)
        self.assertEqual(body_arch, expected_arch)
        self.assertEqual(metrics_arch["removed"], 0)
        self.assertEqual(metrics_arch["iou"], {"front": 1.0, "side": 1.0, "top": 1.0})

    def test_holes_three_axis_cross_tunnels(self):
        # 5x5x5 cube with three orthogonal center tunnels along X, Y, and Z.
        size = (5, 5, 5)
        cells = [
            (x, y, z)
            for z in range(5)
            for y in range(5)
            for x in range(5)
            if not (x == 2 and y == 2)
            and not (x == 2 and z == 2)
            and not (y == 2 and z == 2)
        ]
        expected = make_volume(size, cells)
        front, side, top = project_orthos(size, expected)
        body, metrics = visual_hull.reconstruct(size, front, side, top)
        self.assertEqual(body, expected)
        self.assertEqual(metrics["removed"], 0)
        self.assertEqual(metrics["iou"], {"front": 1.0, "side": 1.0, "top": 1.0})

    def test_disconnected_grounded_and_diagonal_components_pruned(self):
        # Main 5x4x5 grounded block (100 voxels) + detached grounded 2-voxel piece at (6..7, 0, 5).
        size = (8, 4, 6)
        main_cells = [
            (x, y, z)
            for z in range(5)
            for y in range(4)
            for x in range(5)
        ]
        expected_main = make_volume(size, main_cells)
        combined = make_volume(size, main_cells + [(6, 0, 5), (7, 0, 5)])
        front, side, top = project_orthos(size, combined)

        body, metrics = visual_hull.reconstruct(size, front, side, top)
        self.assertEqual(body, expected_main)
        self.assertEqual(metrics["removed"], 2)
        self.assertAlmostEqual(metrics["iou"]["front"], 20 / 21)
        self.assertAlmostEqual(metrics["iou"]["side"], 10 / 11)
        self.assertAlmostEqual(metrics["iou"]["top"], 25 / 27)

        # Edge-adjacent (18-connected, not 6-connected) grounded voxel at (4, 0, 4) must be pruned.
        size_diag = (6, 4, 6)
        core_cells = [(x, y, z) for z in range(4) for y in range(3) for x in range(4)]
        expected_core = make_volume(size_diag, core_cells)
        edge_touch = make_volume(size_diag, core_cells + [(4, 0, 4)])
        f_edge, s_edge, t_edge = project_orthos(size_diag, edge_touch)
        body_edge, metrics_edge = visual_hull.reconstruct(size_diag, f_edge, s_edge, t_edge)
        self.assertEqual(body_edge, expected_core)
        self.assertEqual(metrics_edge["removed"], 1)

        # Corner-adjacent (26-connected, floating at y=3) voxel at (4, 3, 4) must be pruned.
        corner_touch = make_volume(size_diag, core_cells + [(4, 3, 4)])
        f_corner, s_corner, t_corner = project_orthos(size_diag, corner_touch)
        body_corner, metrics_corner = visual_hull.reconstruct(
            size_diag, f_corner, s_corner, t_corner
        )
        self.assertEqual(body_corner, expected_core)
        self.assertEqual(metrics_corner["removed"], 1)

    def test_unsupported_floating_voxels_pruned_or_rejected(self):
        # Floating noise speck at (2, 5, 2) above a 5x4x5 grounded base is pruned cleanly.
        size = (5, 6, 5)
        base_cells = [(x, y, z) for z in range(5) for y in range(4) for x in range(5)]
        expected = make_volume(size, base_cells)
        with_speck = make_volume(size, base_cells + [(2, 5, 2)])
        front, side, top = project_orthos(size, with_speck)

        body, metrics = visual_hull.reconstruct(size, front, side, top)
        self.assertEqual(body, expected)
        self.assertEqual(body[voxel_index(size, 2, 5, 2)], 0)
        self.assertEqual(metrics["removed"], 1)
        self.assertAlmostEqual(metrics["iou"]["front"], 20 / 21)
        self.assertAlmostEqual(metrics["iou"]["side"], 20 / 21)
        self.assertEqual(metrics["iou"]["top"], 1.0)

        # Entirely floating object (no voxels at y=0) has 0 supported voxels -> ValueError.
        floating = make_volume((4, 5, 4), [(x, y, z) for z in range(4) for y in range(2, 5) for x in range(4)])
        f_flt, s_flt, t_flt = project_orthos((4, 5, 4), floating)
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((4, 5, 4), f_flt, s_flt, t_flt)

        # A slab directly on the roof is part of the body.
        slab = [(x, y, z) for z in range(5) for y in range(4, 6) for x in range(5)]
        joined = make_volume(size, base_cells + slab)
        self.assertEqual(visual_hull.reconstruct(size, *project_orthos(size, joined))[0], joined)

        # Leave y=4 empty. Removing the floating slab drops IoU to 20/30.
        gap = (5, 7, 5)
        floating = make_volume(gap, base_cells + [(x,y+1,z) for x,y,z in slab])
        with self.assertRaisesRegex(ValueError, "IoU"):
            visual_hull.reconstruct(gap, *project_orthos(gap, floating))

    def test_deterministic_tie_break_on_equal_size_components(self):
        # Two disconnected grounded 6-connected components of exact equal volume (96 voxels each):
        # C1 has min linear index 1 at (1, 0, 0) and covers 100% of front/side and 21/27 of top.
        # C2 has min linear index 1287 at (7, 0, 8) and also has 6 * 16 = 96 voxels.
        size = (10, 16, 10)
        t1_tall = [(0, 8), (0, 9), (7, 0), (8, 0), (9, 0)]
        t1_short = (
            [(0, z) for z in range(1, 8)]
            + [(x, 0) for x in range(1, 7)]
            + [(1, 1), (2, 1), (3, 1)]
        )
        t2_tall = [(x, z) for z in (8, 9) for x in (7, 8, 9)]

        c1_cells = (
            [(x, y, z) for x, z in t1_tall for y in range(16)]
            + [(x, 0, z) for x, z in t1_short]
        )
        c2_cells = [(x, y, z) for x, z in t2_tall for y in range(16)]
        self.assertEqual(len(c1_cells), 96)
        self.assertEqual(len(c2_cells), 96)

        expected_c1 = make_volume(size, c1_cells)
        both = make_volume(size, c1_cells + c2_cells)
        front, side, top = project_orthos(size, both)

        body1, metrics1 = visual_hull.reconstruct(size, front, side, top)
        body2, metrics2 = visual_hull.reconstruct(size, front, side, top)
        self.assertEqual(body1, expected_c1)
        self.assertEqual(body1, body2)
        self.assertEqual(metrics1, metrics2)
        self.assertEqual(metrics1["removed"], 96)
        self.assertEqual(metrics1["iou"]["front"], 1.0)
        self.assertEqual(metrics1["iou"]["side"], 1.0)
        self.assertAlmostEqual(metrics1["iou"]["top"], 21 / 27)

    def test_contradictions_and_iou_boundary(self):
        # 1. Direct Y-height contradiction between front (y=2) and side (y=0) -> empty intersection.
        size = (3, 3, 3)
        front_top_row = b"\x01\x01\x01" + b"\x00" * 6
        side_bottom_row = b"\x00" * 6 + b"\x01\x01\x01"
        top_full = b"\x01" * 9
        with self.assertRaises(ValueError):
            visual_hull.reconstruct(size, front_top_row, side_bottom_row, top_full)

        # 2. Pairwise-consistent 3-way contradiction on 2x2x2 -> empty 3D intersection.
        top_2 = bytes([1, 0, 0, 1])    # (0,0), (1,1)
        side_2 = bytes([0, 1, 1, 0])   # (1, y=1), (0, y=0)
        front_2 = bytes([1, 0, 0, 1])  # (0, y=1), (1, y=0)
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((2, 2, 2), front_2, side_2, top_2)

        # 3. Exact IoU threshold 0.72 passes (72/100 and 126/175), while 0.71 fails on each view.
        body_ok, metrics_ok = visual_hull.reconstruct(
            (100, 1, 1),
            b"\x01",
            b"\x01" * 72 + b"\x00" * 28,
            b"\x01" * 100,
        )
        self.assertEqual(body_ok.count(1), 72)
        self.assertEqual(metrics_ok["iou"]["top"], 0.72)

        # Non-power-of-two multiple 126 / 175 == 18 / 25 == 0.72 exact boundary check.
        _, metrics_gcd = visual_hull.reconstruct(
            (25, 1, 7),
            b"\x01" * 7,
            b"\x01" * 18 + b"\x00" * 7,
            b"\x01" * 175,
        )
        self.assertEqual(metrics_gcd["iou"]["top"], 0.72)

        # top IoU = 71/100 < 0.72 -> ValueError
        with self.assertRaises(ValueError):
            visual_hull.reconstruct(
                (100, 1, 1),
                b"\x01",
                b"\x01" * 71 + b"\x00" * 29,
                b"\x01" * 100,
            )

        # side IoU = 71/100 < 0.72 -> ValueError
        with self.assertRaises(ValueError):
            visual_hull.reconstruct(
                (100, 1, 1),
                b"\x01",
                b"\x01" * 100,
                b"\x01" * 71 + b"\x00" * 29,
            )

        # front IoU = 71/100 < 0.72 -> ValueError
        with self.assertRaises(ValueError):
            visual_hull.reconstruct(
                (1, 1, 100),
                b"\x01" * 100,
                b"\x01",
                b"\x01" * 71 + b"\x00" * 29,
            )

    def test_invalid_shape_length_values_and_axis_limits(self):
        for bad_size in (
            (),
            (4, 4),
            (4, 4, 4, 4),
            (0, 2, 2),
            (2, -1, 2),
            (129, 1, 1),
            (1, 129, 1),
            (1, 1, 129),
            (True, 1, 1),
            (2.0, 2, 2),
            "222",
            None,
        ):
            with self.assertRaises(ValueError):
                visual_hull.reconstruct(bad_size, b"\x01", b"\x01", b"\x01")

        # Wrong mask lengths
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((2, 3, 4), b"\x01" * 11, b"\x01" * 6, b"\x01" * 8)
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((2, 3, 4), b"\x01" * 12, b"\x01" * 7, b"\x01" * 8)
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((2, 3, 4), b"\x01" * 12, b"\x01" * 6, b"\x01" * 9)

        # Invalid mask values (ASCII '1', 2, 255), empty masks, and non-bytes types
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((2, 2, 2), b"0101", b"\x01" * 4, b"\x01" * 4)
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((2, 2, 2), b"\x01" * 4, b"\x01\x01\x02\x01", b"\x01" * 4)
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((2, 2, 2), b"\x01" * 4, b"\x01" * 4, b"\x01\x01\xff\x01")
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((2, 2, 2), b"\x00" * 4, b"\x01" * 4, b"\x01" * 4)
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((2, 2, 2), "1111", b"\x01" * 4, b"\x01" * 4)  # type: ignore[arg-type]
        with self.assertRaises(ValueError):
            visual_hull.reconstruct((2, 2, 2), [1, 1, 1, 1], b"\x01" * 4, b"\x01" * 4)  # type: ignore[arg-type]

    def test_max_128_per_axis_stepped_hull(self):
        size = (128, 128, 128)
        # Base y in 0..63 covers full 128x128; upper tower y in 64..127 covers x in 0..63, z in 0..95.
        front = (b"\x01" * 96 + b"\x00" * 32) * 64 + (b"\x01" * 128) * 64
        side = (b"\x01" * 64 + b"\x00" * 64) * 64 + (b"\x01" * 128) * 64
        top = b"\x01" * (128 * 128)

        body, metrics = visual_hull.reconstruct(size, front, side, top)
        expected_voxels = 128 * 64 * 128 + 64 * 64 * 96
        self.assertEqual(len(body), 128 * 128 * 128)
        self.assertEqual(body.count(1), expected_voxels)
        self.assertEqual(body.count(0), 128**3 - expected_voxels)
        self.assertEqual(body[voxel_index(size, 63, 127, 95)], 1)
        self.assertEqual(body[voxel_index(size, 64, 127, 95)], 0)
        self.assertEqual(body[voxel_index(size, 63, 127, 96)], 0)
        self.assertEqual(body[voxel_index(size, 127, 63, 127)], 1)
        self.assertEqual(body[voxel_index(size, 127, 64, 127)], 0)
        self.assertEqual(metrics["removed"], 0)
        self.assertEqual(metrics["iou"], {"front": 1.0, "side": 1.0, "top": 1.0})


if __name__ == "__main__":
    unittest.main()
