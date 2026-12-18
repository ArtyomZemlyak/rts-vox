"""Unit tests for assembly_bake, assembly_catalog and mesh_to_studio assemblies."""

import hashlib
import importlib
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import assembly_bake as bake
import assembly_catalog as catalog
import mesh_to_studio as mesh


def cuboid(x0, y0, z0, x1, y1, z1):
    return {(x, y, z) for z in range(z0, z1) for y in range(y0, y1) for x in range(x0, x1)}


def write_dump(root, kind, entries):
    defs, roles = [], bytearray()
    for dims, mm, origin, axes, cells, parent in entries:
        nx, ny, nz = dims
        row = {"size": list(dims), "mm": mm, "origin": list(origin), "axes": list(axes)}
        if parent is not None:
            row["parent"] = parent
        defs.append(row)
        buf = bytearray(nx * ny * nz)
        for x, y, z in cells:
            buf[(z * ny + y) * nx + x] = 1
        roles.extend(buf)
    (root / f"{kind}.json").write_text(json.dumps(defs), encoding="utf-8")
    (root / f"{kind}.roles").write_bytes(roles)


def run_build_pack(tmp, *, mm=200, rotating_at=2, frames=1, assembly=None, studio_meta=None):
    size = (4, 4, 4)
    nx, ny, nz = size
    hull = {p: 2 for p in cuboid(0, 0, 0, 2, 2, 2)}
    hull.update({(2, 0, 0): 3, (2, 1, 0): 5})
    if rotating_at:
        hull.update({(1, 2, 1): 4, (2, 2, 1): 4})
    rig_cells = [hull] if frames == 1 else [hull, {(3, 0, 0): 1}]
    phys = bytearray(nx * ny * nz)
    for group in rig_cells:
        for (x, y, z), code in group.items():
            phys[(z * ny + y) * nx + x] = code
    pack = b"VXP4" + bytes(size) + bytes([frames]) + mm.to_bytes(2, "little")
    tmp.mkdir(parents=True, exist_ok=True)
    glb = tmp / "unit.glb"
    glb.write_bytes(b"glTF-fake")
    out = tmp / "out"

    def fake_load(path, metadata):
        if path != glb:
            raise AssertionError(f"unexpected glb path {path}")
        if studio_meta is not None:
            metadata["studio"] = studio_meta
        return [None] * frames

    def fake_opts(_meta, got_mm, bearing_mm=None, fit_shell=None):
        if got_mm != mm or bearing_mm is not None or fit_shell is not None:
            raise AssertionError("unexpected bake_options arguments")
        return {"rotating_at": rotating_at, "fit": False}

    def fake_bake(groups, got_mm, _thr, _meta, rig_out=None, rotating_at=0, fit=False):
        if len(groups) != frames or got_mm != mm or rig_out is None or fit:
            raise AssertionError("unexpected bake arguments")
        rig_out.extend(rig_cells)
        return size, 2, bytes(phys), pack, [{"cells": sum(map(len, rig_cells))}]

    with (
        patch.object(mesh, "load_glb", side_effect=fake_load) as mock_load,
        patch.object(mesh, "bake_options", side_effect=fake_opts) as mock_opts,
        patch.object(mesh, "bake", side_effect=fake_bake) as mock_bake,
        patch.object(catalog, "__file__", str(tmp / "scripts" / "assembly_catalog.py")),
    ):
        mesh.build_pack(glb, out, mm=mm, assembly=assembly)
    if (mock_load.call_count, mock_opts.call_count, mock_bake.call_count) != (1, 1, 1):
        raise AssertionError("expected each mocked Studio stage to run once")
    return out, pack


