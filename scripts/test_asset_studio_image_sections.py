"""Unit tests for scripts/asset_studio_image_sections.py."""

from __future__ import annotations

from collections import deque
import json
from pathlib import Path
import sys
import unittest

_SCRIPTS_DIR = str(Path(__file__).resolve().parent)
if _SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, _SCRIPTS_DIR)

from asset_studio_image_sections import _restore_connectivity, carve


def _idx(size: tuple[int, int, int], x: int, y: int, z: int) -> int:
    nx, ny, _ = size
    return x + nx * (y + ny * z)


def _sec_idx(nx: int, ny: int, x: int, y: int) -> int:
    return (ny - 1 - y) * nx + x


def _hull_from_orthos(
    size: tuple[int, int, int], top: bytes, front: bytes, side: bytes
) -> bytes:
    """Build strict 3-view visual hull matching the ortho contract."""
    nx, ny, nz = size
    out = bytearray(nx * ny * nz)
    for z in range(nz):
        for y in range(ny):
            f_row = (ny - 1 - y) * nz
            s_row = (ny - 1 - y) * nx
            t_row = z * nx
            for x in range(nx):
                if top[t_row + x] and front[f_row + z] and side[s_row + x]:
                    out[_idx(size, x, y, z)] = 1
    return bytes(out)


def _project_orthos(
    size: tuple[int, int, int], body: bytes
) -> tuple[bytes, bytes, bytes]:
    nx, ny, nz = size
    top = bytearray(nx * nz)
    front = bytearray(nz * ny)
    side = bytearray(nx * ny)
    for z in range(nz):
        for y in range(ny):
            for x in range(nx):
                if body[_idx(size, x, y, z)]:
                    top[z * nx + x] = 1
                    front[(ny - 1 - y) * nz + z] = 1
                    side[(ny - 1 - y) * nx + x] = 1
    return bytes(top), bytes(front), bytes(side)


def _six_axis_extrema(size: tuple[int, int, int], body: bytes) -> dict:
    nx, ny, nz = size
    x_rays: dict[tuple[int, int], tuple[int, int]] = {}
    y_rays: dict[tuple[int, int], tuple[int, int]] = {}
    z_rays: dict[tuple[int, int], tuple[int, int]] = {}

    for z in range(nz):
        for y in range(ny):
            xs = [x for x in range(nx) if body[_idx(size, x, y, z)]]
            if xs:
                x_rays[(y, z)] = (xs[0], xs[-1])
    for z in range(nz):
        for x in range(nx):
            ys = [y for y in range(ny) if body[_idx(size, x, y, z)]]
            if ys:
                y_rays[(x, z)] = (ys[0], ys[-1])
    for y in range(ny):
        for x in range(nx):
            zs = [z for z in range(nz) if body[_idx(size, x, y, z)]]
            if zs:
                z_rays[(x, y)] = (zs[0], zs[-1])

    return {"x": x_rays, "y": y_rays, "z": z_rays}


def _exterior_air(size: tuple[int, int, int], body: bytes) -> set[int]:
    nx, ny, nz = size
    visited: set[int] = set()
    q: deque[tuple[int, int, int]] = deque()
    for z in range(nz):
        for y in range(ny):
            for x in range(nx):
                if x in (0, nx - 1) or y in (0, ny - 1) or z in (0, nz - 1):
                    i = _idx(size, x, y, z)
                    if body[i] == 0 and i not in visited:
                        visited.add(i)
                        q.append((x, y, z))
    while q:
        x, y, z = q.popleft()
        for dx, dy, dz in (
            (-1, 0, 0),
            (1, 0, 0),
            (0, -1, 0),
            (0, 1, 0),
            (0, 0, -1),
            (0, 0, 1),
        ):
            xx, yy, zz = x + dx, y + dy, z + dz
            if 0 <= xx < nx and 0 <= yy < ny and 0 <= zz < nz:
                ni = _idx(size, xx, yy, zz)
                if body[ni] == 0 and ni not in visited:
                    visited.add(ni)
                    q.append((xx, yy, zz))
    return visited


