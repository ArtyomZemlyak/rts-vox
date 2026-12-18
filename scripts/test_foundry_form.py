"""Unit tests for the foundry.form art authoring API."""

from __future__ import annotations

import sys
import unittest
from collections import defaultdict
from math import pi
from pathlib import Path

SCRIPTS_DIR = str(Path(__file__).resolve().parent)
if SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, SCRIPTS_DIR)

import meridian
from foundry import Frame
from foundry.form import Model
from meridian import (
    ALLOY,
    COPPER,
    CORE,
    DISPLAY,
    ENERGY,
    GLASS,
    GRAPHITE,
    IVORY,
    OPTIC,
    ORANGE,
    PLATE,
    RUBBER,
    SLATE,
    STEEL,
)


def _cube_faces(
    lo: tuple[float, float, float], hi: tuple[float, float, float]
) -> list[list[tuple[float, float, float]]]:
    x0, y0, z0 = lo
    x1, y1, z1 = hi
    return [
        [(x0, y0, z0), (x0, y0, z1), (x0, y1, z1), (x0, y1, z0)],
        [(x1, y0, z0), (x1, y1, z0), (x1, y1, z1), (x1, y0, z1)],
        [(x0, y0, z0), (x1, y0, z0), (x1, y0, z1), (x0, y0, z1)],
        [(x0, y1, z0), (x0, y1, z1), (x1, y1, z1), (x1, y1, z0)],
        [(x0, y0, z0), (x0, y1, z0), (x1, y1, z0), (x1, y0, z0)],
        [(x0, y0, z1), (x1, y0, z1), (x1, y1, z1), (x0, y1, z1)],
    ]


