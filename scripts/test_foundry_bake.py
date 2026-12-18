"""Unit tests for foundry.bake.compile_model with real Foundry models and GLB export."""

import json
from pathlib import Path
import struct
import sys
import unittest
from unittest.mock import patch

SCRIPTS_DIR = str(Path(__file__).resolve().parent)
if SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, SCRIPTS_DIR)

from foundry import source
from foundry.bake import VXM_QUANT, _format_attach, _format_leg, compile_model
from foundry.form import Model
from meridian import ALLOY, GRAPHITE, OPTIC, PLATE, RUBBER, STEEL
from mesh_to_studio import cell_id


def parse_vxm1(blob):
    """Parse a complete VXM1 binary stream and return header + decoded frames."""
    if blob[:4] != b"VXM1":
        raise AssertionError(f"bad VXM1 magic: {blob[:4]!r}")
    mm, split, frame_count = struct.unpack_from("<HBB", blob, 4)
    offset = 8
    frames = []

    for _ in range(frame_count):
        nx, ny, nz = struct.unpack_from("<3B", blob, offset)
        offset += 3
        (cell_count,) = struct.unpack_from("<H", blob, offset)
        offset += 2
        cells = []
        for _ in range(cell_count):
            cid, code = struct.unpack_from("<IB", blob, offset)
            offset += 5
            cells.append((cid, code))
        (piece_count,) = struct.unpack_from("<I", blob, offset)
        offset += 4
        pieces = []
        for _ in range(piece_count):
            (mat_hdr,) = struct.unpack_from("<B", blob, offset)
            offset += 1
            if (mat_hdr >> 4) >= 13:
                (patch_idx,) = struct.unpack_from("<B", blob, offset)
                offset += 1
            else:
                patch_idx = None
            (vert_count,) = struct.unpack_from("<H", blob, offset)
            offset += 2
            verts = []
            for _ in range(vert_count):
                verts.append(struct.unpack_from("<3H", blob, offset))
                offset += 6
            (orig_count,) = struct.unpack_from("<H", blob, offset)
            offset += 2
            orig_tris = 0
            for _ in range(orig_count):
                (face_hdr,) = struct.unpack_from("<B", blob, offset)
                offset += 1
                cull = face_hdr >= 128
                nv = face_hdr & 127
                offset += 2 * nv
                if not cull:
                    orig_tris += nv - 2
            (clip_count,) = struct.unpack_from("<H", blob, offset)
            offset += 2
            clip_owners = []
            for _ in range(clip_count):
                owner, cut_count = struct.unpack_from("<HH", blob, offset)
                offset += 4
                clip_owners.append(owner)
                for _ in range(cut_count):
                    _, nv = struct.unpack_from("<HB", blob, offset)
                    offset += 3 + 2 * nv
            pieces.append(
                {
                    "mat_hdr": mat_hdr,
                    "patch_idx": patch_idx,
                    "verts": verts,
                    "orig_tris": orig_tris,
                    "clip_owners": clip_owners,
                }
            )
        frames.append(
            {
                "size": (nx, ny, nz),
                "cells": cells,
                "pieces": pieces,
            }
        )

    if offset != len(blob):
        raise AssertionError(f"VXM1 trailing bytes: consumed {offset} of {len(blob)}")

    return {"mm": mm, "split": split, "frame_count": frame_count, "frames": frames}


def build_enclosed_hull(m, lo, hi, core, *, rear_engine=False):
    """Build non-overlapping plates enclosing the core cube within [lo, hi)."""
    x0, y0, z0 = lo
    x1, y1, z1 = hi
    cx, cy, cz, side = core
    cx1, cy1, cz1 = cx + side, cy + side, cz + side

    m.role = 1
    if cy > y0:
        m.box(PLATE, (x0, y0, z0), (x1, cy, z1), label="floor")
    if cy1 < y1:
        m.box(PLATE, (x0, cy1, z0), (x1, y1, z1), label="roof")
    if cz > z0:
        m.box(PLATE, (x0, cy, z0), (x1, cy1, cz), label="left_wall")
    if cz1 < z1:
        m.box(PLATE, (x0, cy, cz1), (x1, cy1, z1), label="right_wall")
    if cx1 < x1:
        m.box(PLATE, (cx1, cy, cz), (x1, cy1, cz1), label="front_wall")
    if cx > x0:
        m.role = 3 if rear_engine else 1
        m.box(STEEL if rear_engine else PLATE, (x0, cy, cz), (cx, cy1, cz1), label="rear_bay")
        m.role = 1


