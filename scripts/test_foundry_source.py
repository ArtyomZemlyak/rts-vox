"""Unit tests for scripts/foundry/source.py metric GLB export and validation."""

import json
import struct
import sys
import unittest
from math import atan2, hypot, pi, sqrt
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import meridian
import mesh_to_studio as mesh
from foundry import source

try:
    from foundry.form import Model as FormModel
except ModuleNotFoundError:
    FormModel = None


class _StubFrame(meridian.Model):
    def __init__(self, size, mm, base, index, attach=None, split=0, release=True):
        super().__init__()
        self.size = tuple(size)
        self.mm = mm
        self.base = base
        self.index = index
        self.split = split
        self.release = release
        self.attach = attach
        self.rigid = base
        self.role = 1
        self.names = [base]
        self.drive = []
        self.links = []
        self.barrels = []

    def member(self, name, parent=None, *, pads=2, faces=4, hold=None, drive=False):
        if name not in self.names:
            self.names.append(name)
            self.links.append((parent or self.base, name, pads, faces, hold))
            if drive:
                self.drive.append(name)
        self.rigid = name
        self.role = 1


class _StubModel(_StubFrame):
    def __init__(
        self, kind, size, mm=200, core=(0, 0, 0, 1), split=0, base="chassis", release=True
    ):
        super().__init__(size, mm, base, 0, attach=None, split=split, release=release)
        self.kind = kind
        self.core = tuple(core)
        self.fuel = None
        self.wheel_radius = 0
        self.rear_trailer = False
        self.legs = []
        self.frames = [self]
        x, y, z, s = self.core
        self.role = 2
        self.box(meridian.CORE, (x, y, z), (x + s, y + s, z + s), label="core")
        self.role = 1

    def segment(
        self,
        name,
        size,
        at,
        pivot,
        parent=0,
        rot=(0, 0, 0),
        turret=False,
        drive=False,
        carrier=None,
        pads=2,
        faces=4,
        hold=None,
    ):
        attach = {
            "at": tuple(at),
            "pivot": tuple(pivot),
            "parent": parent,
            "rot": tuple(rot),
            "turret": turret,
            "carrier": parent if carrier is None else carrier,
            "pads": pads,
            "faces": faces,
            "hold": hold,
        }
        frame = _StubFrame(size, self.mm, name, len(self.frames), attach=attach, release=True)
        if drive:
            frame.drive.append(name)
        self.frames.append(frame)
        return frame


Model = FormModel if FormModel is not None else _StubModel


def _unpack_glb(raw):
    json_len = struct.unpack_from("<I", raw, 12)[0]
    doc = json.loads(raw[20 : 20 + json_len])
    bin_len = struct.unpack_from("<I", raw, 20 + json_len)[0]
    blob = raw[28 + json_len : 28 + json_len + bin_len]
    return doc, blob


def _pack_glb(doc, blob):
    meta = json.dumps(doc, ensure_ascii=True, separators=(",", ":")).encode("ascii")
    meta += b" " * (-len(meta) % 4)
    padded = blob + b"\0" * (-len(blob) % 4)
    header = struct.pack(
        "<4sIIII", b"glTF", 2, 28 + len(meta) + len(padded), len(meta), 0x4E4F534A
    )
    return header + meta + struct.pack("<I4s", len(padded), b"BIN\0") + padded


def _apply_gltf_matrix(mat, pt):
    x, y, z = pt
    return (
        mat[0] * x + mat[4] * y + mat[8] * z + mat[12],
        mat[1] * x + mat[5] * y + mat[9] * z + mat[13],
        mat[2] * x + mat[6] * y + mat[10] * z + mat[14],
    )


def _bounds(faces):
    pts = [p for face in faces for p in face]
    return tuple(min(p[a] for p in pts) for a in range(3)), tuple(
        max(p[a] for p in pts) for a in range(3)
    )


def _build_rover():
    m = Model("TestRover", size=(20, 10, 14), mm=200, core=(8, 2, 5, 4), split=8, base="chassis")
    m.box(meridian.PLATE, (1, 0, 1), (19, 8, 13), bevel=0.25)
    m.role = 3
    m.box(meridian.GRAPHITE, (2, 1, 4), (7, 5, 10))
    m.role = 1
    m.member("turret", pads=2, faces=4)
    m.box(meridian.ALLOY, (6, 8, 4), (14, 10, 10), bevel=0.15)
    m.role = 4
    m.cylinder(meridian.STEEL, 0, 14, 19, 9.0, 7.0, 0.7, sides=10)
    m.role = 5
    m.box(meridian.OPTIC, (11, 8.5, 4.2), (13, 9.6, 5.2))
    m.role = 1
    return m