def build_strider_rig() -> Model:
    """Build an original bipedal strider rig exercising the full API surface."""
    m = Model(
        "strider",
        size=(16, 14, 14),
        mm=200,
        core=(6, 2, 5, 2),
        split=8,
        base="chassis",
        release=True,
    )
    m.fuel = (4, 2, 6)

    # Enclose the core in lower chassis armour with hollow internal bay.
    m.box(STEEL, (3.0, 1.0, 3.0), (12.0, 2.0, 11.0), bevel=0.12, cut=0.4, label="floor")
    m.box(PLATE, (3.0, 2.0, 3.0), (5.2, 6.5, 11.0), bevel=0.1, label="aft_bulkhead")
    m.box(PLATE, (9.0, 2.0, 3.0), (12.5, 7.0, 11.0), bevel=0.15, cut=0.5, label="glacis")
    m.box(SLATE, (4.5, 2.0, 3.0), (9.5, 7.0, 4.4), bevel=0.08, label="port_wall")
    m.box(SLATE, (4.5, 2.0, 9.6), (9.5, 7.0, 11.0), bevel=0.08, label="stbd_wall")
    m.box(ALLOY, (4.0, 6.8, 3.6), (11.2, 8.0, 10.4), bevel=0.08, label="deck_collar")

    # Internal reactor drive module (role=3) and coolant conduit.
    m.role = 3
    m.box(COPPER, (5.2, 4.2, 5.0), (8.6, 6.2, 9.0), bevel=0.1, label="drive_block")
    m.tube(ENERGY, (5.5, 5.2, 4.6), (8.5, 5.2, 4.6), radius=0.22, sides=8)
    m.role = 1

    # Rotating turret deck resting squarely on y=split=8.
    m.member("turret_cap", parent="chassis", pads=2, faces=6, hold=4)
    m.cylinder(PLATE, 1, 8.0, 11.2, 7.0, 7.5, 3.6, sides=12, bevel=0.14, label="turret_drum")
    m.arc(ORANGE, 7.5, 9.5, 4.0, 10.0, 2.2, 3.1, -0.4, 0.4, bevel=0.08)
    m.role = 5
    m.box(OPTIC, (10.2, 10.4, 6.0), (11.4, 11.3, 8.0), bevel=0.04, label="rangefinder")
    m.box(DISPLAY, (10.3, 10.5, 6.2), (11.5, 11.1, 7.8), label="optic_lens")
    m.role = 1
    m.bolt(1, 11.2, 1, 7.0, 7.5, r=0.16, mat=ALLOY)

    # Detachable side pauldrons with redundant structural link.
    m.member("pauldron_l", parent="chassis", pads=2, faces=4)
    m.extrusion(
        IVORY,
        2,
        1.2,
        3.2,
        [(4.5, 3.5), (10.5, 3.5), (9.5, 7.2), (5.5, 7.2)],
        bevel=0.12,
        label="pauldron_l_plate",
    )
    m.member("pauldron_r", parent="chassis", pads=2, faces=4)
    m.extrusion(
        IVORY,
        2,
        10.8,
        12.8,
        [(4.5, 3.5), (10.5, 3.5), (9.5, 7.2), (5.5, 7.2)],
        bevel=0.12,
        label="pauldron_r_plate",
    )
    m.member("aft_rack", parent="pauldron_l", pads=1, faces=4, hold=2)
    m.box(GRAPHITE, (1.5, 3.5, 3.0), (3.4, 6.8, 11.0), bevel=0.1, label="pack_frame")
    m.link("pauldron_r", "aft_rack", pads=1, faces=4, hold=2)

    # Reselect chassis to attach a forward wedge via raw convex add().
    m.member("chassis")
    p0, p1, p2, p3 = (12.5, 2.0, 5.5), (14.5, 2.0, 7.0), (12.5, 2.0, 8.5), (12.5, 4.5, 7.0)
    m.add(
        GLASS,
        [[p0, p1, p2], [p0, p1, p3], [p1, p2, p3], [p2, p0, p3]],
        "nose_prism",
    )

    # Turret-mounted articulated autocannon segment.
    gun = m.segment(
        "cannon",
        size=(12, 4, 4),
        at=(10, 9, 5),
        pivot=(1, 2, 2),
        parent=0,
        rot=(0, 0, -1024),
        turret=True,
        pads=2,
        faces=6,
        hold=5,
    )
    gun.box(GRAPHITE, (0.2, 0.8, 0.8), (4.2, 3.2, 3.2), bevel=0.1, label="breech_shroud")
    gun.role = 4
    gun.box(STEEL, (1.0, 1.1, 1.1), (4.5, 2.9, 2.9), bevel=0.05, label="receiver")
    gun.cylinder(ALLOY, 0, 4.5, 11.8, 2.0, 2.0, 0.48, sides=10, bevel=0.04, label="barrel_tube")
    gun.role = 1
    gun.barrel((4, 1, 1), (11, 3, 3), axis=0)

    # Two articulated walker legs with distinct animation parent and mechanical carrier.
    for side_idx, (tag, z_at, z_anchor, phase) in enumerate(
        (("l", 1, 2, 0), ("r", 11, 12, 50))
    ):
        thigh = m.segment(
            f"thigh_{tag}",
            size=(4, 7, 3),
            at=(6, -1, z_at),
            pivot=(2, 6, 1),
            parent=0,
            rot=(0, 0, 0),
            drive=True,
        )
        thigh.box(PLATE, (0.5, 0.5, 0.3), (3.5, 6.6, 2.7), bevel=0.1, label="thigh_beam")

        knee_ball = m.segment(
            f"knee_{tag}",
            size=(3, 3, 3),
            at=(2, 0, 1),
            pivot=(1, 1, 1),
            parent=thigh.index,
            carrier=thigh.index,
        )
        knee_ball.cylinder(ALLOY, 2, 0.2, 2.8, 1.5, 1.5, 1.1, sides=10, label="knee_drum")

        shin = m.segment(
            f"shin_{tag}",
            size=(4, 7, 3),
            at=(2, 0, 1),
            pivot=(2, 6, 1),
            parent=thigh.index,
            carrier=knee_ball.index,
            drive=True,
        )
        shin.box(SLATE, (0.6, 0.4, 0.4), (3.4, 6.5, 2.6), bevel=0.08, label="shin_strut")

        ankle_ball = m.segment(
            f"ankle_{tag}",
            size=(3, 3, 3),
            at=(2, 0, 1),
            pivot=(1, 1, 1),
            parent=shin.index,
            carrier=shin.index,
        )
        ankle_ball.cylinder(STEEL, 2, 0.3, 2.7, 1.5, 1.5, 0.9, sides=8, label="ankle_drum")

        foot = m.segment(
            f"foot_{tag}",
            size=(6, 3, 4),
            at=(2, 0, 1),
            pivot=(3, 2, 2),
            parent=shin.index,
            carrier=ankle_ball.index,
            drive=True,
        )
        foot.box(RUBBER, (0.2, 0.0, 0.2), (5.8, 1.2, 3.8), bevel=0.08, label="sole")
        foot.box(PLATE, (1.0, 1.2, 0.6), (5.0, 2.8, 3.4), bevel=0.1, label="toe_cap")

        m.leg(
            hip=(8, 6, z_anchor),
            knee=(9, 3, z_anchor),
            ankle=(8, 0, z_anchor),
            thigh=thigh.index,
            shin=shin.index,
            foot=foot.index,
            support=side_idx,
            knee_ball=knee_ball.index,
            ankle_ball=ankle_ball.index,
            phase=phase,
        )
        assert side_idx in (0, 1)

    return m