class FoundryBakeTests(unittest.TestCase):
    def test_auto_fuel_selects_enclosed_engine_cell_near_role_center(self):
        # Engine bay spans x in [1, 3], y in [1, 2], z in [2, 3]; role center is (2.0, 1.5, 2.5)
        # while the hull visual center is around x=4.0. Auto fuel must choose enclosed x=2 cell.
        m = Model(
            "AutoFuelTank",
            size=(9, 6, 6),
            mm=200,
            core=(4, 1, 2, 2),
            split=0,
            base="chassis",
            release=False,
        )
        self.assertIsNone(m.fuel)
        build_enclosed_hull(m, (1, 0, 1), (8, 4, 5), (4, 1, 2, 2), rear_engine=True)

        raw = source.export(m)
        body, _, _ = compile_model(m, raw)
        body_again, _, _ = compile_model(m, raw)
        self.assertIsNone(m.fuel)
        self.assertEqual(body["fuel"], [2, 1, 2])
        self.assertEqual(body_again["fuel"], [2, 1, 2])

        root_cells = bytes.fromhex(body["frames"][0]["cells"])
        cid = cell_id(tuple(body["fuel"]), (9, 6, 6))
        self.assertEqual(root_cells[cid] & 15, 3)

        # In a 2-deep rear bay (x in [1, 2]), x=1 is exposed on x=0 while x=2 is enclosed on all
        # 6 faces; both tie on distance to engine center, so enclosure must beat (1, 1, 2).
        m_enc = Model(
            "AutoFuelEnclosure",
            size=(8, 6, 6),
            mm=200,
            core=(3, 1, 2, 2),
            split=0,
            base="chassis",
            release=False,
        )
        build_enclosed_hull(m_enc, (1, 0, 1), (7, 4, 5), (3, 1, 2, 2), rear_engine=True)
        body_enc, _, _ = compile_model(m_enc, source.export(m_enc))
        self.assertEqual(body_enc["fuel"], [2, 1, 2])
        enc_cells = bytes.fromhex(body_enc["frames"][0]["cells"])
        self.assertEqual(enc_cells[cell_id((2, 1, 2), (8, 6, 6))] & 15, 3)

    def test_explicit_fuel_requires_live_engine_cell(self):
        m = Model(
            "FuelCheck",
            size=(8, 6, 6),
            mm=200,
            core=(3, 1, 2, 2),
            split=0,
            base="chassis",
            release=False,
        )
        build_enclosed_hull(m, (1, 0, 1), (7, 4, 5), (3, 1, 2, 2), rear_engine=True)
        raw = source.export(m)

        m.fuel = (1, 1, 2)
        body, _, _ = compile_model(m, raw)
        self.assertEqual(body["fuel"], [1, 1, 2])

        for bad_fuel in ((3, 1, 2), (2, 0, 2), (0, 0, 0)):
            m.fuel = bad_fuel
            with self.assertRaises(ValueError):
                compile_model(m, raw)

    def test_model_without_engine_keeps_fuel_none(self):
        m = Model(
            "NoEngineFixture",
            size=(7, 5, 6),
            mm=200,
            core=(3, 1, 2, 2),
            split=0,
            base="chassis",
            release=False,
        )
        build_enclosed_hull(m, (1, 0, 1), (6, 4, 5), (3, 1, 2, 2), rear_engine=False)
        raw = source.export(m)

        body, _, _ = compile_model(m, raw)
        self.assertIsNone(body["fuel"])

        m.fuel = (3, 1, 2)
        with self.assertRaises(ValueError):
            compile_model(m, raw)

    def test_turret_vehicle_and_segment_roundtrip(self):
        m = Model(
            "TestTank",
            size=(10, 7, 6),
            mm=200,
            core=(3, 1, 2, 2),
            split=4,
            base="chassis",
            release=True,
        )
        m.wheel_radius = 1
        m.fuel = (1, 1, 2)
        build_enclosed_hull(m, (1, 0, 1), (7, 4, 5), (3, 1, 2, 2), rear_engine=True)

        m.member("turret", "chassis", pads=1, faces=4)
        m.box(PLATE, (2, 4, 1), (6, 6, 5), label="turret_hull")
        m.role = 5
        m.box(OPTIC, (3, 6, 2), (5, 7, 4), label="turret_sensor")
        m.role = 4
        m.box(GRAPHITE, (6, 4, 2), (10, 6, 4), label="main_barrel")
        m.barrel((6, 4, 2), (10, 6, 4), axis=0)
        m.role = 1

        wheel = m.segment(
            "wheel_fl",
            size=(3, 3, 2),
            at=(2, 1, 0),
            pivot=(1, 1, 1),
            parent=0,
            drive=True,
            pads=1,
            faces=2,
        )
        wheel.box(RUBBER, (0, 0, 0), (3, 3, 2), label="tire")

        raw = source.export(m)
        body, vxm, stats = compile_model(m, raw)

        # Verify strict JSON serialization and exact schema keys.
        roundtripped = json.loads(json.dumps(body))
        self.assertEqual(
            set(roundtripped.keys()),
            {
                "kind",
                "mm",
                "core",
                "split",
                "fuel",
                "wheel_radius",
                "rear_trailer",
                "frames",
                "legs",
            },
        )
        self.assertEqual(roundtripped["kind"], "TestTank")
        self.assertEqual(roundtripped["mm"], 200)
        self.assertEqual(roundtripped["core"], [3, 1, 2, 2])
        self.assertEqual(roundtripped["split"], 4)
        self.assertEqual(roundtripped["fuel"], [1, 1, 2])
        self.assertEqual(roundtripped["wheel_radius"], 1)
        self.assertFalse(roundtripped["rear_trailer"])
        self.assertEqual(len(roundtripped["frames"]), 2)
        self.assertEqual(roundtripped["legs"], [])

        root_frame = roundtripped["frames"][0]
        self.assertIsNone(root_frame["attach"])
        self.assertTrue(root_frame["release"])
        self.assertEqual(root_frame["size"], [10, 7, 6])
        self.assertEqual(root_frame["barrels"], [[[6, 4, 2], [10, 6, 4], 0]])

        cell_bytes = bytes.fromhex(root_frame["cells"])
        self.assertEqual(len(cell_bytes), 10 * 7 * 6)
        owner_bytes = bytes.fromhex(root_frame["owners"])
        live_cids = [i for i, b in enumerate(cell_bytes) if b != 0]
        self.assertEqual(len(owner_bytes), len(live_cids))
        owner_by_cid = dict(zip(live_cids, owner_bytes))

        for x in range(3, 5):
            for y in range(1, 3):
                for z in range(2, 4):
                    cid = cell_id((x, y, z), (10, 7, 6))
                    self.assertEqual(cell_bytes[cid] & 15, 2)
                    self.assertEqual(root_frame["names"][owner_by_cid[cid]], "chassis")

        for x in range(6, 10):
            for y in range(4, 6):
                for z in range(2, 4):
                    cid = cell_id((x, y, z), (10, 7, 6))
                    self.assertEqual(cell_bytes[cid] & 15, 4)

        seg_frame = roundtripped["frames"][1]
        self.assertFalse(seg_frame["release"])
        self.assertEqual(
            set(seg_frame["attach"].keys()),
            {"at", "pivot", "parent", "rot", "turret", "carrier", "pads", "faces", "hold"},
        )
        self.assertEqual(seg_frame["attach"]["at"], [2, 1, 0])
        self.assertEqual(seg_frame["attach"]["pivot"], [1, 1, 1])
        self.assertEqual(seg_frame["attach"]["parent"], 0)
        self.assertEqual(seg_frame["attach"]["carrier"], 0)

        # Attach pivot stays u8 (0..255); pads and faces stay u8 (1..255).
        for bad_attach in (
            dict(seg_frame["attach"], pivot=[-1, 1, 1]),
            dict(seg_frame["attach"], pivot=[256, 1, 1]),
            dict(seg_frame["attach"], pads=0),
            dict(seg_frame["attach"], pads=256),
            dict(seg_frame["attach"], faces=0),
            dict(seg_frame["attach"], faces=256),
        ):
            with self.assertRaises(ValueError):
                _format_attach(bad_attach, 2, 1, "frame 1 (wheel_fl)")

        # Verify VXM1 binary structure and fixed VXM_QUANT=64 (1/256 cell) quantization.
        parsed = parse_vxm1(vxm)
        self.assertEqual(parsed["mm"], 200)
        self.assertEqual(parsed["split"], 4)
        self.assertEqual(parsed["frame_count"], 2)
        self.assertEqual(parsed["frames"][0]["size"], (10, 7, 6))
        self.assertEqual(parsed["frames"][1]["size"], (3, 3, 2))
        self.assertEqual(len(parsed["frames"][0]["cells"]), stats["frames"][0]["cells"])
        self.assertEqual(len(parsed["frames"][1]["cells"]), stats["frames"][1]["cells"])
        self.assertEqual(
            sum(p["orig_tris"] for fr in parsed["frames"] for p in fr["pieces"]),
            stats["total_triangles"],
        )
        quant_per_cell = VXM_QUANT * 4
        root_verts = [v for p in parsed["frames"][0]["pieces"] for v in p["verts"]]
        wheel_verts = [v for p in parsed["frames"][1]["pieces"] for v in p["verts"]]
        self.assertEqual(max(v[0] for v in root_verts), 10 * quant_per_cell)
        self.assertEqual(max(v[1] for v in root_verts), 7 * quant_per_cell)
        self.assertEqual(
            (
                max(v[0] for v in wheel_verts),
                max(v[1] for v in wheel_verts),
                max(v[2] for v in wheel_verts),
            ),
            (3 * quant_per_cell, 3 * quant_per_cell, 2 * quant_per_cell),
        )
        self.assertEqual(stats["exposure_mismatch"], 0)
        self.assertEqual(stats["voxel_only_exposed"], 0)
        self.assertEqual(stats["mesh_only_exposed"], 0)
        self.assertEqual(stats["frames"][0]["voxel_only_cells"], [])
        self.assertEqual(stats["frames"][0]["mesh_only_cells"], [])
        self.assertEqual(stats["core_exposed_faces"], 0)
        self.assertEqual(stats["fallback_frames"], 0)

    def test_float32_boundary_snap_non_binary_pitch(self):
        # mm=200 at x=12 (2.4m) and mm=300 at x=7 (2.1m) do not round-trip exactly in float32.
        for mm, size, split, core in (
            (200, (12, 6, 6), 3, (5, 1, 2, 1)),
            (300, (7, 6, 5), 3, (3, 1, 2, 1)),
        ):
            with self.subTest(mm=mm, size=size):
                m = Model(
                    f"Snap_{mm}",
                    size=size,
                    mm=mm,
                    core=core,
                    split=split,
                    base="chassis",
                )
                nx, ny, nz = size
                build_enclosed_hull(m, (0, 0, 0), (nx, split, nz), core)
                m.member("turret", "chassis", pads=1, faces=4)
                m.box(PLATE, (1, split, 1), (nx - 1, ny, nz - 1), label="turret")

                raw = source.export(m)
                body, vxm, stats = compile_model(m, raw)
                self.assertEqual(body["mm"], mm)
                self.assertEqual(body["split"], split)
                self.assertEqual(stats["fallback_frames"], 0)
                self.assertEqual(stats["exposure_mismatch"], 0)
                parsed = parse_vxm1(vxm)
                self.assertEqual(parsed["frames"][0]["size"], size)
                quant_per_cell = VXM_QUANT * 4
                verts = [v for p in parsed["frames"][0]["pieces"] for v in p["verts"]]
                self.assertEqual(max(v[0] for v in verts), nx * quant_per_cell)
                self.assertEqual(max(v[1] for v in verts), ny * quant_per_cell)
                self.assertEqual(max(v[2] for v in verts), nz * quant_per_cell)

    def test_near_unsupported_decoration_rides_correct_part(self):
        m = Model("TrimTest", size=(6, 4, 8), mm=200, core=(2, 1, 2, 2), base="chassis")
        build_enclosed_hull(m, (1, 0, 1), (5, 4, 6), (2, 1, 2, 2))

        m.member("shield", "chassis", pads=1, faces=4)
        m.box(PLATE, (1, 0, 6), (5, 3, 7), label="shield_plate")
        # Sub-threshold bolt at cell (2, 3, 6): equidistant (dist=1) to chassis (2, 3, 5)
        # and shield (2, 2, 6), where chassis has a lower cell_id.
        m.box(ALLOY, (2.3, 3.0, 6.3), (2.7, 3.3, 6.7), label="shield_bolt")

        raw = source.export(m)
        body, vxm, stats = compile_model(m, raw)
        self.assertEqual(stats["fallback_frames"], 0)
        self.assertGreaterEqual(stats["frames"][0]["non_live"], 1)

        parsed = parse_vxm1(vxm)
        root_vxm = parsed["frames"][0]
        bolt_pieces = [
            piece
            for piece in root_vxm["pieces"]
            if min(v[1] for v in piece["verts"]) >= 3 * 256
            and min(v[2] for v in piece["verts"]) >= 6 * 256
        ]
        self.assertEqual(len(bolt_pieces), 1)
        self.assertEqual(len(bolt_pieces[0]["clip_owners"]), 1)

        owner_ordinal = bolt_pieces[0]["clip_owners"][0]
        owner_bytes = bytes.fromhex(body["frames"][0]["owners"])
        member_idx = owner_bytes[owner_ordinal]
        self.assertEqual(body["frames"][0]["names"][member_idx], "shield")

    def test_coverage_fallback_for_thin_sensor_aerial_and_thin_barrel(self):
        m = Model("AerialBarrel", size=(8, 7, 5), mm=200, core=(2, 1, 1, 2), base="chassis")
        build_enclosed_hull(m, (1, 0, 0), (5, 4, 4), (2, 1, 1, 2))

        # Thin sensor aerial: stalk volume 0.09/cell (<0.18), head volume 0.343 (>=0.18).
        m.role = 5
        m.box(OPTIC, (2.35, 4.0, 1.35), (2.65, 6.0, 1.65), label="aerial_stalk")
        m.box(OPTIC, (2.15, 6.0, 1.15), (2.85, 6.7, 1.85), label="aerial_head")

        # Thin weapon barrel: volume 0.09/cell (<0.18) along cells x=5..7.
        m.role = 4
        m.box(GRAPHITE, (5.0, 1.35, 1.35), (8.0, 1.65, 1.65), label="thin_barrel")
        m.barrel((5, 1, 1), (8, 2, 2), axis=0)
        m.role = 1

        raw = source.export(m)
        body, vxm, stats = compile_model(m, raw, threshold=0.18)
        self.assertEqual(stats["fallback_frames"], 1)
        self.assertTrue(stats["frames"][0]["fallback"])
        self.assertLess(stats["frames"][0]["effective_threshold"], 0.18)
        self.assertTrue(stats["frames"][0]["fallback_reason"])

        cell_bytes = bytes.fromhex(body["frames"][0]["cells"])
        for x in range(5, 8):
            self.assertEqual(cell_bytes[cell_id((x, 1, 1), (8, 7, 5))] & 15, 4)
        for y in range(4, 7):
            self.assertEqual(cell_bytes[cell_id((2, y, 1), (8, 7, 5))] & 15, 5)
        parse_vxm1(vxm)

    def test_rejects_distant_floating_geometry(self):
        m = Model("Floating", size=(9, 4, 5), mm=200, core=(2, 1, 1, 2), base="chassis")
        build_enclosed_hull(m, (1, 0, 0), (5, 4, 4), (2, 1, 1, 2))
        m.box(PLATE, (7, 1, 1), (8, 2, 2), label="floating_block")

        raw = source.export(m)
        with self.assertRaises(ValueError) as ctx:
            compile_model(m, raw)
        msg = str(ctx.exception)
        self.assertIn("chassis", msg)
        self.assertIn("(7, 1, 1)", msg)

    def test_rejects_broken_barrel_and_invalid_core_and_bad_glb(self):
        # Broken barrel with empty gap at (6, 1, 1).
        m = Model("BrokenBarrel", size=(8, 4, 5), mm=200, core=(2, 1, 1, 2), base="chassis")
        build_enclosed_hull(m, (1, 0, 0), (5, 4, 4), (2, 1, 1, 2))
        m.role = 4
        m.box(GRAPHITE, (5, 1, 1), (6, 2, 2), label="barrel_base")
        m.barrel((5, 1, 1), (8, 2, 2), axis=0)
        m.role = 1

        raw = source.export(m)
        with self.assertRaises(ValueError) as ctx:
            compile_model(m, raw)
        msg = str(ctx.exception)
        self.assertIn("barrel", msg)
        self.assertIn("(6, 1, 1)", msg)

        # Valid barrel model with GLB tampered to omit the role=4 barrel solid.
        good_barrel = Model("BarrelGlb", size=(8, 4, 5), mm=200, core=(2, 1, 1, 2), base="chassis")
        build_enclosed_hull(good_barrel, (1, 0, 0), (5, 4, 4), (2, 1, 1, 2))
        good_barrel.role = 4
        good_barrel.box(GRAPHITE, (5, 1, 1), (8, 2, 2), label="full_barrel")
        good_barrel.barrel((5, 1, 1), (8, 2, 2), axis=0)
        good_barrel.role = 1

        gb_raw = source.export(good_barrel)
        gb_groups = source.read(good_barrel, gb_raw)
        without_barrel = [[entry for entry in gb_groups[0] if entry[2] != 4]]

        with patch.object(source, "read", return_value=without_barrel):
            with self.assertRaises(ValueError) as ctx:
                compile_model(good_barrel, gb_raw)
        self.assertIn("barrel 0", str(ctx.exception))
        self.assertIn("(5, 1, 1)", str(ctx.exception))

        # Valid model with GLB tampered to omit the core solid.
        good = Model("CoreCheck", size=(6, 4, 5), mm=200, core=(2, 1, 1, 2), base="chassis")
        build_enclosed_hull(good, (1, 0, 0), (5, 4, 4), (2, 1, 1, 2))
        good_raw = source.export(good)
        real_groups = source.read(good, good_raw)
        without_core = [[entry for entry in real_groups[0] if entry[2] != 2]]

        with patch.object(source, "read", return_value=without_core):
            with self.assertRaises(ValueError) as ctx:
                compile_model(good, good_raw)
        self.assertIn("core", str(ctx.exception))
        self.assertIn("(2, 1, 1)", str(ctx.exception))

        # Malformed GLB input.
        with self.assertRaises(ValueError):
            compile_model(good, b"not-a-valid-glb")

    def test_legs_schema_and_exposure_mismatch_reporting(self):
        m = Model(
            "Walker",
            size=(6, 4, 5),
            mm=200,
            core=(2, 1, 1, 2),
            base="chassis",
            release=True,
        )
        # Build enclosed hull with a narrow internal slot inside live cell (1, 1, 2)
        # so its inner walls are unhidden while all 6 voxel neighbors are live.
        m.box(PLATE, (0, 0, 0), (5, 1, 4), label="floor")
        m.box(PLATE, (0, 3, 0), (5, 4, 4), label="roof")
        m.box(PLATE, (0, 1, 0), (5, 3, 1), label="left_wall")
        m.box(PLATE, (0, 1, 3), (5, 3, 4), label="right_wall")
        m.box(PLATE, (4, 1, 1), (5, 3, 3), label="front_wall")
        m.box(PLATE, (0, 1, 1), (1, 3, 3), label="rear_outer")
        m.box(PLATE, (1, 1, 1), (2, 3, 2), label="rear_inner_left")
        m.box(PLATE, (1, 2, 2), (2, 3, 3), label="rear_inner_top")
        m.box(PLATE, (1.0, 1.0, 2.0), (1.45, 2.0, 3.0), label="slot_a")
        m.box(PLATE, (1.55, 1.0, 2.0), (2.0, 2.0, 3.0), label="slot_b")

        thigh = m.segment("thigh_fl", (2, 3, 2), at=(2, 1, 0), pivot=(1, 2, 1), parent=0, pads=1, faces=2)
        thigh.box(STEEL, (0, 0, 0), (2, 3, 2), label="thigh_body")
        shin = m.segment("shin_fl", (2, 3, 2), at=(1, 0, 1), pivot=(1, 2, 1), parent=thigh.index, pads=1, faces=2)
        shin.box(STEEL, (0, 0, 0), (2, 3, 2), label="shin_body")
        foot = m.segment("foot_fl", (3, 2, 2), at=(1, 0, 1), pivot=(1, 1, 1), parent=shin.index, pads=1, faces=2)
        foot.box(RUBBER, (0, 0, 0), (3, 2, 2), label="foot_body")

        m.leg(
            hip=(2, 1, 0),
            knee=(2, -1, 0),
            ankle=(2, -3, 0),
            thigh=thigh.index,
            shin=shin.index,
            foot=foot.index,
            support=1,
            phase=25,
        )

        raw = source.export(m)
        body, vxm, stats = compile_model(m, raw)

        self.assertEqual(len(body["legs"]), 1)
        leg = body["legs"][0]
        self.assertEqual(
            leg,
            {
                "hip": [2, 1, 0],
                "knee": [2, -1, 0],
                "ankle": [2, -3, 0],
                "thigh": 1,
                "shin": 2,
                "foot": 3,
                "support": 1,
                "knee_ball": None,
                "ankle_ball": None,
                "phase": 25,
            },
        )
        # Single-member root and all moving segments normalize release to False.
        self.assertEqual([fr["release"] for fr in body["frames"]], [False, False, False, False])

        # Air slot (1.45..1.55) x [1,2] x [2,3] exposes exactly 3 enclosed cells:
        # (1,1,2) directly plus adjacent enclosed neighbors (1,1,1) and (1,2,2).
        self.assertEqual(stats["frames"][0]["mesh_only_exposed"], 3)
        self.assertEqual(stats["frames"][0]["voxel_only_exposed"], 0)
        self.assertEqual(stats["exposure_mismatch"], 3)
        self.assertEqual(
            stats["frames"][0]["mesh_only_cells"],
            [[1, 1, 1], [1, 1, 2], [1, 2, 2]],
        )
        self.assertEqual(stats["frames"][0]["voxel_only_cells"], [])
        parsed = parse_vxm1(vxm)
        self.assertEqual(parsed["frame_count"], 4)

        # Support channel must index 0..3.
        self.assertEqual(_format_leg(dict(leg, support=3), 4, 0)["support"], 3)
        for bad_support in (-1, 4):
            with self.assertRaises(ValueError):
                _format_leg(dict(leg, support=bad_support), 4, 0)
        m.legs[0]["support"] = 4
        with self.assertRaises(ValueError):
            compile_model(m, raw)

        # Closing the same slot seamlessly with two touching solids yields 0 mismatch.
        sealed = Model("WalkerSealed", size=(6, 4, 5), mm=200, core=(2, 1, 1, 2), base="chassis")
        sealed.box(PLATE, (0, 0, 0), (5, 1, 4), label="floor")
        sealed.box(PLATE, (0, 3, 0), (5, 4, 4), label="roof")
        sealed.box(PLATE, (0, 1, 0), (5, 3, 1), label="left_wall")
        sealed.box(PLATE, (0, 1, 3), (5, 3, 4), label="right_wall")
        sealed.box(PLATE, (4, 1, 1), (5, 3, 3), label="front_wall")
        sealed.box(PLATE, (0, 1, 1), (1, 3, 3), label="rear_outer")
        sealed.box(PLATE, (1, 1, 1), (2, 3, 2), label="rear_inner_left")
        sealed.box(PLATE, (1, 2, 2), (2, 3, 3), label="rear_inner_top")
        sealed.box(PLATE, (1.0, 1.0, 2.0), (1.5, 2.0, 3.0), label="half_a")
        sealed.box(PLATE, (1.5, 1.0, 2.0), (2.0, 2.0, 3.0), label="half_b")
        _, _, sealed_stats = compile_model(sealed, source.export(sealed))
        self.assertEqual(sealed_stats["exposure_mismatch"], 0)
        self.assertEqual(sealed_stats["frames"][0]["mesh_only_cells"], [])

    def test_voxel_only_exposure_defect(self):
        # Live chassis cell (2, 1, 1) has an empty +x voxel neighbor (3, 1, 1),
        # while its +x face is occluded by a sub-threshold shield skin owned by shield.
        defect = Model("VoxelOnlyDefect", size=(4, 3, 3), mm=200, core=(1, 1, 1, 1), base="chassis")
        build_enclosed_hull(defect, (0, 0, 0), (3, 3, 3), (1, 1, 1, 1))
        defect.member("shield", "chassis", pads=1, faces=4)
        defect.box(PLATE, (3, 0, 0), (4, 1, 3), label="shield_bot")
        defect.box(PLATE, (3, 2, 0), (4, 3, 3), label="shield_top")
        defect.box(PLATE, (3, 1, 0), (4, 2, 1), label="shield_left")
        defect.box(PLATE, (3, 1, 2), (4, 2, 3), label="shield_right")
        defect.box(ALLOY, (3.0, 1.0, 1.0), (3.1, 2.0, 2.0), label="shield_skin")

        _, _, defect_stats = compile_model(defect, source.export(defect))
        self.assertEqual(defect_stats["exposure_mismatch"], 1)
        self.assertEqual(defect_stats["voxel_only_exposed"], 1)
        self.assertEqual(defect_stats["mesh_only_exposed"], 0)
        self.assertEqual(defect_stats["frames"][0]["voxel_only_cells"], [[2, 1, 1]])
        self.assertEqual(defect_stats["frames"][0]["mesh_only_cells"], [])


if __name__ == "__main__":
    unittest.main()