def _build_walker():
    m = Model("TestWalker", size=(20, 10, 14), mm=200, core=(8, 2, 5, 4), split=0, base="chassis")
    m.box(meridian.PLATE, (2, 0, 2), (18, 8, 12), bevel=0.2)

    thigh = m.segment(
        "thigh",
        size=(10, 4, 4),
        at=(12, 5, 14),
        pivot=(0, 2, 2),
        parent=0,
        rot=(0, -16384, 0),
    )
    thigh.box(meridian.STEEL, (0, 0.5, 0.5), (10, 3.5, 3.5), bevel=0.1)
    thigh.member("guard", pads=2, faces=4)
    thigh.box(meridian.PLATE, (2, 2.5, 0.2), (8, 4.0, 3.8))

    shin = m.segment(
        "shin",
        size=(5, 4, 4),
        at=(10, 2, 2),
        pivot=(0, 2, 2),
        parent=1,
        rot=(0, 0, -16384),
    )
    shin.box(meridian.GRAPHITE, (0, 0.5, 0.5), (5, 3.5, 3.5), bevel=0.1)

    dx, dy, dz = 3, -4, -5
    yaw = round(atan2(-dz, dx) * source.TURN / (2.0 * pi))
    pitch = round(atan2(dy, hypot(dx, dz)) * source.TURN / (2.0 * pi))
    pod = m.segment(
        "pod",
        size=(6, 4, 4),
        at=(10, 8, 7),
        pivot=(0, 2, 2),
        parent=0,
        rot=(0, yaw, pitch),
    )
    pod.role = 5
    pod.box(meridian.OPTIC, (0, 1, 1), (6, 3, 3))
    pod.role = 1
    return m


