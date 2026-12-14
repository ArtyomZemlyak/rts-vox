"""Unit tests for scripts/asset_studio_image_paint.py."""

from __future__ import annotations

import json
import unittest

try:
    import asset_studio_image_paint as image_paint
except ModuleNotFoundError:
    from scripts import asset_studio_image_paint as image_paint


BG = (255, 0, 255)
PALETTE = {
    1: (35, 101, 130),   # blue plate
    2: (62, 62, 62),     # neutral dark grey
    3: (20, 204, 222),   # cyan
    4: (200, 100, 0),    # orange
    5: (246, 234, 212),  # warm ivory
    6: (196, 210, 211),  # cool alloy
    7: (220, 40, 40),    # red
    8: (40, 200, 60),    # green
    9: (40, 80, 230),    # cobalt
    10: (240, 220, 40),  # yellow
}

# Mirrors crates/render/src/model.rs SIDES and others().
RUST_SIDES = (
    (1, 0, 0),
    (-1, 0, 0),
    (0, 1, 0),
    (0, -1, 0),
    (0, 0, 1),
    (0, 0, -1),
)


def rust_others(axis: int) -> tuple[int, int]:
    if axis == 0:
        return (1, 2)
    if axis == 1:
        return (2, 0)
    return (0, 1)


def idx(size: tuple[int, int, int], x: int, y: int, z: int) -> int:
    nx, ny, _ = size
    return x + nx * (y + ny * z)


def make_body(
    size: tuple[int, int, int],
    cells: dict[tuple[int, int, int], int],
) -> bytes:
    nx, ny, nz = size
    buf = bytearray(nx * ny * nz)
    for (x, y, z), val in cells.items():
        buf[idx(size, x, y, z)] = val
    return bytes(buf)


def make_view(
    w_ortho: int,
    h_ortho: int,
    pixels: dict[tuple[int, int], tuple[int, int, int]] | None = None,
    fill: tuple[int, int, int] = BG,
) -> bytes:
    w2, h2 = 2 * w_ortho, 2 * h_ortho
    buf = bytearray(bytes(fill) * (w2 * h2))
    if pixels:
        for (px, py), rgb in pixels.items():
            off = 3 * (py * w2 + px)
            buf[off : off + 3] = bytes(rgb)
    return bytes(buf)


def paint_cell(
    pixels: dict[tuple[int, int], tuple[int, int, int]],
    u: int,
    v: int,
    tl: tuple[int, int, int],
    tr: tuple[int, int, int],
    bl: tuple[int, int, int],
    br: tuple[int, int, int],
) -> None:
    pixels[(2 * u, 2 * v)] = tl
    pixels[(2 * u + 1, 2 * v)] = tr
    pixels[(2 * u, 2 * v + 1)] = bl
    pixels[(2 * u + 1, 2 * v + 1)] = br


def paint_uniform_cell(
    pixels: dict[tuple[int, int], tuple[int, int, int]],
    u: int,
    v: int,
    rgb: tuple[int, int, int],
) -> None:
    paint_cell(pixels, u, v, rgb, rgb, rgb, rgb)


def decode_tiles(raw: bytes) -> dict[tuple[int, int, int, int], tuple[int, int, int, int]]:
    if len(raw) % 9 != 0:
        raise AssertionError(f"tile stream length {len(raw)} is not a multiple of 9")
    out: dict[tuple[int, int, int, int], tuple[int, int, int, int]] = {}
    prev_key = None
    for off in range(0, len(raw), 9):
        rec = raw[off : off + 9]
        key5 = tuple(rec[:5])
        if prev_key is not None and not (prev_key < key5):
            raise AssertionError(f"tiles not strictly sorted: {prev_key} before {key5}")
        prev_key = key5
        if rec[0] != 0:
            raise AssertionError(f"expected root layer 0, got {rec[0]}")
        out[(rec[1], rec[2], rec[3], rec[4])] = (rec[5], rec[6], rec[7], rec[8])
    return out