class GeometryAndDeterminismTests(unittest.TestCase):
    def test_rig_grids_and_shape_preserve_exact_geometry(self):
        # 5-frame wheeled rig expands axle bounds while preserving exact world cells.
        hull = cuboid(1, 2, 2, 5, 3, 6)
        rig5 = [hull, [(1, 2, 1)], [(4, 2, 1)], [(1, 2, 6)], [(4, 2, 6)]]
        grids5 = bake.rig_grids((6, 4, 8), 200, rig5)
        self.assertEqual(grids5[1].size, (1, 1, 3))
        self.assertEqual(grids5[3].offset, (1, 2, 4))
        for raw, grid in zip(rig5, grids5):
            world = {tuple(v + d for v, d in zip(p, grid.offset)) for p in grid.cells}
            self.assertEqual(world, set(raw))
        dict_rig5 = [{p: 1 for p in group} for group in rig5]
        self.assertEqual(bake.rig_grids((6, 4, 8), 200, dict_rig5), grids5)
        graph5, _ = bake.from_studio((6, 4, 8), 200, rig5, 0, "auto")
        self.assertEqual(len(graph5["grids"]), 5)

        # 13-frame walker preserves 3-link leg parent chain.
        rig13 = [cuboid(0, 3, 0, 3, 4, 3)]
        for x, z in ((0, 0), (2, 0), (0, 2), (2, 2)):
            rig13.extend([[(x, 2, z)], [(x, 1, z)], [(x, 0, z)]])
        _, stats13 = bake.from_studio((4, 4, 4), 200, rig13, 0, "auto")
        self.assertEqual([s["parent"] for s in stats13], [0, 0, 1, 2, 0, 4, 5, 0, 7, 8, 0, 10, 11])

        # shape() matches exact 64-bit word hashing and rejects out-of-range cells.
        g = bake.Grid((2, 1, 1), 200, (0, 0, 0), {(0, 0, 0), (1, 0, 0)})
        acc = (0x9E3779B97F4A7C15 ^ 2 ^ (1 << 8) ^ (1 << 16) ^ (1 << 24) ^ 3) * 0xBF58476D1CE4E5B9
        acc &= 0xFFFFFFFFFFFFFFFF
        self.assertEqual(bake.shape(g), acc ^ (acc >> 31))
        g63 = bake.Grid((65, 1, 1), 200, (0, 0, 0), {(0, 0, 0), (63, 0, 0)})
        g64 = bake.Grid((65, 1, 1), 200, (0, 0, 0), {(0, 0, 0), (64, 0, 0)})
        self.assertNotEqual(bake.shape(g63), bake.shape(g64))
        with self.assertRaises(ValueError):
            bake.shape(bake.Grid((2, 1, 1), 200, (0, 0, 0), {(2, 0, 0)}))

    def test_unordered_and_reversed_inputs_produce_identical_ron(self):
        hull = sorted(cuboid(0, 0, 0, 4, 2, 2))
        pod = [(1, 2, 0), (2, 2, 0)]
        r_fwd = [
            {
                "frame": 0,
                "base": "hull",
                "parts": {"a": [[0, 1, 0, 2, 2, 2]], "b": [[2, 1, 0, 4, 2, 2]]},
                "links": [["hull", "a", 1, 2], ["hull", "b", 1, 2], ["a", "b", 1, 1]],
            },
            {"frame": 1, "base": "pod", "socket": {"pads": 1, "faces": 2}},
        ]
        r_rev = [
            {"frame": 1, "base": "pod", "socket": {"pads": 1, "faces": 2}},
            {
                "frame": 0,
                "base": "hull",
                "parts": {"b": [[2, 1, 0, 4, 2, 2]], "a": [[0, 1, 0, 2, 2, 2]]},
                "links": [["b", "a", 1, 1], ["b", "hull", 1, 2], ["a", "hull", 1, 2]],
            },
        ]
        g1, _ = bake.from_studio((4, 3, 2), 200, [hull, pod], 0, r_fwd)
        g2, _ = bake.from_studio((4, 3, 2), 200, [list(reversed(hull)), list(reversed(pod))], 0, r_rev)
        self.assertEqual(bake.ron(g1), bake.ron(g2))

    def test_pin_geometry_axis_spread_and_radial_meridian(self):
        # Two pads spread along X on a 6x2 interface; every pin bridges distinct members on axis 1.
        g = bake.Grid((6, 2, 1), 200, (0, 0, 0), cuboid(0, 0, 0, 6, 2, 1))
        recipe = [
            {
                "frame": 0,
                "base": "hull",
                "parts": {"lid": [[0, 1, 0, 6, 2, 1]]},
                "links": [["hull", "lid", 2, 1, {"axis": 1}]],
            }
        ]
        graph, stats = bake.compile_graph([g], recipe)
        pins = graph["grids"][0]["pins"]
        self.assertEqual(pins, [((1, 0, 0), 1), ((4, 0, 0), 1)])
        self.assertEqual(sum(stats[0]["counts"].values()), len(g.cells))

        # Meridian catalog recipe compiles on a compact synthetic grid with radial hubs and sockets.
        chassis = cuboid(4, 4, 10, 20, 18, 11) | cuboid(4, 18, 10, 20, 19, 11)
        wheel_cells = cuboid(3, 3, 0, 11, 11, 1)
        grids = [
            bake.Grid((38, 30, 28), 200, (0, 0, 0), chassis),
            bake.Grid((14, 14, 4), 200, (0, 0, 9), wheel_cells),
            bake.Grid((14, 14, 4), 200, (10, 0, 9), wheel_cells),
            bake.Grid((14, 14, 4), 200, (0, 0, 11), wheel_cells),
            bake.Grid((14, 14, 4), 200, (10, 0, 11), wheel_cells),
        ]
        m_graph, _ = bake.compile_graph(grids, catalog.meridian())
        self.assertTrue(m_graph["grids"][0]["release_base"])
        self.assertNotIn("retention", m_graph["grids"][0])
        for wf in m_graph["grids"][1:]:
            self.assertEqual(len(wf["pins"]), 8)
            self.assertEqual(len(wf["sockets"]), 12)
            self.assertNotIn("retention", wf)
            self.assertTrue(all(4 <= q[0] < 10 and 4 <= q[1] < 10 for _, q in wf["sockets"]))

        stock_graph, stock_stats = bake.compile_graph(grids, catalog.catalog()["Meridian"])
        self.assertEqual(stock_graph["grids"][0]["retention"], [("chassis", "crown", 3)])
        self.assertEqual(stock_stats[0]["links"][0]["hold"], 3)
        for wf, side in zip(stock_graph["grids"][1:], ("aft.L", "fore.L", "aft.R", "fore.R")):
            self.assertEqual(wf["retention"], [(f"{side}.hub", f"{side}.rim", 3)])