def _count_components(size: tuple[int, int, int], body: bytes) -> int:
    nx, ny, nz = size
    visited: set[int] = set()
    comps = 0
    for z in range(nz):
        for y in range(ny):
            for x in range(nx):
                i = _idx(size, x, y, z)
                if body[i] == 1 and i not in visited:
                    comps += 1
                    visited.add(i)
                    q = deque([(x, y, z)])
                    while q:
                        cx, cy, cz = q.popleft()
                        for dx, dy, dz in (
                            (-1, 0, 0),
                            (1, 0, 0),
                            (0, -1, 0),
                            (0, 1, 0),
                            (0, 0, -1),
                            (0, 0, 1),
                        ):
                            xx, yy, zz = cx + dx, cy + dy, cz + dz
                            if 0 <= xx < nx and 0 <= yy < ny and 0 <= zz < nz:
                                ni = _idx(size, xx, yy, zz)
                                if body[ni] == 1 and ni not in visited:
                                    visited.add(ni)
                                    q.append((xx, yy, zz))
    return comps


class TestAssetStudioImageSections(unittest.TestCase):
    def _assert_invariants(
        self,
        size: tuple[int, int, int],
        hull: bytes,
        section: bytes,
        out: bytes,
        metrics: dict,
    ) -> None:
        nx, ny, nz = size
        self.assertIsInstance(out, bytes)
        self.assertEqual(len(out), nx * ny * nz)
        self.assertEqual(out.translate(None, b"\x00\x01"), b"")

        # Strict JSON metrics
        encoded = json.dumps(metrics, allow_nan=False)
        self.assertEqual(json.loads(encoded), metrics)

        # No added voxels; cuts only where section == 0
        carved: set[int] = set()
        for z in range(nz):
            for y in range(ny):
                for x in range(nx):
                    i = _idx(size, x, y, z)
                    self.assertLessEqual(out[i], hull[i], "must not add voxels")
                    if hull[i] == 1 and out[i] == 0:
                        carved.add(i)
                        self.assertEqual(
                            section[_sec_idx(nx, ny, x, y)],
                            0,
                            f"carved voxel {(x, y, z)} where section is solid",
                        )

        # Preserve all 6 axis outermost visible voxels and all 3 orthos
        self.assertEqual(_six_axis_extrema(size, out), _six_axis_extrema(size, hull))
        self.assertEqual(_project_orthos(size, out), _project_orthos(size, hull))

        # All carved voids are strictly enclosed (never breach exterior air)
        ext_hull = _exterior_air(size, hull)
        ext_out = _exterior_air(size, out)
        self.assertEqual(ext_out, ext_hull)
        self.assertTrue(carved.isdisjoint(ext_out))

        # 6-connectivity preserved
        hull_comps = _count_components(size, hull)
        out_comps = _count_components(size, out)
        self.assertEqual(metrics["hull_components"], hull_comps)
        self.assertEqual(metrics["output_components"], out_comps)
        if hull_comps <= 1:
            self.assertEqual(out_comps, hull_comps)
            self.assertTrue(metrics["connected"])

        # Metrics consistency
        self.assertEqual(metrics["size"], [nx, ny, nz])
        self.assertEqual(metrics["hull_voxels"], hull.count(b"\x01"))
        self.assertEqual(metrics["output_voxels"], out.count(b"\x01"))
        self.assertEqual(metrics["carved_voxels"], len(carved))
        self.assertEqual(metrics["kept_source"], out == hull)
        self.assertTrue(metrics["preserved_all_6_axes"])
        self.assertTrue(metrics["no_added_voxels"])

    def test_single_air_pixel_and_y_up_orientation(self) -> None:
        size = (5, 6, 5)
        nx, ny, nz = size
        hull = bytes([1] * (nx * ny * nz))
        section = bytearray([1] * (nx * ny))
        # Air at (x=2, y=4) -> row 1, col 2 (upper half; asymmetric in y)
        section[_sec_idx(nx, ny, 2, 4)] = 0

        out, metrics = carve(size, hull, bytes(section))
        self._assert_invariants(size, hull, bytes(section), out, metrics)

        self.assertEqual(metrics["carved_voxels"], 3)
        self.assertEqual(metrics["enclosed_void_voxels"], 3)
        self.assertEqual(metrics["enclosed_void_components"], 1)
        for z in (1, 2, 3):
            self.assertEqual(out[_idx(size, 2, 4, z)], 0)
            self.assertEqual(out[_idx(size, 2, 1, z)], 1)
        self.assertEqual(out[_idx(size, 2, 4, 0)], 1)
        self.assertEqual(out[_idx(size, 2, 4, 4)], 1)

    def test_two_chambers_from_3view_orthos(self) -> None:
        size = (9, 6, 5)
        nx, ny, nz = size
        top = bytearray(nx * nz)
        for z in range(nz):
            for x in range(nx):
                if z in (1, 2, 3) or 1 <= x <= 7:
                    top[z * nx + x] = 1
        front = bytearray(nz * ny)
        for y in range(ny):
            for z in range(nz):
                if y < 5 or 1 <= z <= 3:
                    front[(ny - 1 - y) * nz + z] = 1
        side = bytearray(nx * ny)
        for y in range(ny):
            for x in range(nx):
                if y < 5 or 2 <= x <= 6:
                    side[(ny - 1 - y) * nx + x] = 1

        hull = _hull_from_orthos(size, bytes(top), bytes(front), bytes(side))
        section = bytearray([1] * (nx * ny))
        front_chamber = {(2, 2), (2, 3), (3, 2), (3, 3)}
        rear_chamber = {(5, 1), (5, 2), (6, 2), (6, 3)}
        for x, y in front_chamber | rear_chamber:
            section[_sec_idx(nx, ny, x, y)] = 0

        out, metrics = carve(size, hull, bytes(section))
        self._assert_invariants(size, hull, bytes(section), out, metrics)

        self.assertEqual(metrics["carved_voxels"], 24)
        self.assertEqual(metrics["enclosed_void_voxels"], 24)
        self.assertEqual(metrics["enclosed_void_components"], 2)
        self.assertEqual(metrics["restored_voxels"], 0)
        # Bulkhead at x=4 remains completely solid
        for y in range(ny):
            for z in range(nz):
                i = _idx(size, 4, y, z)
                self.assertEqual(out[i], hull[i])

    def test_non_convex_c_shape_preserves_concavity_wall(self) -> None:
        size = (7, 7, 5)
        nx, ny, nz = size
        top = bytes([1] * (nx * nz))
        front = bytes([1] * (nz * ny))
        side = bytearray([1] * (nx * ny))
        # Deep +X-facing alcove: x in 3..6, y in 2..3 is empty
        for y in (2, 3):
            for x in (3, 4, 5, 6):
                side[_sec_idx(nx, ny, x, y)] = 0

        hull = _hull_from_orthos(size, top, front, bytes(side))
        section = bytes([0] * (nx * ny))

        out, metrics = carve(size, hull, section)
        self._assert_invariants(size, hull, section, out, metrics)

        # (4, 4, 2) is not a 6-axis extremum, but borders exterior air (4, 3, 2)
        self.assertEqual(out[_idx(size, 4, 4, 2)], 1)
        self.assertEqual(out[_idx(size, 4, 1, 2)], 1)
        # Interior of upper arm and spine still carved cleanly
        self.assertEqual(out[_idx(size, 4, 5, 2)], 0)
        self.assertEqual(out[_idx(size, 1, 3, 2)], 0)
        self.assertGreater(metrics["carved_voxels"], 0)

    def test_recessed_plug_restores_minimal_bridge_for_6_connectivity(self) -> None:
        size = (7, 7, 7)
        nx, ny, nz = size
        hull_arr = bytearray([1] * (nx * ny * nz))
        for z in (0, 1, 5, 6):
            hull_arr[_idx(size, 3, 3, z)] = 0
        hull = bytes(hull_arr)

        section = bytearray([1] * (nx * ny))
        for x, y in ((2, 3), (4, 3), (3, 2), (3, 4)):
            section[_sec_idx(nx, ny, x, y)] = 0

        out, metrics = carve(size, hull, bytes(section))
        self._assert_invariants(size, hull, bytes(section), out, metrics)

        self.assertEqual(metrics["candidate_carve_voxels"], 12)
        self.assertEqual(metrics["restored_voxels"], 1)
        self.assertEqual(metrics["carved_voxels"], 11)
        self.assertEqual(metrics["output_components"], 1)
        self.assertTrue(metrics["connected"])
        # Determinism check
        out2, metrics2 = carve(size, hull, bytes(section))
        self.assertEqual(out, out2)
        self.assertEqual(metrics, metrics2)

    def test_multi_hop_bridge_restoration(self) -> None:
        out = bytearray([1, 0, 0, 0, 1])
        carved_mask = bytearray([0, 1, 1, 1, 0])
        restored, comps = _restore_connectivity(5, 1, 1, out, carved_mask)
        self.assertEqual(restored, 3)
        self.assertEqual(comps, 1)
        self.assertEqual(bytes(out), bytes([1, 1, 1, 1, 1]))

    def test_multi_segment_z_ray_keeps_inner_exterior_walls(self) -> None:
        size = (5, 5, 8)
        nx, ny, nz = size
        hull_arr = bytearray(nx * ny * nz)
        for z in range(nz):
            for y in range(ny):
                for x in range(nx):
                    if z <= 2 or z >= 5 or y == 4:
                        hull_arr[_idx(size, x, y, z)] = 1
        hull = bytes(hull_arr)
        section = bytes([0] * (nx * ny))

        out, metrics = carve(size, hull, section)
        self._assert_invariants(size, hull, section, out, metrics)

        self.assertEqual(metrics["carved_voxels"], 18)
        self.assertEqual(metrics["enclosed_void_components"], 2)
        for y in (1, 2, 3):
            for x in (1, 2, 3):
                self.assertEqual(out[_idx(size, x, y, 1)], 0)
                self.assertEqual(out[_idx(size, x, y, 6)], 0)
                self.assertEqual(out[_idx(size, x, y, 2)], 1)
                self.assertEqual(out[_idx(size, x, y, 5)], 1)

    def test_thin_hull_and_solid_section_keep_source(self) -> None:
        size_thin = (5, 5, 2)
        hull_thin = bytes([1] * 50)
        sec_air = bytes([0] * 25)
        out_thin, m_thin = carve(size_thin, hull_thin, sec_air)
        self._assert_invariants(size_thin, hull_thin, sec_air, out_thin, m_thin)
        self.assertEqual(out_thin, hull_thin)
        self.assertTrue(m_thin["kept_source"])
        self.assertEqual(m_thin["carved_voxels"], 0)

        size_box = (5, 5, 5)
        hull_box = bytes([1] * 125)
        sec_solid = bytes([1] * 25)
        out_box, m_box = carve(size_box, hull_box, sec_solid)
        self._assert_invariants(size_box, hull_box, sec_solid, out_box, m_box)
        self.assertEqual(out_box, hull_box)
        self.assertTrue(m_box["kept_source"])
        self.assertEqual(m_box["carved_voxels"], 0)

    def test_disconnected_and_empty_hulls_keep_source(self) -> None:
        size = (8, 5, 5)
        nx, ny, nz = size
        hull_arr = bytearray(nx * ny * nz)
        for z in range(1, 4):
            for y in range(1, 4):
                for x in (0, 1, 2, 5, 6, 7):
                    hull_arr[_idx(size, x, y, z)] = 1
        hull = bytes(hull_arr)
        sec = bytes([0] * (nx * ny))
        out, metrics = carve(size, hull, sec)
        self._assert_invariants(size, hull, sec, out, metrics)
        self.assertEqual(out, hull)
        self.assertTrue(metrics["kept_source"])
        self.assertEqual(metrics["hull_components"], 2)
        self.assertEqual(metrics["output_components"], 2)
        self.assertFalse(metrics["connected"])

        empty_size = (4, 4, 4)
        empty_hull = bytes(64)
        empty_sec = bytes(16)
        out_e, m_e = carve(empty_size, empty_hull, empty_sec)
        self._assert_invariants(empty_size, empty_hull, empty_sec, out_e, m_e)
        self.assertEqual(out_e, empty_hull)
        self.assertEqual(m_e["carved_ratio"], 0.0)
        self.assertTrue(m_e["kept_source"])

    def test_input_validation(self) -> None:
        with self.assertRaises(ValueError):
            carve((0, 3, 3), b"", b"")
        with self.assertRaises(ValueError):
            carve((True, 3, 3), bytes(9), bytes(3))
        with self.assertRaises(ValueError):
            carve((2, 2, 2), bytes(7), bytes(4))
        with self.assertRaises(ValueError):
            carve((2, 2, 2), bytes(8), bytes(3))
        with self.assertRaises(ValueError):
            carve((2, 2, 2), bytes([0, 2, 0, 0, 0, 0, 0, 0]), bytes(4))
        with self.assertRaises(ValueError):
            carve((2, 2, 2), bytes(8), bytes([0, 0, 255, 0]))
        with self.assertRaises(TypeError):
            carve((2, 2, 2), [0] * 8, bytes(4))  # type: ignore[arg-type]
        with self.assertRaises(TypeError):
            carve((2, 2, 2), bytes(8), [0] * 4)  # type: ignore[arg-type]


if __name__ == "__main__":
    unittest.main()