class TestAssetStudioImagePaint(unittest.TestCase):
    def test_subpixel_orientation_matches_rust_others_all_faces(self) -> None:
        size = (1, 1, 1)
        body = make_body(size, {(0, 0, 0): 1})

        # Distinct codes for each 2x2 scanline quadrant: TL=7, TR=8, BL=9, BR=10.
        front_px: dict[tuple[int, int], tuple[int, int, int]] = {}
        side_px: dict[tuple[int, int], tuple[int, int, int]] = {}
        top_px: dict[tuple[int, int], tuple[int, int, int]] = {}
        paint_cell(front_px, 0, 0, PALETTE[7], PALETTE[8], PALETTE[9], PALETTE[10])
        paint_cell(side_px, 0, 0, PALETTE[7], PALETTE[8], PALETTE[9], PALETTE[10])
        paint_cell(top_px, 0, 0, PALETTE[7], PALETTE[8], PALETTE[9], PALETTE[10])

        views = {
            "front": make_view(1, 1, front_px),
            "side": make_view(1, 1, side_px),
            "top": make_view(1, 1, top_px),
        }
        raw, metrics = image_paint.bake(size, body, views, PALETTE)
        tiles = decode_tiles(raw)

        # Single voxel gets faces 0, 1, 2, 4, 5 (never bottom face 3).
        self.assertEqual(set(tiles.keys()), {
            (0, 0, 0, 0),
            (0, 0, 0, 1),
            (0, 0, 0, 2),
            (0, 0, 0, 4),
            (0, 0, 0, 5),
        })

        # Direct verification against Rust model::others(face // 2) indexing d[u] + 2 * d[v].
        quad_codes = {(0, 0): 7, (1, 0): 8, (0, 1): 9, (1, 1): 10}  # (dx_img, dy_img) -> code

        # Front (z right -> dx=dZ, y up -> dy=1-dY) for faces 0 and 1.
        expected_front = [0, 0, 0, 0]
        u_ax, v_ax = rust_others(0)  # (1=Y, 2=Z)
        for dy_w in (0, 1):
            for dz_w in (0, 1):
                d = (0, dy_w, dz_w)
                expected_front[d[u_ax] + 2 * d[v_ax]] = quad_codes[(dz_w, 1 - dy_w)]
        self.assertEqual(tuple(expected_front), (9, 7, 10, 8))
        self.assertEqual(tiles[(0, 0, 0, 0)], tuple(expected_front))
        self.assertEqual(tiles[(0, 0, 0, 1)], tuple(expected_front))

        # Top (x right -> dx=dX, z DOWN -> dy=dZ) for face 2.
        # Note: differs from kupel (z right, x down) -> (0, 2, 1, 3), not (0, 1, 2, 3).
        expected_top = [0, 0, 0, 0]
        u_ax, v_ax = rust_others(1)  # (2=Z, 0=X)
        for dx_w in (0, 1):
            for dz_w in (0, 1):
                d = (dx_w, 0, dz_w)
                expected_top[d[u_ax] + 2 * d[v_ax]] = quad_codes[(dx_w, dz_w)]
        self.assertEqual(tuple(expected_top), (7, 9, 8, 10))
        self.assertEqual(tiles[(0, 0, 0, 2)], tuple(expected_top))

        # Side (x right -> dx=dX, y up -> dy=1-dY) for faces 4 and 5.
        expected_side = [0, 0, 0, 0]
        u_ax, v_ax = rust_others(2)  # (0=X, 1=Y)
        for dx_w in (0, 1):
            for dy_w in (0, 1):
                d = (dx_w, dy_w, 0)
                expected_side[d[u_ax] + 2 * d[v_ax]] = quad_codes[(dx_w, 1 - dy_w)]
        self.assertEqual(tuple(expected_side), (9, 10, 7, 8))
        self.assertEqual(tiles[(0, 0, 0, 4)], tuple(expected_side))
        self.assertEqual(tiles[(0, 0, 0, 5)], tuple(expected_side))

        self.assertEqual(metrics["tiles"], 5)
        self.assertEqual(metrics["uniform_tiles"], 0)
        self.assertEqual(metrics["subdivided_tiles"], 5)
        for name in ("front", "side", "top"):
            self.assertAlmostEqual(metrics["views"][name]["overlap"], 1.0)

    def test_asymmetric_macro_orientation_axes_and_top_x_right_z_down(self) -> None:
        # Distinct dimensions nx=3, ny=2, nz=4 catch any swapped width/height or flipped axis.
        size = (3, 2, 4)
        nx, ny, nz = size
        cells = {
            (x, y, z): 1
            for z in range(nz)
            for y in range(ny)
            for x in range(nx)
        }
        body = make_body(size, cells)

        # Top: width=nx=3 (x right), height=nz=4 (z DOWN).
        top_px: dict[tuple[int, int], tuple[int, int, int]] = {}
        paint_uniform_cell(top_px, 0, 0, PALETTE[7])  # x=0, z=0 -> top-left
        paint_uniform_cell(top_px, 2, 0, PALETTE[8])  # x=2, z=0 -> top-right
        paint_uniform_cell(top_px, 0, 3, PALETTE[9])  # x=0, z=3 -> bottom-left
        paint_uniform_cell(top_px, 2, 3, PALETTE[10]) # x=2, z=3 -> bottom-right

        # Front: width=nz=4 (z right), height=ny=2 (y up -> v = ny - 1 - y).
        front_px: dict[tuple[int, int], tuple[int, int, int]] = {}
        paint_uniform_cell(front_px, 0, 0, PALETTE[7])  # z=0, y=1 -> top-left
        paint_uniform_cell(front_px, 3, 0, PALETTE[8])  # z=3, y=1 -> top-right
        paint_uniform_cell(front_px, 0, 1, PALETTE[9])  # z=0, y=0 -> bottom-left
        paint_uniform_cell(front_px, 3, 1, PALETTE[10]) # z=3, y=0 -> bottom-right

        # Side: width=nx=3 (x right), height=ny=2 (y up -> v = ny - 1 - y).
        side_px: dict[tuple[int, int], tuple[int, int, int]] = {}
        paint_uniform_cell(side_px, 0, 0, PALETTE[7])  # x=0, y=1 -> top-left
        paint_uniform_cell(side_px, 2, 0, PALETTE[8])  # x=2, y=1 -> top-right
        paint_uniform_cell(side_px, 0, 1, PALETTE[9])  # x=0, y=0 -> bottom-left
        paint_uniform_cell(side_px, 2, 1, PALETTE[10]) # x=2, y=0 -> bottom-right

        views = {
            "front": make_view(nz, ny, front_px),
            "side": make_view(nx, ny, side_px),
            "top": make_view(nx, nz, top_px),
        }
        raw, metrics = image_paint.bake(size, body, views, PALETTE)
        tiles = decode_tiles(raw)

        # Verify top corners at y = ny - 1 = 1, and no face 3 anywhere.
        self.assertEqual(tiles[(0, 1, 0, 2)], (7, 7, 7, 7))
        self.assertEqual(tiles[(2, 1, 0, 2)], (8, 8, 8, 8))
        self.assertEqual(tiles[(0, 1, 3, 2)], (9, 9, 9, 9))
        self.assertEqual(tiles[(2, 1, 3, 2)], (10, 10, 10, 10))
        self.assertFalse(any(face == 3 for _, _, _, face in tiles))

        # Verify front corners at x=2 (face 0) and mirrored at x=0 (face 1).
        for x, face in ((2, 0), (0, 1)):
            self.assertEqual(tiles[(x, 1, 0, face)], (7, 7, 7, 7))
            self.assertEqual(tiles[(x, 1, 3, face)], (8, 8, 8, 8))
            self.assertEqual(tiles[(x, 0, 0, face)], (9, 9, 9, 9))
            self.assertEqual(tiles[(x, 0, 3, face)], (10, 10, 10, 10))

        # Verify side corners at z=3 (face 4) and mirrored at z=0 (face 5).
        for z, face in ((3, 4), (0, 5)):
            self.assertEqual(tiles[(0, 1, z, face)], (7, 7, 7, 7))
            self.assertEqual(tiles[(2, 1, z, face)], (8, 8, 8, 8))
            self.assertEqual(tiles[(0, 0, z, face)], (9, 9, 9, 9))
            self.assertEqual(tiles[(2, 0, z, face)], (10, 10, 10, 10))

        # Solid 3x2x4 box: front=8*2=16, side=6*2=12, top=12 -> 40 tiles.
        self.assertEqual(metrics["tiles"], 40)
        self.assertEqual(metrics["faces"], {"0": 8, "1": 8, "2": 12, "4": 6, "5": 6})

    def test_mirroring_stepped_extremes_and_cavity_exclusion(self) -> None:
        # 5x3x5 hollow shell with an interior floating pillar at (2, 1, 2),
        # plus stepped outer walls so opposite extremes lie at different depths.
        size = (5, 3, 5)
        cells: dict[tuple[int, int, int], int] = {}
        # Outer shell at y=0..2 with stepped walls on x and z.
        for z in range(5):
            for y in range(3):
                for x in range(5):
                    if y in (0, 2) or x in (0, 4) or z in (0, 4):
                        cells[(x, y, z)] = 1
        # Carve an outer recess on +X at (4, 1, 2) so front hits x=3 there,
        # while keeping x=0 at the back!
        del cells[(4, 1, 2)]
        cells[(3, 1, 2)] = 1
        # Interior floating voxel inside the hollow cavity (completely occluded).
        cells[(2, 1, 2)] = 1

        body = make_body(size, cells)
        front_px: dict[tuple[int, int], tuple[int, int, int]] = {}
        paint_uniform_cell(front_px, 2, 1, PALETTE[3])  # z=2, y=1 (ny-1-y = 1)
        views = {
            "front": make_view(5, 3, front_px),
            "side": make_view(5, 3),
            "top": make_view(5, 5),
        }
        raw, _ = image_paint.bake(size, body, views, PALETTE)
        tiles = decode_tiles(raw)

        # Ray at (y=1, z=2) hits recessed x=3 (face 0) and mirrors to x=0 (face 1).
        self.assertEqual(tiles[(3, 1, 2, 0)], (3, 3, 3, 3))
        self.assertEqual(tiles[(0, 1, 2, 1)], (3, 3, 3, 3))

        # Interior floating voxel at (2, 1, 2) must receive ZERO tiles on any face.
        self.assertFalse(any((x, y, z) == (2, 1, 2) for x, y, z, _ in tiles))

        # Every emitted tile must face empty air or out-of-bounds (Rust paint.rs invariant).
        for x, y, z, face in tiles:
            dx, dy, dz = RUST_SIDES[face]
            nx_p, ny_p, nz_p = x + dx, y + dy, z + dz
            if 0 <= nx_p < 5 and 0 <= ny_p < 3 and 0 <= nz_p < 5:
                self.assertEqual(
                    body[idx(size, nx_p, ny_p, nz_p)],
                    0,
                    f"tile {(x, y, z, face)} faces solid neighbour {(nx_p, ny_p, nz_p)}",
                )

    def test_role_voxels_skipped_and_still_occlude_rays(self) -> None:
        # 3x1x1 bar:
        #   x=0: armour (role=0, color=1)
        #   x=1: armour (role=0, color=2)
        #   x=2: sensor (role=4, color=3) -> 0x43
        size = (3, 1, 1)
        body = make_body(size, {
            (0, 0, 0): 1,
            (1, 0, 0): 2,
            (2, 0, 0): (4 << 4) | 3,
        })
        views = {
            "front": make_view(1, 1, fill=PALETTE[7]),
            "side": make_view(3, 1, fill=PALETTE[8]),
            "top": make_view(3, 1, fill=PALETTE[9]),
        }
        raw, metrics = image_paint.bake(size, body, views, PALETTE)
        tiles = decode_tiles(raw)

        # Role voxel (2, 0, 0) must have NO tiles on any face.
        self.assertFalse(any((x, y, z) == (2, 0, 0) for x, y, z, _ in tiles))

        # Front (+X) ray hit (2, 0, 0) and stopped: occluded (1, 0, 0) must NOT get face 0!
        self.assertNotIn((1, 0, 0, 0), tiles)
        self.assertNotIn((0, 0, 0, 0), tiles)

        # Mirrored opposite extreme (-X) is armour (0, 0, 0), so it STILL gets face 1.
        self.assertEqual(tiles[(0, 0, 0, 1)], (7, 7, 7, 7))
        self.assertNotIn((1, 0, 0, 1), tiles)

        # Armour voxels (0, 0, 0) and (1, 0, 0) still get top (face 2) and side (faces 4, 5).
        for x in (0, 1):
            self.assertEqual(tiles[(x, 0, 0, 2)], (9, 9, 9, 9))
            self.assertEqual(tiles[(x, 0, 0, 4)], (8, 8, 8, 8))
            self.assertEqual(tiles[(x, 0, 0, 5)], (8, 8, 8, 8))

        # Skipped faces for (2, 0, 0): face 0 (front), face 4 & 5 (side), face 2 (top) = 4.
        self.assertEqual(metrics["role_skipped"], 4)
        self.assertEqual(metrics["tiles"], 7)

    def test_exact_magenta_background_fallback_and_near_magenta(self) -> None:
        # 2x1x1 bar: x=0 has base 5, x=1 has base 6.
        size = (2, 1, 1)
        body = make_body(size, {(0, 0, 0): 5, (1, 0, 0): 6})

        # Front 2x2 block: TL=PALETTE[7], TR=exact BG, BL=near-magenta (254,0,255), BR=exact BG.
        front_px: dict[tuple[int, int], tuple[int, int, int]] = {}
        paint_cell(front_px, 0, 0, PALETTE[7], BG, (254, 0, 255), BG)

        # Even if (255, 0, 255) is present in palette, exact (255, 0, 255) must still be background.
        palette_with_magenta = dict(PALETTE)
        palette_with_magenta[11] = BG

        views = {
            "front": make_view(1, 1, front_px),
            "side": make_view(2, 1),  # all magenta -> full fallback
            "top": make_view(2, 1),   # all magenta -> full fallback
        }
        raw, metrics = image_paint.bake(size, body, views, palette_with_magenta)
        tiles = decode_tiles(raw)

        # Front subpixel order is (BL, TL, BR, TR) = (near-magenta -> 11, 7, fallback, fallback).
        # x=1 (face 0) falls back to its own base 6; x=0 (face 1) falls back to its own base 5.
        self.assertEqual(tiles[(1, 0, 0, 0)], (11, 7, 6, 6))
        self.assertEqual(tiles[(0, 0, 0, 1)], (11, 7, 5, 5))

        # Side and top are all magenta -> fallback to each cell's own low nibble.
        self.assertEqual(tiles[(0, 0, 0, 2)], (5, 5, 5, 5))
        self.assertEqual(tiles[(1, 0, 0, 2)], (6, 6, 6, 6))
        self.assertEqual(tiles[(0, 0, 0, 4)], (5, 5, 5, 5))
        self.assertEqual(tiles[(1, 0, 0, 5)], (6, 6, 6, 6))

        # Front had 2 painted + 2 fallback per face across 2 faces = 4 painted, 4 fallback.
        self.assertEqual(metrics["views"]["front"]["subpixels_painted"], 4)
        self.assertEqual(metrics["views"]["front"]["subpixels_fallback"], 4)
        self.assertAlmostEqual(metrics["views"]["front"]["overlap"], 0.5)

    def test_nearest_palette_preserves_color_and_deterministic_ties(self) -> None:
        size = (1, 1, 1)
        body = make_body(size, {(0, 0, 0): 1})

        # Shaded chromatic colours that Euclidean RGB would wash out to neutral/cool grey:
        #   TL = (25, 70, 90)    -> shaded blue plate (1) vs neutral grey (2: 62,62,62)
        #   TR = (120, 60, 0)    -> shaded orange (4) vs neutral grey (2: 62,62,62)
        #   BL = (220, 200, 170) -> warm ivory (5) vs cool alloy (6)
        #   BR = (20, 204, 222)  -> exact cyan (3)
        top_px: dict[tuple[int, int], tuple[int, int, int]] = {}
        paint_cell(
            top_px,
            0,
            0,
            (25, 70, 90),
            (120, 60, 0),
            (220, 200, 170),
            PALETTE[3],
        )
        views = {
            "front": make_view(1, 1),
            "side": make_view(1, 1),
            "top": make_view(1, 1, top_px),
        }
        raw, _ = image_paint.bake(size, body, views, PALETTE)
        tiles = decode_tiles(raw)
        # Top order is (TL, BL, TR, BR) -> (1, 5, 4, 3).
        self.assertEqual(tiles[(0, 0, 0, 2)], (1, 5, 4, 3))

        # Exact tie must pick the lowest palette key regardless of insertion order.
        tie_a = {9: (100, 100, 100), 3: (200, 200, 200)}
        tie_b = {3: (200, 200, 200), 9: (100, 100, 100)}
        tie_views = {
            "front": make_view(1, 1, fill=(150, 150, 150)),
            "side": make_view(1, 1, fill=(150, 150, 150)),
            "top": make_view(1, 1, fill=(150, 150, 150)),
        }
        raw_a, _ = image_paint.bake(size, body, tie_views, tie_a)
        raw_b, _ = image_paint.bake(size, body, tie_views, tie_b)
        self.assertEqual(raw_a, raw_b)
        self.assertEqual(decode_tiles(raw_a)[(0, 0, 0, 2)], (3, 3, 3, 3))

    def test_json_metrics_empty_body_and_overlap_spill(self) -> None:
        size = (2, 2, 2)
        # Empty body with all-magenta views.
        empty = bytes(8)
        bg_views = {
            "front": make_view(2, 2),
            "side": make_view(2, 2),
            "top": make_view(2, 2),
        }
        raw, metrics = image_paint.bake(size, empty, bg_views, PALETTE)
        self.assertEqual(raw, b"")
        self.assertEqual(metrics["tiles"], 0)
        self.assertEqual(metrics["subpixels_painted"], 0)
        self.assertEqual(metrics["subpixels_fallback"], 0)
        for name in ("front", "side", "top"):
            self.assertAlmostEqual(metrics["views"][name]["overlap"], 1.0)
        roundtrip = json.loads(json.dumps(metrics))
        self.assertEqual(roundtrip, metrics)

        # Single voxel at (0, 0, 0) with spilled art outside its silhouette in top view.
        body = bytearray(make_body(size, {(0, 0, 0): 2}))
        top_px: dict[tuple[int, int], tuple[int, int, int]] = {}
        paint_uniform_cell(top_px, 0, 0, PALETTE[3])  # 4 pixels inside silhouette
        paint_uniform_cell(top_px, 1, 1, PALETTE[3])  # 4 pixels spilled outside silhouette
        views = {
            "front": bytearray(make_view(2, 2)),
            "side": memoryview(make_view(2, 2)),
            "top": make_view(2, 2, top_px),
        }
        raw2, metrics2 = image_paint.bake(size, body, views, PALETTE)
        self.assertEqual(len(raw2), 5 * 9)
        top_m = metrics2["views"]["top"]
        self.assertEqual(top_m["guide_pixels"], 4)
        self.assertEqual(top_m["art_pixels"], 8)
        self.assertEqual(top_m["intersection_pixels"], 4)
        self.assertEqual(top_m["union_pixels"], 8)
        self.assertAlmostEqual(top_m["overlap"], 0.5)
        self.assertEqual(json.loads(json.dumps(metrics2)), metrics2)

    def test_validation_errors(self) -> None:
        size = (2, 1, 1)
        body = make_body(size, {(0, 0, 0): 1})
        views = {
            "front": make_view(1, 1),
            "side": make_view(2, 1),
            "top": make_view(2, 1),
        }

        with self.assertRaises(ValueError):
            image_paint.bake((0, 1, 1), b"", views, PALETTE)
        with self.assertRaises(ValueError):
            image_paint.bake((257, 1, 1), bytes(257), views, PALETTE)
        with self.assertRaises(ValueError):
            image_paint.bake(size, b"\x01", views, PALETTE)
        with self.assertRaises(ValueError):
            image_paint.bake(size, body, {"front": views["front"], "side": views["side"]}, PALETTE)
        with self.assertRaises(ValueError):
            bad_views = dict(views)
            bad_views["top"] = views["top"][:-3]
            image_paint.bake(size, body, bad_views, PALETTE)
        with self.assertRaises(ValueError):
            image_paint.bake(size, body, views, {})
        with self.assertRaises(ValueError):
            image_paint.bake(size, body, views, {0: (10, 20, 30)})
        with self.assertRaises(ValueError):
            image_paint.bake(size, body, views, {1: (256, 0, 0)})


if __name__ == "__main__":
    unittest.main()