class FoundryFormPositiveTests(unittest.TestCase):
    def test_walker_rig_positive(self) -> None:
        m = build_strider_rig()
        self.assertIs(m.validate(), m)

        self.assertIsInstance(m, Frame)
        self.assertIsInstance(m, meridian.Model)
        self.assertEqual(m.kind, "strider")
        self.assertEqual(m.size, (16, 14, 14))
        self.assertEqual(m.index, 0)
        self.assertEqual(m.mm, 200)
        self.assertEqual(m.split, 8)
        self.assertEqual(m.base, "chassis")
        self.assertTrue(m.release)
        self.assertIsNone(m.attach)
        self.assertEqual(m.core, (6, 2, 5, 2))
        self.assertEqual(m.fuel, (4, 2, 6))
        self.assertEqual(m.wheel_radius, 0)
        self.assertFalse(m.rear_trailer)
        self.assertIsInstance(m.parts, defaultdict)
        self.assertEqual(len(m.parts["chassis", CORE, 2]), 1)
        self.assertEqual(
            m.names,
            ["chassis", "turret_cap", "pauldron_l", "pauldron_r", "aft_rack"],
        )
        self.assertEqual(m.rigid, "chassis")
        self.assertEqual(m.role, 1)
        self.assertEqual(len(m.links), 5)
        self.assertEqual(len(m.frames), 12)
        self.assertIs(m.frames[0], m)

        cannon = m.frames[1]
        self.assertEqual(cannon.index, 1)
        self.assertEqual(cannon.base, "cannon")
        self.assertEqual(cannon.mm, 200)
        self.assertEqual(cannon.split, 0)
        self.assertTrue(cannon.release)
        self.assertEqual(cannon.names, ["cannon"])
        self.assertEqual(cannon.drive, [])
        self.assertEqual(cannon.barrels, [((4, 1, 1), (11, 3, 3), 0)])
        self.assertEqual(
            cannon.attach,
            {
                "at": (10, 9, 5),
                "pivot": (1, 2, 2),
                "parent": 0,
                "rot": (0, 0, -1024),
                "turret": True,
                "carrier": 0,
                "pads": 2,
                "faces": 6,
                "hold": 5,
            },
        )

        # Verify legs and carrier resolution.
        self.assertEqual(len(m.legs), 2)
        leg0, leg1 = m.legs
        self.assertEqual(leg0["hip"], (8, 6, 2))
        self.assertEqual(leg0["knee"], (9, 3, 2))
        self.assertEqual(leg0["ankle"], (8, 0, 2))
        self.assertEqual(leg0["thigh"], 2)
        self.assertEqual(leg0["knee_ball"], 3)
        self.assertEqual(leg0["shin"], 4)
        self.assertEqual(leg0["ankle_ball"], 5)
        self.assertEqual(leg0["foot"], 6)
        self.assertEqual(leg0["support"], 0)
        self.assertEqual(leg0["phase"], 0)
        self.assertEqual(leg1["support"], 1)
        self.assertEqual(leg1["phase"], 50)

        shin_l = m.frames[4]
        self.assertEqual(shin_l.attach["parent"], 2)
        self.assertEqual(shin_l.attach["carrier"], 3)
        self.assertEqual(shin_l.drive, ["shin_l"])

    def test_wheeled_rover_with_trailer_and_forward_links(self) -> None:
        m = Model(
            "hauler",
            size=(14, 8, 10),
            mm=250,
            core=(5, 2, 4, 2),
            split=0,
            base="hull",
            release=False,
        )
        m.wheel_radius = 2
        m.rear_trailer = True
        m.box(PLATE, (2.0, 1.0, 2.0), (12.0, 6.0, 8.0), bevel=0.1, label="hull_box")

        # Forward link to a member declared later is resolved cleanly at validate().
        m.link("hull", "bumper", pads=2, faces=4, hold=3)
        m.member("bumper", parent="fender_l", pads=1, faces=4)
        m.member("fender_l", parent="hull", pads=2, faces=4, drive=True)
        m.box(STEEL, (12.0, 1.2, 2.5), (13.6, 3.0, 7.5), label="front_bumper")

        # Reselect drive member without clearing its drive registration.
        m.member("fender_l")
        self.assertEqual(m.drive, ["fender_l"])
        # Mark base as drive on reselect.
        m.member("hull", drive=True)
        self.assertEqual(m.drive, ["fender_l", "hull"])

        wheel = m.segment(
            "wheel_fl",
            size=(4, 4, 2),
            at=(10, -1, -1),
            pivot=(2, 2, 1),
            parent=0,
            rot=(65536, -65536, 0),
            drive=True,
        )
        wheel.cylinder(RUBBER, 2, 0.1, 1.9, 2.0, 2.0, 1.8, sides=12, bevel=0.12)
        self.assertIs(m.validate(), m)
        self.assertFalse(m.release)
        self.assertTrue(wheel.release)
        self.assertEqual(wheel.drive, ["wheel_fl"])

    def test_tight_bevels_rotated_thin_profiles_and_all_axes(self) -> None:
        m = Model("probe", size=(10, 10, 10), core=(4, 4, 4, 2))
        # Very thin rotated arc with large requested bevel must stay convex and valid.
        m.arc(PLATE, 5.0, 5.0, 1.0, 2.0, 2.0, 2.22, 0.3, 1.1, bevel=0.5)
        # Acute convex triangle extrusion with large requested bevel.
        m.extrusion(
            ALLOY,
            0,
            1.0,
            2.5,
            [(1.0, 1.0), (8.0, 1.5), (1.4, 2.4)],
            bevel=0.8,
            label="acute_fin",
        )
        # Cylinders along all three axes touching exact volume boundaries.
        m.cylinder(STEEL, 0, 0.0, 2.0, 5.0, 5.0, 1.0, sides=8, bevel=0.3)
        m.cylinder(STEEL, 1, 0.0, 2.0, 5.0, 5.0, 1.0, sides=8, bevel=0.3)
        m.cylinder(STEEL, 2, 0.0, 2.0, 5.0, 5.0, 1.0, sides=8, bevel=0.3)
        # Diagonal tube and raw add with reversed face windings.
        m.tube(COPPER, (1.5, 1.5, 1.5), (8.5, 8.5, 8.5), radius=0.3, sides=6)
        faces = [list(reversed(f)) for f in _cube_faces((0.0, 0.0, 0.0), (1.0, 1.0, 1.0))]
        m.add(SLATE, faces, "reversed_cube")
        self.assertIs(m.validate(), m)

    def test_barrel_axes_and_twin_rails_connected_by_breech(self) -> None:
        m = Model("turret_rig", size=(10, 10, 10), core=(1, 1, 1, 2))
        m.role = 4
        # Twin rails along X connected by a shared role=4 breech.
        m.box(STEEL, (2.0, 5.1, 5.1), (3.5, 5.9, 5.9), label="breech")
        m.box(ALLOY, (3.5, 5.1, 5.1), (9.0, 5.4, 5.4), label="rail_lo")
        m.box(ALLOY, (3.5, 5.6, 5.6), (9.0, 5.9, 5.9), label="rail_hi")
        # Vertical mortar along Y and lateral launcher along Z.
        m.cylinder(STEEL, 1, 4.0, 9.0, 2.5, 7.5, 0.4, sides=10, label="mortar")
        m.cylinder(STEEL, 2, 4.0, 9.0, 7.5, 2.5, 0.4, sides=10, label="pod")
        m.role = 1

        m.barrel((3, 5, 5), (9, 6, 6), axis=0)
        m.barrel((7, 4, 2), (8, 9, 3), axis=1)
        m.barrel((7, 2, 4), (8, 3, 9), axis=2)
        self.assertIs(m.validate(), m)

    def test_overlapping_and_empty_members_allowed(self) -> None:
        m = Model("shell", size=(10, 10, 10), core=(4, 4, 4, 2))
        # Overlapping armour surfaces and an empty member with no contact check.
        m.box(PLATE, (1.0, 1.0, 1.0), (5.0, 5.0, 5.0), label="plate_a")
        m.box(PLATE, (3.0, 1.0, 1.0), (7.0, 5.0, 5.0), label="plate_b")
        m.member("detached_empty_panel")
        seg = m.segment("empty_seg", (3, 3, 3), at=(10, 10, 10), pivot=(0, 0, 0))
        self.assertEqual(seg.index, 1)
        self.assertIs(m.validate(), m)

    def test_leg_gait_channels_signed_anchors_and_frame_cap(self) -> None:
        m = Model("quad", size=(12, 8, 10), core=(4, 2, 4, 2))
        # Gait channels 0..3 with front-facing signed anchors moderately outside root.
        specs = (
            ("fl", (9, 4, -1), (11, 1, -2), (9, -3, -2), 0, 0),
            ("fr", (9, 4, 11), (11, 1, 12), (9, -3, 12), 1, 25),
            ("rl", (3, 4, -1), (5, 1, -2), (3, -3, -2), 2, 50),
            ("rr", (3, 4, 11), (5, 1, 12), (3, -3, 12), 3, 99),
        )
        for tag, hip, knee, ankle, support, phase in specs:
            thigh = m.segment(f"t_{tag}", (3, 4, 3), at=(hip[0], 0, hip[2]), pivot=(1, 3, 1))
            shin = m.segment(f"s_{tag}", (3, 4, 3), at=(1, 0, 1), pivot=(1, 3, 1), parent=thigh)
            foot = m.segment(f"f_{tag}", (4, 2, 3), at=(1, 0, 1), pivot=(2, 1, 1), parent=shin)
            m.leg(hip, knee, ankle, thigh, shin, foot, support=support, phase=phase)
        self.assertIs(m.validate(), m)
        self.assertEqual([leg["support"] for leg in m.legs], [0, 1, 2, 3])
        self.assertEqual([leg["phase"] for leg in m.legs], [0, 25, 50, 99])
        self.assertEqual(m.legs[0]["ankle"], (9, -3, -2))

        # Exact 64-frame cap (root + 63 segments) is valid; 65th frame is rejected.
        cap = Model("cap", size=(8, 8, 8), core=(3, 3, 3, 2))
        for i in range(63):
            cap.segment(f"seg_{i}", (2, 2, 2), at=(0, 0, 0), pivot=(1, 1, 1))
        self.assertEqual(len(cap.frames), 64)
        self.assertIs(cap.validate(), cap)
        with self.assertRaises(ValueError):
            cap.segment("overflow", (2, 2, 2), at=(0, 0, 0), pivot=(1, 1, 1))
        cap.frames.append(cap.frames[-1])
        with self.assertRaises(ValueError):
            cap.validate()

    def test_forward_carrier_late_binder_and_walker04_layout(self) -> None:
        # Chained forward carriers bound with Frame objects and integer IDs.
        m = Model("walker04", size=(10, 10, 10), core=(4, 4, 4, 2))
        arm_indices = (11, 15, 19, 23)
        carrier_indices = (27, 28, 29, 30)
        segs: dict[int, Frame] = {}
        for idx in range(1, 31):
            if idx in (12, 13, 14, 16, 17, 18, 20, 21, 22, 24, 25, 26):
                parent = idx - 1
            else:
                parent = 0
            segs[idx] = m.segment(
                f"seg_{idx}",
                (2, 2, 2),
                at=(1, 1, 1),
                pivot=(0, 0, 0),
                parent=parent,
            )

        # Bind upper arms 11,15,19,23 to later physical carrier frames 27,28,29,30.
        m.carry(segs[11], segs[27])
        m.carry(segs[15], 28)
        m.carry(19, segs[29])
        m.carry(23, 30)

        self.assertIs(m.validate(), m)
        self.assertEqual(len(m.frames), 31)
        for arm_id, carrier_id in zip(arm_indices, carrier_indices):
            attach = m.frames[arm_id].attach
            assert attach is not None
            self.assertEqual(attach["parent"], 0)
            self.assertEqual(attach["carrier"], carrier_id)

        # Multi-hop forward carrier chain (1 -> 2 -> 3 -> 0) and rebinding back to root 0.
        chain = Model("chain", size=(8, 8, 8), core=(3, 3, 3, 2))
        f1 = chain.segment("f1", (2, 2, 2), at=(0, 0, 0), pivot=(0, 0, 0), parent=0)
        f2 = chain.segment("f2", (2, 2, 2), at=(0, 0, 0), pivot=(0, 0, 0), parent=0)
        f3 = chain.segment("f3", (2, 2, 2), at=(0, 0, 0), pivot=(0, 0, 0), parent=0)
        chain.carry(f1, f2)
        chain.carry(f2, f3)
        self.assertIs(chain.validate(), chain)
        self.assertEqual(f1.attach["carrier"], 2)
        self.assertEqual(f2.attach["carrier"], 3)
        chain.carry(f1, 0)
        self.assertEqual(f1.attach["carrier"], 0)
        self.assertIs(chain.validate(), chain)