class SeamAndPartValidationTests(unittest.TestCase):
    def test_broken_seams_and_bad_link_specs_fail(self):
        # Diagonal-only touch does not create a face contact.
        diag = bake.Grid((2, 2, 1), 200, (0, 0, 0), {(0, 0, 0), (1, 1, 0)})
        with self.assertRaises(ValueError):
            bake.compile_graph(
                [diag],
                [{"frame": 0, "base": "a", "parts": {"b": [[1, 1, 0, 2, 2, 1]]}, "links": [["a", "b", 1, 1]]}],
            )
        g = bake.Grid((2, 2, 1), 200, (0, 0, 0), cuboid(0, 0, 0, 2, 2, 1))
        bad_links = [
            [["a", "b", 1, 1], ["b", "a", 1, 1]],
            [["a", "a", 1, 1]],
            [["a", "ghost", 1, 1]],
            [["a", "b", 1, 1, {"axis": 1}]],
            [["a", "b", 1, 3]],
            [["a", "b", 1]],
            [["a", "b", 1, 1, {"bad": 1}]],
            [["a", "b", 1, 1, {"axis": True}]],
            [["a", "b", 4, 1, {"radial": True}]],
            [["a", "b", 2, 1, {"radial": True}]],
        ]
        for links in bad_links:
            with self.subTest(links=links), self.assertRaises(ValueError):
                bake.compile_graph(
                    [g],
                    [{"frame": 0, "base": "a", "parts": {"b": [[1, 0, 0, 2, 2, 1]]}, "links": links}],
                )

    def test_malformed_and_overlapping_parts_fail(self):
        g = bake.Grid((3, 1, 1), 200, (0, 0, 0), cuboid(0, 0, 0, 3, 1, 1))
        cases = [
            {"p1": [[0, 0, 0, 2, 1, 1]], "p2": [[1, 0, 0, 3, 1, 1]]},
            {"p1": [[0, 0, 0, 2, 1, 1], [1, 0, 0, 3, 1, 1]]},
            {"p1": [[0, 0, 0, 3, 1, 1]]},
            {"p1": [[2, 0, 0, 1, 1, 1]]},
            {"p1": [[0, 0, 0, 4, 1, 1]]},
            {"p1": [[0, 0, 0, 1, 1]]},
            {"p1": [[False, 0, 0, 1, 1, 1]]},
            {"p1": []},
        ]
        for parts in cases:
            with self.subTest(parts=parts), self.assertRaises(ValueError):
                bake.compile_graph([g], [{"frame": 0, "base": "base", "parts": parts}])
        # Empty part (box contains no occupied cells) and overlapping frames in rig_grids.
        sparse = bake.Grid((2, 1, 1), 200, (0, 0, 0), {(0, 0, 0)})
        with self.assertRaises(ValueError):
            bake.compile_graph([sparse], [{"frame": 0, "base": "b", "parts": {"e": [[1, 0, 0, 2, 1, 1]]}}])
        with self.assertRaises(ValueError):
            bake.rig_grids((2, 1, 1), 200, [[(0, 0, 0)], [(0, 0, 0)]])

    def test_disconnected_and_release_base_rules(self):
        g = bake.Grid((3, 1, 1), 200, (0, 0, 0), cuboid(0, 0, 0, 3, 1, 1))
        # Unlinked part, split base, and disconnected island in grid.
        with self.assertRaises(ValueError):
            bake.compile_graph([g], [{"frame": 0, "base": "b", "parts": {"p": [[2, 0, 0, 3, 1, 1]]}}])
        with self.assertRaises(ValueError):
            bake.compile_graph(
                [g],
                [{"frame": 0, "base": "b", "parts": {"mid": [[1, 0, 0, 2, 1, 1]]}, "links": [["b", "mid", 1, 1]]}],
            )
        gap = bake.Grid((3, 1, 1), 200, (0, 0, 0), {(0, 0, 0), (2, 0, 0)})
        with self.assertRaises(ValueError):
            bake.compile_graph([gap], [{"frame": 0, "base": "b"}])
        # release_base forbidden on unpartitioned root or child frame.
        with self.assertRaises(ValueError):
            bake.compile_graph([g], [{"frame": 0, "base": "b", "release_base": True}])
        c = bake.Grid((2, 1, 1), 200, (0, 1, 0), cuboid(0, 0, 0, 2, 1, 1), parent=0)
        with self.assertRaises(ValueError):
            bake.compile_graph(
                [g, c],
                [
                    {"frame": 0, "base": "h"},
                    {
                        "frame": 1,
                        "base": "arm",
                        "parts": {"tip": [[1, 0, 0, 2, 1, 1]]},
                        "links": [["arm", "tip", 1, 1]],
                        "socket": {"pads": 1, "faces": 1},
                        "release_base": True,
                    },
                ],
            )
        # automatic() errors: missing bearing, rigid body without recipe, detached child.
        with self.assertRaises(ValueError):
            bake.from_studio((1, 3, 1), 200, [[(0, 0, 0), (0, 2, 0)]], 2, "auto")
        with self.assertRaises(ValueError):
            bake.from_studio((1, 1, 1), 200, [[(0, 0, 0)]], 0, "auto")
        with self.assertRaises(ValueError):
            bake.from_studio((3, 1, 1), 200, [[(0, 0, 0)], [(2, 0, 0)]], 0, "auto")

    def test_physical_names_and_catalog_recipes(self):
        g0 = bake.Grid((2, 1, 1), 200, (0, 0, 0), {(0, 0, 0), (1, 0, 0)})
        g1 = bake.Grid((1, 1, 1), 200, (0, 1, 0), {(0, 0, 0)}, parent=0)
        bake.compile_graph([g0], [{"frame": 0, "base": "a" * 64}])
        for bad in ("", "a" * 65, "a b", "hull\n", "a/b", "a:b", "korpus\u044b"):
            with self.subTest(name=bad), self.assertRaises(ValueError):
                bake.compile_graph([g0], [{"frame": 0, "base": bad}])
        # Duplicate member within a frame and across frames.
        with self.assertRaises(ValueError):
            bake.compile_graph(
                [g0],
                [{"frame": 0, "base": "dup", "parts": {"dup": [[1, 0, 0, 2, 1, 1]]}}],
            )
        with self.assertRaises(ValueError):
            bake.compile_graph(
                [g0, g1],
                [{"frame": 0, "base": "dup"}, {"frame": 1, "base": "dup", "socket": {"pads": 1, "faces": 1}}],
            )
        # All catalog designs use valid unique physical names.
        all_designs = catalog.catalog()
        self.assertEqual(len(all_designs), 31)
        for kind, recipe in all_designs.items():
            seen = set()
            for entry in recipe:
                for name in [entry["base"], *entry["parts"]]:
                    self.assertRegex(name, r"^[a-zA-Z0-9._-]{1,64}$", kind)
                    self.assertNotIn(name, seen, kind)
                    seen.add(name)