class FoundrySourceTest(unittest.TestCase):
    def test_single_frame_roundtrip_and_metric_scaling(self):
        m = _build_rover()
        raw = source.export(m)
        self.assertIsInstance(raw, bytes)
        self.assertEqual(raw[:4], b"glTF")

        doc, _ = _unpack_glb(raw)
        self.assertEqual([n["name"] for n in doc["nodes"]], ["F00_chassis", "F00_turret"])
        expected_root = [
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            -2.0, 0.0, -1.4, 1.0,
        ]
        for node in doc["nodes"]:
            self.assertEqual(node["matrix"], expected_root)
        self.assertNotIn("paint", doc["asset"]["extras"])

        frames = source.read(m, raw)
        self.assertEqual(len(frames), 1)
        solids = frames[0]
        tags = [(name, mat, role) for name, mat, role, _ in solids]
        self.assertIn(("chassis", meridian.CORE, 2), tags)
        self.assertIn(("chassis", meridian.PLATE, 1), tags)
        self.assertIn(("chassis", meridian.GRAPHITE, 3), tags)
        self.assertIn(("turret", meridian.ALLOY, 1), tags)
        self.assertIn(("turret", meridian.STEEL, 4), tags)
        self.assertIn(("turret", meridian.OPTIC, 5), tags)

        scale_to_cells = 1000.0 / m.mm
        core_faces = next(f for n, mt, r, f in solids if n == "chassis" and r == 2)
        lo_m, hi_m = _bounds(core_faces)
        for a, exp_lo, exp_hi in zip(range(3), (8.0, 2.0, 5.0), (12.0, 6.0, 9.0)):
            self.assertAlmostEqual(lo_m[a] * scale_to_cells, exp_lo, places=4)
            self.assertAlmostEqual(hi_m[a] * scale_to_cells, exp_hi, places=4)

        # Also accept bytearray / memoryview payloads.
        self.assertEqual(len(source.read(m, bytearray(raw))[0]), len(solids))
        self.assertEqual(len(source.read(m, memoryview(raw))[0]), len(solids))

    def test_multiframe_bind_pose_and_aimed_rotation(self):
        m = _build_walker()
        raw = source.export(m)
        doc, _ = _unpack_glb(raw)
        names = [n["name"] for n in doc["nodes"]]
        self.assertEqual(
            names,
            ["F00_chassis", "F01_thigh", "F01_guard", "F02_shin", "F03_pod"],
        )
        mats = {n["name"]: n["matrix"] for n in doc["nodes"]}
        self.assertEqual(mats["F01_thigh"], mats["F01_guard"])

        scale = m.mm / 1000.0
        # Root XZ center at floor maps to world origin.
        root_center_floor = _apply_gltf_matrix(mats["F00_chassis"], (10 * scale, 0.0, 7 * scale))
        for a, exp in enumerate((0.0, 0.0, 0.0)):
            self.assertAlmostEqual(root_center_floor[a], exp, places=5)

        # Thigh pivot seats on root at (12, 5, 14) -> world (0.4, 1.0, 1.4).
        thigh_pivot_w = _apply_gltf_matrix(mats["F01_thigh"], (0.0, 2 * scale, 2 * scale))
        for a, exp in enumerate((0.4, 1.0, 1.4)):
            self.assertAlmostEqual(thigh_pivot_w[a], exp, places=5)

        # Thigh yaw=-90deg points +X toward +Z; tip at local (10, 2, 2) -> world (0.4, 1.0, 3.4).
        thigh_tip_w = _apply_gltf_matrix(mats["F01_thigh"], (10 * scale, 2 * scale, 2 * scale))
        for a, exp in enumerate((0.4, 1.0, 3.4)):
            self.assertAlmostEqual(thigh_tip_w[a], exp, places=5)

        # Shin attaches to thigh tip and pitches -90deg down to floor Y=0.
        shin_pivot_w = _apply_gltf_matrix(mats["F02_shin"], (0.0, 2 * scale, 2 * scale))
        for a, exp in enumerate(thigh_tip_w):
            self.assertAlmostEqual(shin_pivot_w[a], exp, places=5)
        shin_tip_w = _apply_gltf_matrix(mats["F02_shin"], (5 * scale, 2 * scale, 2 * scale))
        for a, exp in enumerate((0.4, 0.0, 3.4)):
            self.assertAlmostEqual(shin_tip_w[a], exp, places=5)

        # Aimed pod local +X matches UnitBody Attach::aimed direction (3, -4, -5).
        pod_base_w = _apply_gltf_matrix(mats["F03_pod"], (0.0, 2 * scale, 2 * scale))
        pod_tip_w = _apply_gltf_matrix(mats["F03_pod"], (1.0, 2 * scale, 2 * scale))
        direction = tuple(pod_tip_w[a] - pod_base_w[a] for a in range(3))
        norm = sqrt(3 * 3 + 4 * 4 + 5 * 5)
        for a, exp in enumerate((3 / norm, -4 / norm, -5 / norm)):
            self.assertAlmostEqual(direction[a], exp, places=3)

        frames = source.read(m, raw)
        self.assertEqual(len(frames), 4)
        self.assertEqual([n for n, _, _, _ in frames[1]], ["thigh", "guard"])
        self.assertEqual([n for n, _, _, _ in frames[2]], ["shin"])
        self.assertEqual([(n, r) for n, _, r, _ in frames[3]], [("pod", 5)])

    def test_non_default_pitch_and_curved_solids(self):
        m = Model("PitchTest", size=(16, 10, 12), mm=150, core=(6, 2, 4, 3), base="hull")
        m.box(meridian.PLATE, (1, 0, 1), (15, 8, 11), bevel=0.2)
        m.tube(meridian.COPPER, (2, 7, 3), (13, 7, 9), radius=0.45, sides=8)
        m.arc(meridian.IVORY, 8, 4, 1, 3, inner=1.5, outer=2.5, a=0.2, b=1.1, bevel=0.05)
        raw = source.export(m)
        frames = source.read(m, raw)
        self.assertEqual(len(frames), 1)
        self.assertEqual(len(frames[0]), 4)
        scale_to_cells = 1000.0 / 150.0
        core_faces = next(f for _, _, r, f in frames[0] if r == 2)
        lo, hi = _bounds(core_faces)
        for a, exp_lo, exp_hi in zip(range(3), (6.0, 2.0, 4.0), (9.0, 5.0, 7.0)):
            self.assertAlmostEqual(lo[a] * scale_to_cells, exp_lo, places=4)
            self.assertAlmostEqual(hi[a] * scale_to_cells, exp_hi, places=4)

    def test_independently_edited_glb_is_read_as_source(self):
        m = Model("Editable", size=(16, 10, 12), mm=200, core=(6, 2, 4, 4), base="chassis")
        m.box(meridian.PLATE, (1, 0, 1), (15, 7, 11))
        m.member("cap", pads=2, faces=4)
        m.box(meridian.ALLOY, (4, 7, 3), (12, 9, 9))

        raw = source.export(m)
        doc, blob = _unpack_glb(raw)
        buf = bytearray(blob)

        # Edit F00_cap vertices in-place (+0.1 m on Y), drop optional ends, change generator.
        cap_node = next(n for n in doc["nodes"] if n["name"] == "F00_cap")
        prim = doc["meshes"][cap_node["mesh"]]["primitives"][0]
        del prim["extras"]["ends"]
        doc["asset"]["generator"] = "External Metric GLB Editor"
        acc = doc["accessors"][prim["attributes"]["POSITION"]]
        view = doc["bufferViews"][acc["bufferView"]]
        offset = view["byteOffset"] + acc.get("byteOffset", 0)
        for i in range(acc["count"]):
            pos = offset + i * 12
            x, y, z = struct.unpack_from("<fff", buf, pos)
            struct.pack_into("<fff", buf, pos, x, y + 0.1, z)
        acc["min"][1] = round(acc["min"][1] + 0.1, 6)
        acc["max"][1] = round(acc["max"][1] + 0.1, 6)

        edited = _pack_glb(doc, bytes(buf))
        frames = source.read(m, edited)
        cap_faces = next(f for n, _, _, f in frames[0] if n == "cap")
        lo, hi = _bounds(cap_faces)
        self.assertAlmostEqual(lo[1], 1.5, places=5)
        self.assertAlmostEqual(hi[1], 1.9, places=5)

    def test_read_rejects_role_zero_and_bad_roles(self):
        m = _build_rover()
        raw = source.export(m)

        # Standalone role 0 on a primitive.
        doc, blob = _unpack_glb(raw)
        doc["meshes"][1]["primitives"][0]["extras"]["role"] = 0
        with self.assertRaises(ValueError):
            source.read(m, _pack_glb(doc, blob))

        # Sneaky role 0 primitive mixed alongside valid role 1 primitives on same node.
        doc, blob = _unpack_glb(raw)
        dup = json.loads(json.dumps(doc["meshes"][0]["primitives"][0]))
        dup["extras"]["role"] = 0
        doc["meshes"][0]["primitives"].append(dup)
        with self.assertRaises(ValueError):
            source.read(m, _pack_glb(doc, blob))

        # Out-of-range and boolean roles.
        for bad_role in (6, -1, True, "1", None):
            doc, blob = _unpack_glb(raw)
            doc["meshes"][1]["primitives"][0]["extras"]["role"] = bad_role
            with self.assertRaises(ValueError):
                source.read(m, _pack_glb(doc, blob))

    def test_read_rejects_bad_finishes_stamps_and_metadata(self):
        m = _build_rover()
        raw = source.export(m)

        # Finish 15 (outside 1..14 foundry palette).
        doc, blob = _unpack_glb(raw)
        doc["materials"][0]["extras"]["finish"] = 15
        with self.assertRaises(ValueError):
            source.read(m, _pack_glb(doc, blob))

        # Non-zero panel stamp.
        doc, blob = _unpack_glb(raw)
        doc["asset"]["extras"]["paint"] = ["22556e"] * 14
        doc["meshes"][0]["primitives"][0]["extras"]["stamp"] = 1
        with self.assertRaises(ValueError):
            source.read(m, _pack_glb(doc, blob))

        # Mismatched model kind / mm / node name / node transform / missing node.
        other = _StubModel("OtherKind", size=m.size, mm=m.mm, core=m.core, split=m.split)
        other.box(meridian.PLATE, (1, 0, 1), (19, 8, 13))
        other.member("turret")
        other.box(meridian.ALLOY, (6, 8, 4), (14, 10, 10))
        with self.assertRaises(ValueError):
            source.read(other, raw)

        doc, blob = _unpack_glb(raw)
        doc["nodes"][1]["name"] = "F00_renamed"
        with self.assertRaises(ValueError):
            source.read(m, _pack_glb(doc, blob))

        doc, blob = _unpack_glb(raw)
        doc["nodes"][0]["matrix"][12] += 0.5
        with self.assertRaises(ValueError):
            source.read(m, _pack_glb(doc, blob))

        doc, blob = _unpack_glb(raw)
        doc["scenes"][0]["nodes"] = [0]
        with self.assertRaises(ValueError):
            source.read(m, _pack_glb(doc, blob))

        doc, blob = _unpack_glb(raw)
        doc["meshes"][1]["primitives"] = []
        with self.assertRaises(ValueError):
            source.read(m, _pack_glb(doc, blob))

    def test_read_rejects_out_of_bounds_and_corrupt_payload(self):
        m = Model("BoundsTest", size=(10, 6, 8), mm=200, core=(3, 1, 2, 2), base="chassis")
        m.box(meridian.PLATE, (0, 0, 0), (10, 6, 8))
        raw = source.export(m)

        # Shift all vertices beyond frame Y limit (1.2 m -> 1.5 m).
        doc, blob = _unpack_glb(raw)
        buf = bytearray(blob)
        prim = doc["meshes"][0]["primitives"][0]
        acc = doc["accessors"][prim["attributes"]["POSITION"]]
        view = doc["bufferViews"][acc["bufferView"]]
        offset = view["byteOffset"] + acc.get("byteOffset", 0)
        for i in range(acc["count"]):
            pos = offset + i * 12
            x, y, z = struct.unpack_from("<fff", buf, pos)
            struct.pack_into("<fff", buf, pos, x, y + 0.3, z)
        with self.assertRaises(ValueError):
            source.read(m, _pack_glb(doc, bytes(buf)))

        for bad in (b"", b"not a glb", raw[:40], 12345, None):
            with self.assertRaises(ValueError):
                source.read(m, bad)

    def test_export_guards_bounds_domain_roles_and_budgets(self):
        # Empty member with no geometry.
        m = _StubModel("EmptyMember", size=(10, 6, 8), mm=200, core=(3, 1, 2, 2))
        m.member("ghost")
        with self.assertRaises(ValueError):
            source.export(m)

        # Unknown member in parts.
        m = _StubModel("UnknownMember", size=(10, 6, 8), mm=200, core=(3, 1, 2, 2))
        m.parts["rogue", meridian.PLATE, 1] = list(m.parts["chassis", meridian.CORE, 2])
        with self.assertRaises(ValueError):
            source.export(m)

        # Invalid role 0 on export.
        m = _StubModel("BadRole", size=(10, 6, 8), mm=200, core=(3, 1, 2, 2))
        m.role = 0
        m.box(meridian.PLATE, (0, 0, 0), (5, 4, 4))
        with self.assertRaises(ValueError):
            source.export(m)

        # Invalid finish 15 on export.
        m = _StubModel("BadFinish", size=(10, 6, 8), mm=200, core=(3, 1, 2, 2))
        m.box(15, (0, 0, 0), (5, 4, 4))
        with self.assertRaises(ValueError):
            source.export(m)

        # Clipping outside [0, size].
        m = _StubModel("Clipped", size=(10, 6, 8), mm=200, core=(3, 1, 2, 2))
        m.box(meridian.PLATE, (-0.5, 0, 0), (5, 4, 4))
        with self.assertRaises(ValueError):
            source.export(m)

        # Exceeding 128 m foundry metric domain (frame extent > 128 m).
        m = _StubModel("TooLarge", size=(129, 10, 10), mm=1000, core=(2, 2, 2, 2))
        m.box(meridian.PLATE, (0, 0, 0), (129, 8, 8))
        with self.assertRaisesRegex(ValueError, "128"):
            source.export(m)

        m = _StubModel("TooLargePitch", size=(254, 10, 10), mm=504, core=(2, 2, 2, 2))
        m.box(meridian.PLATE, (0, 0, 0), (10, 8, 8))
        with self.assertRaisesRegex(ValueError, "128"):
            source.export(m)

        # Cyclic frame attachment.
        m = _StubModel("Cyclic", size=(10, 6, 8), mm=200, core=(3, 1, 2, 2))
        m.box(meridian.PLATE, (0, 0, 0), (10, 6, 8))
        f1 = m.segment("a", (4, 4, 4), (5, 3, 4), (0, 2, 2), parent=0)
        f1.box(meridian.STEEL, (0, 0, 0), (4, 4, 4))
        f2 = m.segment("b", (4, 4, 4), (4, 2, 2), (0, 2, 2), parent=1)
        f2.box(meridian.STEEL, (0, 0, 0), (4, 4, 4))
        f1.attach["parent"] = 2
        with self.assertRaisesRegex(ValueError, "cyclic"):
            source.export(m)

        # Per-solid index budget (> 12288 indices).
        m = _StubModel("HugeSolid", size=(10, 6, 8), mm=200, core=(3, 1, 2, 2))
        tri_face = ([(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)], (0.0, 0.0, 1.0))
        m.parts["chassis", meridian.PLATE, 1].append([tri_face] * 4100)
        with self.assertRaisesRegex(ValueError, "index count"):
            source.export(m)

        # Total parser sample budget (> 2_000_000 verts + indices).
        m = _StubModel("HugeCount", size=(10, 6, 8), mm=200, core=(3, 1, 2, 2))
        heavy = [tri_face] * 1000
        m.parts["chassis", meridian.PLATE, 1] = [heavy] * 350
        with self.assertRaisesRegex(ValueError, "budget"):
            source.export(m)

    def test_large_metric_foundry_roundtrip_above_37_5m(self):
        m = Model("LargeWalker", size=(160, 40, 48), mm=250, core=(60, 4, 16, 8), base="chassis")
        m.box(meridian.PLATE, (0, 0, 0), (156, 36, 44), bevel=0.25)
        m.member("gantry", pads=2, faces=4)
        m.box(meridian.ALLOY, (120, 36, 12), (160, 40, 36))

        arm = m.segment(
            "arm",
            size=(20, 8, 8),
            at=(160, 20, 24),
            pivot=(0, 4, 4),
            parent=0,
            rot=(0, 0, 0),
        )
        arm.box(meridian.STEEL, (0, 1, 1), (20, 7, 7), bevel=0.1)

        raw = source.export(m)
        doc, _ = _unpack_glb(raw)
        mats = {n["name"]: n["matrix"] for n in doc["nodes"]}
        self.assertEqual(
            mats["F00_chassis"],
            [
                1.0, 0.0, 0.0, 0.0,
                0.0, 1.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 0.0,
                -20.0, 0.0, -6.0, 1.0,
            ],
        )
        arm_tip = _apply_gltf_matrix(mats["F01_arm"], (5.0, 1.0, 1.0))
        for a, exp in enumerate((25.0, 5.0, 0.0)):
            self.assertAlmostEqual(arm_tip[a], exp, places=5)

        frames = source.read(m, raw)
        self.assertEqual(len(frames), 2)
        plate_faces = next(f for n, _, r, f in frames[0] if n == "chassis" and r == 1)
        gantry_faces = next(f for n, _, _, f in frames[0] if n == "gantry")
        arm_faces = next(f for n, _, _, f in frames[1] if n == "arm")

        lo_plate, hi_plate = _bounds(plate_faces)
        self.assertGreater(hi_plate[0], 37.5)
        for a, exp_lo, exp_hi in zip(range(3), (0.0, 0.0, 0.0), (39.0, 9.0, 11.0)):
            self.assertAlmostEqual(lo_plate[a], exp_lo, places=4)
            self.assertAlmostEqual(hi_plate[a], exp_hi, places=4)

        lo_gantry, hi_gantry = _bounds(gantry_faces)
        self.assertAlmostEqual(lo_gantry[0], 30.0, places=4)
        self.assertAlmostEqual(hi_gantry[0], 40.0, places=4)

        lo_arm, hi_arm = _bounds(arm_faces)
        for a, exp_lo, exp_hi in zip(range(3), (0.0, 0.25, 0.25), (5.0, 1.75, 1.75)):
            self.assertAlmostEqual(lo_arm[a], exp_lo, places=4)
            self.assertAlmostEqual(hi_arm[a], exp_hi, places=4)

    def test_large_metric_boundary_and_per_frame_rejection(self):
        # Exact 128 m boundary survives roundtrip; >128 m mutated payload is rejected.
        m = _StubModel("MaxBound", size=(128, 10, 10), mm=1000, core=(2, 2, 2, 2))
        m.box(meridian.PLATE, (0, 0, 0), (128, 8, 8))
        raw = source.export(m)
        frames = source.read(m, raw)
        plate_faces = next(f for n, _, r, f in frames[0] if n == "chassis" and r == 1)
        _, hi_m = _bounds(plate_faces)
        self.assertAlmostEqual(hi_m[0], 128.0, places=5)

        doc, blob = _unpack_glb(raw)
        buf = bytearray(blob)
        prim = next(
            p for p in doc["meshes"][0]["primitives"] if p.get("extras", {}).get("role", 1) == 1
        )
        acc = doc["accessors"][prim["attributes"]["POSITION"]]
        view = doc["bufferViews"][acc["bufferView"]]
        offset = view["byteOffset"] + acc.get("byteOffset", 0)
        for i in range(acc["count"]):
            pos = offset + i * 12
            x, y, z = struct.unpack_from("<fff", buf, pos)
            struct.pack_into("<fff", buf, pos, x + 0.1, y, z)
        with self.assertRaises(ValueError):
            source.read(m, _pack_glb(doc, bytes(buf)))

        # Non-power-of-two float32 extent near 128 m (127.762 m) survives roundtrip.
        m_odd = _StubModel("NearMax", size=(254, 10, 10), mm=503, core=(2, 2, 2, 2))
        m_odd.box(meridian.PLATE, (0, 0, 0), (254, 8, 8))
        raw_odd = source.export(m_odd)
        frames_odd = source.read(m_odd, raw_odd)
        plate_odd = next(f for n, _, r, f in frames_odd[0] if n == "chassis" and r == 1)
        _, hi_odd = _bounds(plate_odd)
        self.assertAlmostEqual(hi_odd[0], 254 * 0.503, places=4)

        # Child frame vertex pushed beyond its own 5 m limit (still <40 m root and <128 m).
        m_multi = _StubModel("MultiLarge", size=(160, 40, 48), mm=250, core=(60, 4, 16, 8))
        m_multi.box(meridian.PLATE, (0, 0, 0), (156, 36, 44))
        arm = m_multi.segment("arm", size=(20, 8, 8), at=(160, 20, 24), pivot=(0, 4, 4), parent=0)
        arm.box(meridian.STEEL, (0, 1, 1), (20, 7, 7))
        raw_multi = source.export(m_multi)

        doc, blob = _unpack_glb(raw_multi)
        buf = bytearray(blob)
        arm_node = next(n for n in doc["nodes"] if n["name"] == "F01_arm")
        arm_prim = doc["meshes"][arm_node["mesh"]]["primitives"][0]
        arm_acc = doc["accessors"][arm_prim["attributes"]["POSITION"]]
        arm_view = doc["bufferViews"][arm_acc["bufferView"]]
        arm_offset = arm_view["byteOffset"] + arm_acc.get("byteOffset", 0)
        for i in range(arm_acc["count"]):
            pos = arm_offset + i * 12
            x, y, z = struct.unpack_from("<fff", buf, pos)
            struct.pack_into("<fff", buf, pos, x + 20.0, y, z)
        with self.assertRaises(ValueError):
            source.read(m_multi, _pack_glb(doc, bytes(buf)))

    def test_legacy_parse_glb_domain_guards_preserved(self):
        m = _StubModel("LegacyReject", size=(160, 40, 48), mm=250, core=(60, 4, 16, 8))
        m.box(meridian.PLATE, (0, 0, 0), (156, 36, 44))
        raw = source.export(m)
        reg = source.registration(m)

        # Legacy registered caller without explicit domain_bounds stays capped at 16.383 m.
        with self.assertRaisesRegex(ValueError, "16.383"):
            mesh.parse_glb(raw, registration=reg)

        # Plain unregistered Studio GLB >16.383 m remains rejected and cannot opt into large domain.
        doc, blob = _unpack_glb(raw)
        del doc["nodes"][0]["matrix"]
        doc["asset"]["extras"].pop("registration", None)
        plain_raw = _pack_glb(doc, blob)
        with self.assertRaisesRegex(ValueError, "16.383"):
            mesh.parse_glb(plain_raw)
        with self.assertRaisesRegex(ValueError, "registration"):
            mesh.parse_glb(plain_raw, domain_bounds=[(40.0, 10.0, 12.0)])

        # Invalid explicit domain_bounds values are rejected.
        for bad_bounds in (
            [(128.1, 10.0, 12.0)],
            [(0.0, 10.0, 12.0)],
            [(-1.0, 10.0, 12.0)],
            [(float("nan"), 10.0, 12.0)],
            [(float("inf"), 10.0, 12.0)],
            [(True, 10.0, 12.0)],
            [(40.0, 10.0)],
            [(40.0, 10.0, 12.0), (5.0, 2.0, 2.0)],
            "invalid",
        ):
            with self.assertRaises(ValueError):
                mesh.parse_glb(raw, registration=reg, domain_bounds=bad_bounds)


if __name__ == "__main__":
    unittest.main()