class FoundryFormNegativeTests(unittest.TestCase):
    def test_invalid_dimensions_and_integer_bounds(self) -> None:
        with self.assertRaises(ValueError):
            Model("bad", size=(255, 8, 8), core=(1, 1, 1, 1))
        with self.assertRaises(ValueError):
            Model("bad", size=(0, 8, 8), core=(0, 1, 1, 1))
        with self.assertRaises(TypeError):
            Model("bad", size=(True, 8, 8), core=(0, 1, 1, 1))
        with self.assertRaises(ValueError):
            Model("bad", size=(8, 8, 8), mm=0, core=(1, 1, 1, 1))
        with self.assertRaises(ValueError):
            Model("bad", size=(8, 8, 8))
        with self.assertRaises(ValueError):
            Model("bad", size=(8, 8, 8), core=(7, 1, 1, 2))
        with self.assertRaises(ValueError):
            Model("bad", size=(8, 8, 8), core=(2, 3, 2, 2), split=4)
        with self.assertRaises(ValueError):
            Model("bad", size=(8, 8, 8), core=(2, 1, 2, 2), split=8)

        m = Model("ok", size=(8, 8, 8), core=(2, 2, 2, 2))
        with self.assertRaises(ValueError):
            m.segment("s", (3, 3, 3), at=(32768, 0, 0), pivot=(1, 1, 1))
        with self.assertRaises(ValueError):
            m.segment("s", (3, 3, 3), at=(-32769, 0, 0), pivot=(1, 1, 1))
        with self.assertRaises(ValueError):
            m.segment("s", (3, 3, 3), at=(0, 0, 0), pivot=(4, 1, 1))
        with self.assertRaises(ValueError):
            m.segment("s", (3, 3, 3), at=(0, 0, 0), pivot=(1, 1, 1), rot=(65537, 0, 0))
        with self.assertRaises(ValueError):
            m.segment("s", (3, 3, 3), at=(0, 0, 0), pivot=(1, 1, 1), rot=(-65537, 0, 0))

        m.fuel = (8, 0, 0)
        with self.assertRaises(ValueError):
            m.validate()
        m.fuel = None

        m.wheel_radius = 256
        with self.assertRaises(ValueError):
            m.validate()
        m.wheel_radius = 0

        m.rear_trailer = 1  # type: ignore[assignment]
        with self.assertRaises(TypeError):
            m.validate()

    def test_geometry_clipping_convexity_closedness_and_bevels(self) -> None:
        m = Model("geo", size=(8, 8, 8), core=(3, 3, 3, 2))

        # Clipping outside [0, size].
        with self.assertRaises(ValueError):
            m.box(PLATE, (-0.1, 1.0, 1.0), (2.0, 2.0, 2.0))
        with self.assertRaises(ValueError):
            m.box(PLATE, (6.0, 1.0, 1.0), (8.05, 2.0, 2.0))
        # Tube along X centered in YZ is valid: flat cap at x=0.2 does not extend in X.
        m.tube(STEEL, (0.2, 4.0, 4.0), (4.0, 4.0, 4.0), radius=0.5)
        self.assertIs(m.validate(), m)
        # Oriented tubes whose radial cap or endpoint crosses x=0 must be rejected.
        with self.assertRaises(ValueError):
            m.tube(STEEL, (0.2, 1.0, 4.0), (0.2, 5.0, 4.0), radius=0.5)
        with self.assertRaises(ValueError):
            m.tube(STEEL, (0.2, 2.0, 4.0), (2.0, 6.0, 4.0), radius=0.5)
        with self.assertRaises(ValueError):
            m.tube(STEEL, (-0.1, 4.0, 4.0), (4.0, 4.0, 4.0), radius=0.5)

        # Negative bevel / cut and bad arc.
        with self.assertRaises(ValueError):
            m.box(PLATE, (1.0, 1.0, 1.0), (3.0, 3.0, 3.0), bevel=-0.1)
        with self.assertRaises(ValueError):
            m.box(PLATE, (1.0, 1.0, 1.0), (3.0, 3.0, 3.0), cut=-0.1)
        with self.assertRaises(ValueError):
            m.arc(PLATE, 4.0, 4.0, 1.0, 2.0, 0.0, 1.5, 0.0, 1.0)
        with self.assertRaises(ValueError):
            m.arc(PLATE, 4.0, 4.0, 1.0, 2.0, 1.0, 1.5, 0.0, pi)

        # Concave extrusion outline.
        concave = [(1.0, 1.0), (5.0, 1.0), (3.0, 2.5), (5.0, 5.0), (1.0, 5.0)]
        with self.assertRaises(ValueError):
            m.extrusion(PLATE, 1, 1.0, 2.0, concave, label="concave")

        # Open shell (5 of 6 cube faces) rejected by add().
        open_cube = _cube_faces((1.0, 1.0, 1.0), (2.5, 2.5, 2.5))[:-1]
        with self.assertRaises(ValueError):
            m.add(PLATE, open_cube, "open_cube")

        # Non-planar quad rejected by add().
        warped = _cube_faces((1.0, 1.0, 1.0), (2.5, 2.5, 2.5))
        warped[0][0] = (1.2, 1.0, 1.0)
        with self.assertRaises(ValueError):
            m.add(PLATE, warped, "warped_cube")

        # Invalid material, role, or unregistered rigid member.
        with self.assertRaises(ValueError):
            m.box(0, (1.0, 1.0, 1.0), (2.0, 2.0, 2.0))
        with self.assertRaises(ValueError):
            m.box(15, (1.0, 1.0, 1.0), (2.0, 2.0, 2.0))
        m.role = 6
        with self.assertRaises(ValueError):
            m.box(PLATE, (1.0, 1.0, 1.0), (2.0, 2.0, 2.0))
        m.role = 1
        m.rigid = "unregistered"
        with self.assertRaises(ValueError):
            m.box(PLATE, (1.0, 1.0, 1.0), (2.0, 2.0, 2.0))

    def test_invalid_links_members_and_hierarchy(self) -> None:
        m = Model("links", size=(8, 8, 8), core=(3, 3, 3, 2))
        m.member("arm", pads=2, faces=4, hold=4)
        with self.assertRaises(ValueError):
            m.member("arm", parent="chassis")
        with self.assertRaises(ValueError):
            m.member("bad_hold", pads=2, faces=4, hold=9)
        with self.assertRaises(ValueError):
            m.member("zero_hold", pads=2, faces=4, hold=0)
        with self.assertRaises(ValueError):
            m.link("arm", "arm")
        with self.assertRaises(ValueError):
            m.link("chassis", "arm")

        # Unknown link endpoint caught at final validate().
        m.link("arm", "ghost_panel")
        with self.assertRaises(ValueError):
            m.validate()
        m.links.pop()

        # Detached mutual-parent cycle caught at validate().
        m.member("loop_a", parent="loop_b")
        m.member("loop_b", parent="loop_a")
        with self.assertRaises(ValueError):
            m.validate()

        # Forward parent/carrier references, cycles, and split mutation caught at validate().
        m2 = Model("hier", size=(8, 8, 8), core=(3, 3, 3, 2))
        s1 = m2.segment("s1", (3, 3, 3), at=(0, 0, 0), pivot=(1, 1, 1), parent=0)
        s2 = m2.segment("s2", (3, 3, 3), at=(0, 0, 0), pivot=(1, 1, 1), parent=s1.index)

        # Acyclic forward parent reference (s1 -> s2 -> 0) must be rejected.
        s1.attach["parent"] = s2.index
        s2.attach["parent"] = 0
        with self.assertRaises(ValueError):
            m2.validate()
        s1.attach["parent"] = s1.index
        with self.assertRaises(ValueError):
            m2.validate()
        s1.attach["parent"] = 0
        s2.attach["parent"] = s1.index

        # Acyclic forward carrier reference (s1 -> s2 -> 0) is allowed via carry() and validate().
        s2.attach["carrier"] = 0
        m2.carry(s1, s2)
        self.assertIs(m2.validate(), m2)

        # carry() rejects root child, unknown/foreign frames, bools, self, and cycles without corrupting state.
        other = Model("other", size=(8, 8, 8), core=(3, 3, 3, 2))
        other_seg = other.segment("os", (2, 2, 2), at=(0, 0, 0), pivot=(0, 0, 0))
        with self.assertRaises(ValueError):
            m2.carry(0, s1)
        with self.assertRaises(ValueError):
            m2.carry(m2, s1)
        with self.assertRaises(ValueError):
            m2.carry(99, s1)
        with self.assertRaises(ValueError):
            m2.carry(s1, 99)
        with self.assertRaises(ValueError):
            m2.carry(other_seg, s1)
        with self.assertRaises(ValueError):
            m2.carry(s1, other_seg)
        with self.assertRaises(TypeError):
            m2.carry(True, s2)
        with self.assertRaises(TypeError):
            m2.carry(s1, False)
        with self.assertRaises(ValueError):
            m2.carry(s1, s1)
        with self.assertRaises(ValueError):
            m2.carry(s2, s1)
        self.assertEqual(s2.attach["carrier"], 0)
        self.assertIs(m2.validate(), m2)

        # 3-node carrier cycle rejected cleanly by carry() and direct mutation rejected by validate().
        s3 = m2.segment("s3", (3, 3, 3), at=(0, 0, 0), pivot=(1, 1, 1), parent=0)
        m2.carry(s2, s3)
        with self.assertRaises(ValueError):
            m2.carry(s3, s1)
        self.assertEqual(s3.attach["carrier"], 0)
        self.assertIs(m2.validate(), m2)

        s3.attach["carrier"] = s1.index
        with self.assertRaises(ValueError):
            m2.validate()
        s3.attach["carrier"] = 0
        s1.attach["carrier"] = s1.index
        with self.assertRaises(ValueError):
            m2.validate()
        s1.attach["carrier"] = 99
        with self.assertRaises(ValueError):
            m2.validate()
        s1.attach["carrier"] = 0
        s2.attach["carrier"] = s1.index
        self.assertIs(m2.validate(), m2)

        s1.split = 1
        with self.assertRaises(ValueError):
            m2.validate()

    def test_invalid_barrels(self) -> None:
        # Missing role=4 (only role=1 armour present).
        m1 = Model("b1", size=(10, 6, 6), core=(1, 1, 1, 2))
        m1.box(STEEL, (4.0, 2.0, 2.0), (9.0, 3.0, 3.0))
        m1.barrel((4, 2, 2), (9, 3, 3), axis=0)
        with self.assertRaises(ValueError):
            m1.validate()

        # Barrel extends beyond role=4 geometry.
        m2 = Model("b2", size=(10, 6, 6), core=(1, 1, 1, 2))
        m2.role = 4
        m2.box(STEEL, (4.0, 2.0, 2.0), (7.0, 3.0, 3.0))
        m2.role = 1
        m2.barrel((4, 2, 2), (9, 3, 3), axis=0)
        with self.assertRaises(ValueError):
            m2.validate()

        # Disconnected role=4 chunks with air gap inside barrel.
        m3 = Model("b3", size=(10, 6, 6), core=(1, 1, 1, 2))
        m3.role = 4
        m3.box(STEEL, (4.0, 2.0, 2.0), (5.4, 3.0, 3.0))
        m3.box(STEEL, (5.8, 2.0, 2.0), (9.0, 3.0, 3.0))
        m3.role = 1
        m3.barrel((4, 2, 2), (9, 3, 3), axis=0)
        with self.assertRaises(ValueError):
            m3.validate()

        # Invalid barrel bounds.
        with self.assertRaises(ValueError):
            m3.barrel((5, 2, 2), (5, 3, 3), axis=0)
        with self.assertRaises(ValueError):
            m3.barrel((4, 2, 2), (11, 3, 3), axis=0)

    def test_invalid_legs(self) -> None:
        m = Model("walker", size=(10, 10, 10), core=(4, 4, 4, 2))
        t = m.segment("thigh", (3, 4, 3), at=(4, 0, 1), pivot=(1, 3, 1))
        s = m.segment("shin", (3, 4, 3), at=(1, 0, 1), pivot=(1, 3, 1), parent=t.index)
        f = m.segment("foot", (4, 2, 3), at=(1, 0, 1), pivot=(2, 1, 1), parent=s.index)

        # Root frame ID 0 is not a 1-based leg segment.
        with self.assertRaises(ValueError):
            m.leg((5, 6, 2), (6, 3, 2), (5, 0, 2), 0, s.index, f.index, support=0)
        # Reused segment ID within a single leg.
        with self.assertRaises(ValueError):
            m.leg((5, 6, 2), (6, 3, 2), (5, 0, 2), t.index, t.index, f.index, support=0)
        # Degenerate joint coordinates (hip==knee, knee==ankle, hip==ankle).
        with self.assertRaises(ValueError):
            m.leg((5, 3, 2), (5, 3, 2), (5, 0, 2), t.index, s.index, f.index, support=0)
        with self.assertRaises(ValueError):
            m.leg((5, 6, 2), (6, 3, 2), (6, 3, 2), t.index, s.index, f.index, support=0)
        with self.assertRaises(ValueError):
            m.leg((5, 6, 2), (6, 3, 2), (5, 6, 2), t.index, s.index, f.index, support=0)
        # Anchor outside signed i16 range.
        with self.assertRaises(ValueError):
            m.leg((5, 6, 2), (6, 3, 2), (5, -32769, 2), t.index, s.index, f.index, support=0)
        with self.assertRaises(ValueError):
            m.leg((32768, 6, 2), (6, 3, 2), (5, -2, 2), t.index, s.index, f.index, support=0)
        # Out-of-range gait support channel (0..3) and phase (0..99).
        with self.assertRaises(ValueError):
            m.leg((5, 6, 2), (6, 3, 2), (5, 0, 2), t.index, s.index, f.index, support=-1)
        with self.assertRaises(ValueError):
            m.leg((5, 6, 2), (6, 3, 2), (5, 0, 2), t.index, s.index, f.index, support=4)
        with self.assertRaises(ValueError):
            m.leg((5, 6, 2), (6, 3, 2), (5, 0, 2), t.index, s.index, f.index, support=2, phase=-1)
        with self.assertRaises(ValueError):
            m.leg((5, 6, 2), (6, 3, 2), (5, 0, 2), t.index, s.index, f.index, support=2, phase=100)

        # Duplicate segment reuse across two legs.
        m.leg((5, 6, 2), (6, 3, 2), (5, -2, 2), t.index, s.index, f.index, support=0, phase=0)
        t2 = m.segment("thigh2", (3, 4, 3), at=(4, 0, 7), pivot=(1, 3, 1))
        s2 = m.segment("shin2", (3, 4, 3), at=(1, 0, 1), pivot=(1, 3, 1), parent=t2.index)
        with self.assertRaises(ValueError):
            m.leg((5, 6, 8), (6, 3, 8), (5, -2, 8), t2.index, s2.index, f.index, support=1, phase=50)

        # Mutated leg fields caught at validate().
        m.legs[0]["support"] = 4
        with self.assertRaises(ValueError):
            m.validate()
        m.legs[0]["support"] = 0
        m.legs[0]["phase"] = 100
        with self.assertRaises(ValueError):
            m.validate()
        m.legs[0]["phase"] = 0
        m.legs[0]["ankle"] = (5, -32769, 2)
        with self.assertRaises(ValueError):
            m.validate()


if __name__ == "__main__":
    unittest.main()