class SocketParentAndLimitsTests(unittest.TestCase):
    def test_child_socket_coordinates_and_errors(self):
        g0 = bake.Grid((3, 1, 1), 200, (0, 0, 0), cuboid(0, 0, 0, 3, 1, 1), 0)
        g1 = bake.Grid((2, 1, 1), 200, (1, 1, 0), cuboid(0, 0, 0, 2, 1, 1), 0)
        g2 = bake.Grid((2, 1, 1), 200, (2, 2, 0), cuboid(0, 0, 0, 2, 1, 1), 1)
        recipe = [
            {"frame": 0, "base": "hull"},
            {
                "frame": 1,
                "base": "arm",
                "parts": {"cuff": [[1, 0, 0, 2, 1, 1]]},
                "links": [["arm", "cuff", 1, 1]],
                "socket": {"pads": 1, "faces": 1, "member": "cuff"},
            },
            {"frame": 2, "base": "hand", "socket": {"pads": 1, "faces": 1}},
        ]
        graph, _ = bake.compile_graph([g0, g1, g2], recipe)
        self.assertEqual(graph["grids"][1]["sockets"], [((2, 0, 0), (1, 0, 0))])
        self.assertEqual(graph["grids"][2]["sockets"], [((1, 0, 0), (0, 0, 0))])
        # Socket and parent validation errors.
        for bad_spec in (
            {"pads": 1, "faces": 1, "member": "missing"},
            {"pads": 1, "faces": 1, "extra": 0},
            {"pads": 1},
            None,
        ):
            with self.subTest(socket=bad_spec), self.assertRaises(ValueError):
                bake.compile_graph([g0, g1], [{"frame": 0, "base": "h"}, {"frame": 1, "base": "a", "socket": bad_spec}])
        with self.assertRaises(ValueError):
            bake.compile_graph([g0], [{"frame": 0, "base": "h", "socket": {"pads": 1, "faces": 1}}])
        with self.assertRaises(ValueError):
            bake.compile_graph([g0, g1, g2], [{"frame": 0, "base": "h"}, {"frame": 2, "base": "d", "socket": {"pads": 1, "faces": 1}}])
        mismatch = bake.Grid((1, 1, 1), 100, (0, 1, 0), {(0, 0, 0)}, 0)
        with self.assertRaises(ValueError):
            bake.compile_graph([g0, mismatch], [{"frame": 0, "base": "h"}, {"frame": 1, "base": "a", "socket": {"pads": 1, "faces": 1}}])

    def test_native_dump_stock_exception_and_errors(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            # Registered stock dump at historical 100 mm pitch compiles cleanly.
            write_dump(
                root,
                "stock",
                [
                    ((2, 1, 1), 100, (0, 0, 0), (0, 1, 2), {(0, 0, 0), (1, 0, 0)}, None),
                    ((1, 1, 1), 100, (0, 1, 0), (0, 1, 2), {(0, 0, 0)}, 0),
                ],
            )
            grids = bake.native(root, "stock", [0, 1])
            graph, _ = bake.compile_graph(
                grids,
                [{"frame": 0, "base": "h"}, {"frame": 1, "base": "c", "socket": {"pads": 1, "faces": 1}}],
            )
            self.assertEqual([f["mm"] for f in graph["grids"]], [100, 100])
            self.assertIsNone(bake.native(root, "stock", [0])[1])
            # Floating world origins with integer relative delta and skipped angled segments stay valid.
            write_dump(
                root,
                "float_and_skip",
                [
                    ((2, 1, 1), 100, (-19.5, 0.0, -14.5), (0, 1, 2), {(0, 0, 0), (1, 0, 0)}, None),
                    ((1, 1, 1), 100, (-19.5, 1.0, -14.5), (0, 1, 2), {(0, 0, 0)}, 0),
                    ((1, 1, 1), 100, (-18.25, 2.5, -14.0), (1, 0, 2), {(0, 0, 0)}, 0),
                ],
            )
            fgrids = bake.native(root, "float_and_skip", [0, 1])
            self.assertEqual([fgrids[0].offset, fgrids[1].offset], [(0, 0, 0), (0, 1, 0)])
            self.assertIsNone(fgrids[2])
            # Fractional origin, mismatched axes, bad child parent, truncated and trailing roles.
            bad_dumps = [
                ("frac", [((1, 1, 1), 100, (0, 0, 0), (0, 1, 2), {(0, 0, 0)}, None), ((1, 1, 1), 100, (0.5, 1, 0), (0, 1, 2), {(0, 0, 0)}, 0)]),
                ("axes", [((1, 1, 1), 100, (0, 0, 0), (0, 1, 2), {(0, 0, 0)}, None), ((1, 1, 1), 100, (0, 1, 0), (1, 0, 2), {(0, 0, 0)}, 0)]),
                ("par", [((1, 1, 1), 100, (0, 0, 0), (0, 1, 2), {(0, 0, 0)}, None), ((1, 1, 1), 100, (0, 1, 0), (0, 1, 2), {(0, 0, 0)}, 1)]),
            ]
            for name, rows in bad_dumps:
                write_dump(root, name, rows)
                with self.subTest(name=name), self.assertRaises(ValueError):
                    bake.native(root, name, [0, 1])
            (root / "stock.roles").write_bytes(b"\x01\x01")
            with self.assertRaises(ValueError):
                bake.native(root, "stock", [0, 1])
            (root / "stock.roles").write_bytes(b"\x01\x01\x01\x00")
            with self.assertRaises(ValueError):
                bake.native(root, "stock", [0, 1])

    def test_allocations_pitch_min_and_unsigned_sizes(self):
        # 200 mm min, extents, rig shape, and missing moving frame in rig_grids / from_studio.
        for args in (
            ((2, 2, 2), 100, [[(0, 0, 0)]]),
            ((129, 1, 1), 200, [[(0, 0, 0)]]),
            ((128, 128, 17), 200, [[(0, 0, 0)]]),
            ((2, 2), 200, [[(0, 0, 0)]]),
            ((2, 2, 2), 200, [[(0, 0, 0)]] * 3),
        ):
            with self.subTest(args=args), self.assertRaises(ValueError):
                bake.rig_grids(*args)
        with self.assertRaises(ValueError):
            bake.from_studio((2, 1, 1), 200, [[(0, 0, 0)], [(1, 0, 0)]], 0, [{"frame": 0, "base": "h"}])

        # Unsigned bounds in compile_graph: size, mm, frame, pieces, boxes, sockets, pins.
        for bad_grid in (
            bake.Grid((0, 1, 1), 200, (0, 0, 0), {(0, 0, 0)}),
            bake.Grid((256, 1, 1), 200, (0, 0, 0), {(0, 0, 0)}),
            bake.Grid((True, 1, 1), 200, (0, 0, 0), {(0, 0, 0)}),
            bake.Grid((1, 1, 1), 0, (0, 0, 0), {(0, 0, 0)}),
            bake.Grid((1, 1, 1), 65536, (0, 0, 0), {(0, 0, 0)}),
        ):
            with self.subTest(grid=bad_grid), self.assertRaises(ValueError):
                bake.compile_graph([bad_grid], [{"frame": 0, "base": "h"}])
        unit = bake.Grid((1, 1, 1), 200, (0, 0, 0), {(0, 0, 0)})
        with self.assertRaises(ValueError):
            bake.compile_graph([unit], [{"frame": False, "base": "h"}])
        with self.assertRaises(ValueError):
            bake.compile_graph([unit] * 65, [{"frame": i, "base": f"f{i}"} for i in range(65)])
        with self.assertRaises(ValueError):
            bake.compile_graph(
                [bake.Grid((16, 16, 1), 200, (0, 0, 0), cuboid(0, 0, 0, 16, 16, 1))],
                [{"frame": 0, "base": "b", "parts": {f"p{i}": [[i % 16, i // 16, 0, i % 16 + 1, i // 16 + 1, 1]] for i in range(255)}}],
            )
        with self.assertRaises(ValueError):
            bake.compile_graph([unit], [{"frame": 0, "base": "b", "parts": {"p": [[0, 0, 0, 1, 1, 1]] * 129}}])
        sheet0 = bake.Grid((17, 17, 1), 200, (0, 0, 0), cuboid(0, 0, 0, 17, 17, 1))
        sheet1 = bake.Grid((17, 17, 1), 200, (0, 0, 1), cuboid(0, 0, 0, 17, 17, 1))
        with self.assertRaises(ValueError):
            bake.compile_graph([sheet0, sheet1], [{"frame": 0, "base": "h"}, {"frame": 1, "base": "c", "socket": {"pads": 16, "faces": 17}}])
        wide = bake.Grid((160, 32, 2), 200, (0, 0, 0), cuboid(0, 0, 0, 160, 32, 2))
        with self.assertRaises(ValueError):
            bake.compile_graph(
                [wide],
                [
                    {
                        "frame": 0,
                        "base": "h",
                        "parts": {f"p{k}": [[k * 32, 0, 1, (k + 1) * 32, 32, 2]] for k in range(5)},
                        "links": [["h", f"p{k}", 16, 64] for k in range(5)],
                    }
                ],
            )

    def test_mesh_to_studio_assembly_modes_and_registration(self):
        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td).resolve()
            # 200 mm rotating unit defaults to auto assembly and records matching hash.
            out, pack = run_build_pack(tmp / "auto", mm=200, rotating_at=2)
            report = json.loads((out / "binding.json").read_text(encoding="utf-8"))
            self.assertEqual(report["assembly_source"], "auto")
            self.assertIn("assembly:Some((grids:[", (out / "scene.ron").read_text(encoding="utf-8"))
            self.assertEqual(report["pack_hash"], hashlib.sha256(pack).hexdigest())

            # Stock registration overrides auto when hash matches.
            custom = [{"frame": 0, "base": "hull", "parts": {"turret": [[0, 2, 0, 4, 4, 4]]}, "links": [["hull", "turret", 1, 1]], "release_base": True}]
            with patch.object(catalog, "registration", autospec=True, return_value=custom) as mock_reg:
                out_reg, pack_reg = run_build_pack(tmp / "reg", mm=200, rotating_at=2)
            mock_reg.assert_called_once_with(hashlib.sha256(pack_reg).hexdigest())
            self.assertIn('"turret"', (out_reg / "scene.ron").read_text(encoding="utf-8"))

            # legacy disables metadata assembly; 100 mm skips auto but rejects explicit auto.
            out_leg, _ = run_build_pack(tmp / "leg", mm=200, assembly="legacy", studio_meta={"assembly": "auto"})
            self.assertNotIn("assembly", json.loads((out_leg / "binding.json").read_text(encoding="utf-8")))
            out_100, _ = run_build_pack(tmp / "p100", mm=100, rotating_at=2)
            self.assertNotIn("assembly", json.loads((out_100 / "binding.json").read_text(encoding="utf-8")))
            with self.assertRaises(ValueError):
                run_build_pack(tmp / "p100_auto", mm=100, rotating_at=2, assembly="auto")
            null_recipe = tmp / "null.json"
            null_recipe.write_text("null", encoding="utf-8")
            with self.assertRaises(ValueError):
                run_build_pack(tmp / "null_run", mm=200, assembly=str(null_recipe))

            # registration() matches by exact pack_sha256 hash only.
            bind = tmp / "reg_root" / "data" / "asset-studio" / "fleet" / "meridian" / "binding.json"
            bind.parent.mkdir(parents=True, exist_ok=True)
            bind.write_text(json.dumps({"pack_sha256": "abc123"}), encoding="utf-8")
            with patch.object(catalog, "__file__", str(tmp / "reg_root" / "scripts" / "assembly_catalog.py")):
                self.assertEqual(catalog.registration("abc123"), catalog.catalog()["Meridian"])
                self.assertIsNone(catalog.registration("meridian"))


class CounterexampleTests(unittest.TestCase):
    """Regression tests for assembly contract edge cases."""

    def test_overlapping_child_and_parent_cells_rejected(self):
        parent = bake.Grid((2, 1, 1), 200, (0, 0, 0), {(0, 0, 0), (1, 0, 0)}, 0)
        child = bake.Grid((1, 1, 1), 200, (0, 0, 0), {(0, 0, 0)}, 0)
        with self.assertRaises(ValueError):
            bake.compile_graph(
                [parent, child],
                [{"frame": 0, "base": "h"}, {"frame": 1, "base": "c", "socket": {"pads": 1, "faces": 1}}],
            )
        sib_a = bake.Grid((1, 1, 1), 200, (0, 1, 0), {(0, 0, 0)}, 0)
        sib_b = bake.Grid((1, 1, 1), 200, (0, 1, 0), {(0, 0, 0)}, 0)
        with self.assertRaises(ValueError):
            bake.compile_graph(
                [parent, sib_a, sib_b],
                [
                    {"frame": 0, "base": "h"},
                    {"frame": 1, "base": "c1", "socket": {"pads": 1, "faces": 1}},
                    {"frame": 2, "base": "c2", "socket": {"pads": 1, "faces": 1}},
                ],
            )

    def test_non_int_mm_rejected(self):
        for bad_mm in (True, 200.5):
            with self.subTest(mm=bad_mm), self.assertRaises(ValueError):
                bake.compile_graph([bake.Grid((1, 1, 1), bad_mm, (0, 0, 0), {(0, 0, 0)})], [{"frame": 0, "base": "h"}])
        for bad_mm in (True, 200.5, 65536):
            with self.subTest(rig_mm=bad_mm), self.assertRaises(ValueError):
                bake.rig_grids((1, 1, 1), bad_mm, [[(0, 0, 0)]])
        with tempfile.TemporaryDirectory() as td:
            for name, bad_mm in (("boolmm", True), ("floatmm", 100.5)):
                write_dump(Path(td), name, [((1, 1, 1), bad_mm, (0, 0, 0), (0, 1, 2), {(0, 0, 0)}, None)])
                with self.subTest(native_mm=bad_mm), self.assertRaises(ValueError):
                    bake.native(Path(td), name, [0])

    def test_root_nonzero_parent_and_non_int_child_parent_rejected(self):
        for bad_root_parent in (1, False):
            with self.subTest(root_parent=bad_root_parent), self.assertRaises(ValueError):
                bake.compile_graph(
                    [bake.Grid((1, 1, 1), 200, (0, 0, 0), {(0, 0, 0)}, parent=bad_root_parent)],
                    [{"frame": 0, "base": "h"}],
                )
        root = bake.Grid((1, 1, 1), 200, (0, 0, 0), {(0, 0, 0)}, 0)
        child = bake.Grid((1, 1, 1), 200, (1, 0, 0), {(0, 0, 0)}, parent=False)
        with self.assertRaises(ValueError):
            bake.compile_graph([root, child], [{"frame": 0, "base": "h"}, {"frame": 1, "base": "c", "socket": {"pads": 1, "faces": 1}}])
        with tempfile.TemporaryDirectory() as td:
            write_dump(Path(td), "rootp", [((1, 1, 1), 100, (0, 0, 0), (0, 1, 2), {(0, 0, 0)}, 2)])
            with self.assertRaises(ValueError):
                bake.native(Path(td), "rootp", [0])
            write_dump(
                Path(td),
                "boolp",
                [
                    ((1, 1, 1), 100, (0, 0, 0), (0, 1, 2), {(0, 0, 0)}, None),
                    ((1, 1, 1), 100, (1, 0, 0), (0, 1, 2), {(0, 0, 0)}, False),
                ],
            )
            with self.assertRaises(ValueError):
                bake.native(Path(td), "boolp", [0, 1])

    def test_ragged_or_float_offset_and_origin_rejected(self):
        root = bake.Grid((1, 1, 1), 200, (0, 0, 0), {(0, 0, 0)}, 0)
        for bad_offset in ((1, 0), (1, 0, 0, 9), (1.0, 0.0, 0.0), (True, 0, 0)):
            child = bake.Grid((1, 1, 1), 200, bad_offset, {(0, 0, 0)}, 0)
            with self.subTest(offset=bad_offset), self.assertRaises(ValueError):
                bake.compile_graph([root, child], [{"frame": 0, "base": "h"}, {"frame": 1, "base": "c", "socket": {"pads": 1, "faces": 1}}])
        with tempfile.TemporaryDirectory() as td:
            for name, origin in (
                ("orig2", (0, 0)),
                ("orig4", (0, 0, 0, 0)),
                ("orig_bool", (False, 0, 0)),
                ("orig_inf", (float("inf"), 0, 0)),
                ("orig_nan", (float("nan"), 0, 0)),
            ):
                write_dump(Path(td), name, [((1, 1, 1), 100, origin, (0, 1, 2), {(0, 0, 0)}, None)])
                with self.subTest(origin=name), self.assertRaises(ValueError):
                    bake.native(Path(td), name, [0])

    def test_ragged_grid_cell_and_non_int_rig_coord_raise_value_error(self):
        for bad_cells in ({(0, 0)}, {(0, 0, 0, 0)}, {(0, True, 0)}, {(0, "bad", 0)}):
            with self.subTest(cells=bad_cells), self.assertRaises(ValueError):
                bake.compile_graph([bake.Grid((2, 2, 2), 200, (0, 0, 0), bad_cells)], [{"frame": 0, "base": "h"}])
        for bad_rig in ([[(0, "bad", 0)]], [[(0, 0)]], [[(0, True, 0)]]):
            with self.subTest(rig=bad_rig), self.assertRaises(ValueError):
                bake.rig_grids((2, 2, 2), 200, bad_rig)

    def test_frame_index_u8_overflow_rejected(self):
        root = bake.Grid((1, 1, 1), 200, (0, 0, 0), {(0, 0, 0)}, 0)
        child = bake.Grid((1, 1, 1), 200, (1, 0, 0), {(0, 0, 0)}, 0)
        grids = [root, *([None] * 255), child]
        with self.assertRaises(ValueError):
            bake.compile_graph(
                grids,
                [{"frame": 0, "base": "h"}, {"frame": 256, "base": "c", "socket": {"pads": 1, "faces": 1}}],
            )
        grids255 = [root, *([None] * 254), child]
        graph, _ = bake.compile_graph(
            grids255,
            [{"frame": 0, "base": "h"}, {"frame": 255, "base": "c", "socket": {"pads": 1, "faces": 1}}],
        )
        self.assertEqual([g["frame"] for g in graph["grids"]], [0, 255])

    def test_registration_none_never_matches_binding_without_pack_sha256(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            bind = root / "data" / "asset-studio" / "fleet" / "meridian" / "binding.json"
            bind.parent.mkdir(parents=True, exist_ok=True)
            bind.write_text(json.dumps({"pack_hash": "deadbeef"}), encoding="utf-8")
            with patch.object(catalog, "__file__", str(root / "scripts" / "assembly_catalog.py")):
                self.assertIsNone(catalog.registration(None))
                self.assertIsNone(catalog.registration(""))
            bind.write_text(json.dumps({"pack_sha256": ""}), encoding="utf-8")
            with patch.object(catalog, "__file__", str(root / "scripts" / "assembly_catalog.py")):
                self.assertIsNone(catalog.registration(""))


class RetentionAndStockPolicyTests(unittest.TestCase):
    def test_retention_hold_validation_and_emission(self):
        g = bake.Grid((4, 2, 2), 200, (0, 0, 0), cuboid(0, 0, 0, 4, 2, 2))
        base_recipe = [
            {
                "frame": 0,
                "base": "hull",
                "parts": {"a": [[0, 1, 0, 2, 2, 2]], "b": [[2, 1, 0, 4, 2, 2]]},
                "links": [["hull", "a", 1, 4], ["hull", "b", 1, 4]],
            }
        ]
        hold1_recipe = [
            {
                "frame": 0,
                "base": "hull",
                "parts": {"a": [[0, 1, 0, 2, 2, 2]], "b": [[2, 1, 0, 4, 2, 2]]},
                "links": [["hull", "a", 1, 4, {"hold": 1}], ["hull", "b", 1, 4, {"hold": 1}]],
            }
        ]
        g_default, s_default = bake.compile_graph([g], base_recipe)
        g_hold1, s_hold1 = bake.compile_graph([g], hold1_recipe)
        self.assertEqual(bake.ron(g_default), bake.ron(g_hold1))
        self.assertNotIn("retention", g_default["grids"][0])
        self.assertTrue(all("hold" not in ln for ln in s_default[0]["links"]))
        self.assertTrue(all("hold" not in ln for ln in s_hold1[0]["links"]))

        r_fwd = [
            {
                "frame": 0,
                "base": "hull",
                "parts": {"a": [[0, 1, 0, 2, 2, 2]], "b": [[2, 1, 0, 4, 2, 2]]},
                "links": [
                    ["hull", "a", 1, 4, {"hold": 2}],
                    ["hull", "b", 1, 4, {"hold": 3}],
                ],
            }
        ]
        r_rev = [
            {
                "frame": 0,
                "base": "hull",
                "parts": {"b": [[2, 1, 0, 4, 2, 2]], "a": [[0, 1, 0, 2, 2, 2]]},
                "links": [
                    ["hull", "b", 1, 4, {"hold": 3}],
                    ["hull", "a", 1, 4, {"hold": 2}],
                ],
            }
        ]
        g1, s1 = bake.compile_graph([g], r_fwd)
        g2, _ = bake.compile_graph([g], r_rev)
        self.assertEqual(bake.ron(g1), bake.ron(g2))
        self.assertEqual(g1["grids"][0]["retention"], [("hull", "a", 2), ("hull", "b", 3)])
        self.assertIn('retention:[("hull","a",2),("hull","b",3)]', bake.ron(g1))
        self.assertEqual({ln["b"]: ln.get("hold") for ln in s1[0]["links"]}, {"a": 2, "b": 3})

        for bad_hold in (0, -1, True, False, None, 1.5, 2.0, "2", 5):
            with self.subTest(hold=bad_hold), self.assertRaises(ValueError):
                bake.compile_graph(
                    [g],
                    [
                        {
                            "frame": 0,
                            "base": "hull",
                            "parts": {"a": [[0, 1, 0, 2, 2, 2]], "b": [[2, 1, 0, 4, 2, 2]]},
                            "links": [
                                ["hull", "a", 1, 4, {"hold": bad_hold}],
                                ["hull", "b", 1, 4],
                            ],
                        }
                    ],
                )

    def test_retention_limits_and_child_stud_overlap(self):
        # 64 unique retention rules per grid pass; 65 fail.
        for count, should_pass in ((64, True), (65, False)):
            grid = bake.Grid((count, 2, 2), 200, (0, 0, 0), cuboid(0, 0, 0, count, 2, 2))
            recipe = [
                {
                    "frame": 0,
                    "base": "hull",
                    "parts": {f"p{k}": [[k, 1, 0, k + 1, 2, 2]] for k in range(count)},
                    "links": [["hull", f"p{k}", 1, 2, {"axis": 1, "hold": 2}] for k in range(count)],
                }
            ]
            if should_pass:
                graph, _ = bake.compile_graph([grid], recipe)
                self.assertEqual(len(graph["grids"][0]["retention"]), 64)
            else:
                with self.assertRaises(ValueError):
                    bake.compile_graph([grid], recipe)

        # Two thresholded seams sharing the same child-side stud must fail.
        thin = bake.Grid((3, 2, 1), 200, (0, 0, 0), cuboid(0, 0, 0, 3, 2, 1))
        overlap_recipe = [
            {
                "frame": 0,
                "base": "L.wall",
                "parts": {"roof": [[1, 0, 0, 2, 2, 1]], "R.wall": [[2, 0, 0, 3, 2, 1]]},
                "links": [
                    ["L.wall", "roof", 1, 2, {"axis": 0, "hold": 2}],
                    ["R.wall", "roof", 1, 2, {"axis": 0, "hold": 2}],
                ],
            }
        ]
        with self.assertRaises(ValueError):
            bake.compile_graph([thin], overlap_recipe)

        # Single thresholded seam plus unthresholded seam on the same child passes.
        one_threshold = [
            {
                "frame": 0,
                "base": "L.wall",
                "parts": {"roof": [[1, 0, 0, 2, 2, 1]], "R.wall": [[2, 0, 0, 3, 2, 1]]},
                "links": [
                    ["L.wall", "roof", 1, 2, {"axis": 0, "hold": 2}],
                    ["R.wall", "roof", 1, 2, {"axis": 0, "hold": 1}],
                ],
            }
        ]
        g_one, _ = bake.compile_graph([thin], one_threshold)
        self.assertEqual(g_one["grids"][0]["retention"], [("L.wall", "roof", 2)])

        # Two-wall roof with disjoint child studs has independent retention rules.
        thick = bake.Grid((4, 4, 1), 200, (0, 0, 0), cuboid(0, 0, 0, 4, 4, 1))
        two_wall = [
            {
                "frame": 0,
                "base": "L.wall",
                "parts": {"roof": [[1, 0, 0, 3, 4, 1]], "R.wall": [[3, 0, 0, 4, 4, 1]]},
                "links": [
                    ["L.wall", "roof", 1, 4, {"axis": 0, "hold": 2}],
                    ["R.wall", "roof", 1, 4, {"axis": 0, "hold": 2}],
                ],
            }
        ]
        g_two, _ = bake.compile_graph([thick], two_wall)
        self.assertEqual(
            g_two["grids"][0]["retention"],
            [("L.wall", "roof", 2), ("R.wall", "roof", 2)],
        )

    def test_stock_catalog_holds_contacts_and_package_import(self):
        all_designs = catalog.catalog()
        self.assertEqual(len(all_designs), 31)

        # Package import path works alongside direct scripts/ import.
        repo_root = str(Path(__file__).resolve().parents[1])
        added = repo_root not in sys.path
        if added:
            sys.path.insert(0, repo_root)
        try:
            pkg_catalog = importlib.import_module("scripts.assembly_catalog")
            pkg_designs = pkg_catalog.catalog()
        finally:
            if added:
                sys.path.remove(repo_root)
        self.assertEqual(len(pkg_designs), 31)
        self.assertEqual(set(pkg_designs), set(all_designs))

        # Calibrated holds apply across all 31 stock designs while preserving overrides.
        for kind, recipe in all_designs.items():
            for entry in recipe:
                for link in entry.get("links", []):
                    pins = link[2] * link[3]
                    opts = link[4] if len(link) == 5 else {}
                    if pins > 3:
                        hold = opts.get("hold")
                        self.assertIs(type(hold), int, f"{kind}:{link[:2]}")
                        self.assertGreaterEqual(hold, 2, f"{kind}:{link[:2]}")
                        self.assertLessEqual(hold, pins, f"{kind}:{link[:2]}")
                    else:
                        self.assertNotIn("hold", opts, f"{kind}:{link[:2]}")

        # Authored holds (including explicit opt-out hold=1) are preserved by policy.
        overridden = catalog._apply_stock_holds(
            {
                "Custom": [
                    {
                        "frame": 0,
                        "base": "hull",
                        "parts": {"crown": [[0, 1, 0, 4, 2, 2]], "fin": [[0, 1, 2, 4, 2, 3]]},
                        "links": [
                            ["hull", "crown", 2, 4, {"axis": 1, "hold": 5}],
                            ["hull", "fin", 1, 4, {"hold": 1}],
                        ],
                    }
                ]
            }
        )
        self.assertEqual(overridden["Custom"][0]["links"][0][4]["hold"], 5)
        self.assertEqual(overridden["Custom"][0]["links"][1][4]["hold"], 1)

        # Stock contact geometry updates and key calibrated holds.
        meridian_frames = all_designs["Meridian"]
        self.assertEqual(meridian_frames[0]["links"][0][4]["hold"], 3)
        for wf, side in zip(meridian_frames[1:], ("aft.L", "fore.L", "aft.R", "fore.R")):
            self.assertEqual(wf["socket"], {"pads": 2, "faces": 6, "member": f"{side}.hub"})
            self.assertEqual(wf["links"][0][:2], [f"{side}.hub", f"{side}.rim"])
            self.assertEqual(wf["links"][0][4]["hold"], 3)

        iris_frames = all_designs["Iris"]
        self.assertEqual(iris_frames[0]["links"][0][4]["hold"], 3)
        for leg in iris_frames[1:]:
            self.assertEqual(leg["socket"], {"pads": 2, "faces": 8})

        fumarole_frames = all_designs["Fumarole"]
        self.assertEqual(fumarole_frames[1]["socket"], {"pads": 4, "faces": 5})
        bogie_links = [
            ln
            for fr in fumarole_frames
            for ln in fr["links"]
            if ln[1].endswith(".bogie")
        ]
        self.assertEqual(len(bogie_links), 4)
        for ln in bogie_links:
            self.assertEqual((ln[2], ln[3], ln[4]["hold"]), (2, 5, 4))

        tank_links = {ln[1]: ln for ln in all_designs["Tank"][0]["links"]}
        self.assertEqual(tank_links["crown"][4]["hold"], 12)
        self.assertEqual(tank_links["L.bogie"][4]["hold"], 5)
        self.assertEqual(tank_links["L.tread"][4]["hold"], 4)

        for i in range(1, 5):
            roof_links = [
                ln for ln in all_designs[f"KilFactoryT{i}"][0]["links"] if ln[1] == "roof"
            ]
            self.assertEqual([(ln[0], ln[2] * ln[3], ln[4]["hold"]) for ln in roof_links], [
                ("L.wall", 20, 8),
                ("R.wall", 20, 8),
            ])


if __name__ == "__main__":
    unittest.main()
