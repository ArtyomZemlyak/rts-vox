"""Unit and stress tests for scripts/foundry/bonds.py."""

import random
import sys
import time
import unittest
from pathlib import Path
from types import SimpleNamespace

_SCRIPTS_DIR = str(Path(__file__).resolve().parent)
if _SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, _SCRIPTS_DIR)

from foundry.bonds import bind


def _make_frame(
    size,
    names,
    links=(),
    base=None,
    drive=(),
    release=True,
    core=None,
    barrels=(),
    split=0,
    index=0,
    mm=200,
):
    if base is None:
        base = names[0]
    return SimpleNamespace(
        size=tuple(size),
        index=index,
        mm=mm,
        split=split,
        base=base,
        names=list(names),
        drive=list(drive),
        release=release,
        links=list(links),
        barrels=list(barrels),
        attach=None,
        core=core,
    )


def _fill_box(cells, labels, lo, hi, member, code=0x11):
    x0, y0, z0 = lo
    x1, y1, z1 = hi
    for z in range(z0, z1):
        for y in range(y0, y1):
            for x in range(x0, x1):
                p = (x, y, z)
                cells[p] = code
                labels[p] = member


def _decode_owners_map(size, cells, result):
    nx, ny, _ = size
    ordered = sorted(cells.keys(), key=lambda p: (p[2], p[1], p[0]))
    raw = bytes.fromhex(result["owners"])
    assert len(raw) == len(ordered), f"owners bytes {len(raw)} != live cells {len(ordered)}"
    return {p: raw[i] for i, p in enumerate(ordered)}


def _verify_rust_joints(size, cells, result):
    """Exact Python oracle for crates/voxel/src/topo/joints.rs and retention.rs."""
    nx, ny, nz = size
    names = result["names"]
    assert 1 <= len(names) <= 255
    assert len(set(names)) == len(names)
    assert isinstance(result["release"], bool)

    owner_map = _decode_owners_map(size, cells, result)
    live_set = set(cells.keys())
    count = len(names)
    words = (nx + 63) // 64
    total_words = words * ny * nz

    def word_of(p):
        return (p[2] * ny + p[1]) * words + p[0] // 64

    def bit_of(p):
        return 1 << (p[0] % 64)

    # Mirror Joints::bind
    cols = [0] * total_words
    for p in live_set:
        cols[word_of(p)] |= bit_of(p)

    closed = [[0] * total_words for _ in range(3)]
    if count > 1:
        used = [False] * count
        for p in live_set:
            a = owner_map[p]
            assert 0 <= a < count
            used[a] = True
            for axis in range(3):
                q = list(p)
                q[axis] += 1
                qt = tuple(q)
                if q[axis] < size[axis] and qt in live_set and owner_map[qt] != a:
                    closed[axis][word_of(p)] |= bit_of(p)
        assert all(used), f"empty assembly member: {used}"

    pin_set = set()
    for pin in result["pins"]:
        assert isinstance(pin, list) and len(pin) == 2
        at_list, axis = pin
        assert isinstance(at_list, list) and len(at_list) == 3
        assert type(axis) is int and 0 <= axis < 3
        at = (at_list[0], at_list[1], at_list[2])
        assert all(0 <= at[i] < size[i] for i in range(3))
        assert count > 1, "pins forbidden when count == 1"
        w = word_of(at)
        b = bit_of(at)
        assert (closed[axis][w] & b) != 0, (
            f"pin {pin} failed Rust blocked() check (missing seam or duplicate pin)"
        )
        closed[axis][w] &= ~b
        pin_set.add((at, axis))

    # Mirror Joints::bind_drive
    drive = result["drive"]
    assert len(drive) <= 8
    assert len(set(drive)) == len(drive)
    for d in drive:
        idx = names.index(d)
        assert any(v == idx for v in owner_map.values()), f"empty drive gear {d}"

    # Mirror Joints::bind_retention
    retention = result["retention"]
    assert len(retention) <= 64
    seen_pairs = set()
    claimed_studs = set()
    for rule in retention:
        assert isinstance(rule, list) and len(rule) == 3
        parent_name, child_name, min_pins = rule
        assert isinstance(parent_name, str) and isinstance(child_name, str)
        assert type(min_pins) is int
        pid = names.index(parent_name)
        cid = names.index(child_name)
        assert pid != cid
        pair = (pid, cid) if pid < cid else (cid, pid)
        assert pair not in seen_pairs, f"duplicate or reversed retention pair {rule}"
        seen_pairs.add(pair)

        seam_pins = []
        studs = set()
        for at, axis in pin_set:
            hi = list(at)
            hi[axis] += 1
            hi_t = tuple(hi)
            oa = owner_map[at]
            ob = owner_map[hi_t]
            if oa == pid and ob == cid:
                seam_pins.append((at, axis))
                studs.add(hi_t)
            elif oa == cid and ob == pid:
                seam_pins.append((at, axis))
                studs.add(at)
        assert len(seam_pins) > 0, f"missing pins for retention {rule}"
        assert 1 <= min_pins <= len(seam_pins), f"invalid hold {min_pins}/{len(seam_pins)}"
        if min_pins > 1:
            for stud in studs:
                assert stud not in claimed_studs, (
                    f"ambiguous multi-role stud at {stud} in {child_name}"
                )
                claimed_studs.add(stud)

    # Mirror full rest connectivity from base over open faces
    base_cells = [p for p, oid in owner_map.items() if oid == 0]
    assert base_cells, "no base cells"
    start = min(base_cells, key=lambda p: (p[2], p[1], p[0]))
    reached = {start}
    stack = [start]
    while stack:
        p = stack.pop()
        for axis in range(3):
            for step in (-1, 1):
                q = list(p)
                q[axis] += step
                if not (0 <= q[axis] < size[axis]):
                    continue
                qt = tuple(q)
                if qt not in live_set or qt in reached:
                    continue
                lo = p if step > 0 else qt
                if count == 1 or (closed[axis][word_of(lo)] & bit_of(lo)) == 0:
                    reached.add(qt)
                    stack.append(qt)

    assert len(reached) == len(live_set), (
        f"unreachable live cells: {len(live_set) - len(reached)} of {len(live_set)}"
    )
    return owner_map


def _count_live_seam_pins(live_cells, owner_map, pins, parent_id, child_id):
    live = 0
    for at_list, axis in pins:
        at = (at_list[0], at_list[1], at_list[2])
        hi = list(at)
        hi[axis] += 1
        hi_t = tuple(hi)
        if at not in live_cells or hi_t not in live_cells:
            continue
        oa = owner_map[at]
        ob = owner_map[hi_t]
        if (oa == parent_id and ob == child_id) or (oa == child_id and ob == parent_id):
            live += 1
    return live


class TestFoundryBonds(unittest.TestCase):
    def test_owner_order_xfast_live_only(self):
        size = (5, 4, 3)
        cells = {}
        labels = {}
        # Deliberately sparse and scrambled insertion order.
        pts = [
            ((4, 3, 2), "turret"),
            ((1, 0, 0), "chassis"),
            ((2, 0, 0), "chassis"),
            ((2, 1, 0), "turret"),
            ((2, 1, 1), "turret"),
            ((2, 2, 1), "turret"),
            ((2, 3, 1), "turret"),
            ((2, 3, 2), "turret"),
            ((3, 3, 2), "turret"),
            ((1, 0, 1), "chassis"),
            ((2, 0, 1), "chassis"),
        ]
        for p, name in pts:
            cells[p] = 0x11
            labels[p] = name

        f = _make_frame(
            size,
            names=["chassis", "turret"],
            links=[("chassis", "turret", 1, 2, None)],
        )
        res = bind(f, cells, labels)
        owner_map = _verify_rust_joints(size, cells, res)

        # Verify owners hex contains live cells ONLY in exact (z, y, x) X-fast order.
        raw_bytes = bytes.fromhex(res["owners"])
        self.assertEqual(len(raw_bytes), len(cells))
        expected_order = sorted(cells.keys(), key=lambda p: (p[2], p[1], p[0]))
        expected_ids = [0 if labels[p] == "chassis" else 1 for p in expected_order]
        self.assertEqual(list(raw_bytes), expected_ids)
        self.assertEqual(owner_map[(1, 0, 0)], 0)
        self.assertEqual(owner_map[(4, 3, 2)], 1)

    def test_rust_axis_semantics_all_axes_and_x_word_boundary(self):
        # Straddles x=63 <-> x=64 word boundary and exercises all 3 axes in both directions.
        size = (70, 6, 6)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (60, 2, 2), (64, 4, 4), "chassis", code=0x11)
        _fill_box(cells, labels, (64, 2, 2), (68, 4, 4), "nose_px", code=0x21)
        _fill_box(cells, labels, (56, 2, 2), (60, 4, 4), "tail_nx", code=0x21)
        _fill_box(cells, labels, (60, 4, 2), (64, 6, 4), "top_py", code=0x31)
        _fill_box(cells, labels, (60, 0, 2), (64, 2, 4), "belly_ny", code=0x31)
        _fill_box(cells, labels, (60, 2, 4), (64, 4, 6), "right_pz", code=0x41)
        _fill_box(cells, labels, (60, 2, 0), (64, 4, 2), "left_nz", code=0x41)

        f = _make_frame(
            size,
            names=["chassis", "nose_px", "tail_nx", "top_py", "belly_ny", "right_pz", "left_nz"],
            links=[
                ("chassis", "nose_px", 2, 2, None),
                ("chassis", "tail_nx", 2, 2, None),
                ("chassis", "top_py", 2, 2, None),
                ("chassis", "belly_ny", 2, 2, None),
                ("chassis", "right_pz", 2, 2, None),
                ("chassis", "left_nz", 2, 2, None),
            ],
        )
        res = bind(f, cells, labels)
        owner_map = _verify_rust_joints(size, cells, res)

        # Verify exact smaller-endpoint coordinates for each axis and direction.
        by_pair = {}
        for at, axis in res["pins"]:
            p = tuple(at)
            q = list(p)
            q[axis] += 1
            qt = tuple(q)
            names_pair = frozenset((res["names"][owner_map[p]], res["names"][owner_map[qt]]))
            by_pair.setdefault(names_pair, []).append((p, axis))

        # +X across x=63 -> 64 must store x=63, axis=0.
        self.assertTrue(all(p[0] == 63 and ax == 0 for p, ax in by_pair[frozenset(("chassis", "nose_px"))]))
        # -X across x=59 -> 60 must store x=59 (child endpoint), axis=0.
        self.assertTrue(all(p[0] == 59 and ax == 0 for p, ax in by_pair[frozenset(("chassis", "tail_nx"))]))
        # +Y across y=3 -> 4 must store y=3, axis=1.
        self.assertTrue(all(p[1] == 3 and ax == 1 for p, ax in by_pair[frozenset(("chassis", "top_py"))]))
        # -Y across y=1 -> 2 must store y=1, axis=1.
        self.assertTrue(all(p[1] == 1 and ax == 1 for p, ax in by_pair[frozenset(("chassis", "belly_ny"))]))
        # +Z across z=3 -> 4 must store z=3, axis=2.
        self.assertTrue(all(p[2] == 3 and ax == 2 for p, ax in by_pair[frozenset(("chassis", "right_pz"))]))
        # -Z across z=1 -> 2 must store z=1, axis=2.
        self.assertTrue(all(p[2] == 1 and ax == 2 for p, ax in by_pair[frozenset(("chassis", "left_nz"))]))

    def test_single_member_frame(self):
        size = (4, 3, 3)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (0, 0, 0), (4, 2, 3), "foot", code=0x11)
        f = _make_frame(size, names=["foot"], links=[], drive=["foot"], release=True)
        res = bind(f, cells, labels)
        _verify_rust_joints(size, cells, res)
        self.assertEqual(res["names"], ["foot"])
        self.assertEqual(res["pins"], [])
        self.assertEqual(res["retention"], [])
        self.assertEqual(res["drive"], ["foot"])
        self.assertTrue(res["release"])
        self.assertEqual(res["owners"], "00" * len(cells))

    def test_multi_island_lugs_and_asymmetric_halves(self):
        # Four separated corner lugs: every single lug must receive real pins.
        size = (12, 4, 12)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (0, 0, 0), (12, 2, 12), "chassis", code=0x11)
        lug_boxes = [
            ((0, 2, 0), (2, 4, 2)),
            ((10, 2, 0), (12, 4, 2)),
            ((0, 2, 10), (2, 4, 12)),
            ((10, 2, 10), (12, 4, 12)),
        ]
        for lo, hi in lug_boxes:
            _fill_box(cells, labels, lo, hi, "lugs", code=0x21)

        f = _make_frame(
            size,
            names=["chassis", "lugs"],
            links=[("chassis", "lugs", 2, 4, None)],
        )
        res = bind(f, cells, labels)
        _verify_rust_joints(size, cells, res)
        self.assertEqual(len(res["pins"]), 8)

        # Verify each lug corner has at least 2 pins.
        for lo, hi in lug_boxes:
            count_in_lug = sum(
                1
                for at, axis in res["pins"]
                if axis == 1 and lo[0] <= at[0] < hi[0] and lo[2] <= at[2] < hi[2]
            )
            self.assertEqual(count_in_lug, 2)

        # Asymmetric two-half armor: huge left half (20 faces) + small right half (2 faces).
        cells2 = {}
        labels2 = {}
        _fill_box(cells2, labels2, (0, 0, 0), (12, 2, 10), "chassis", code=0x11)
        _fill_box(cells2, labels2, (0, 2, 0), (5, 4, 4), "armor", code=0x21)
        _fill_box(cells2, labels2, (10, 2, 8), (12, 4, 9), "armor", code=0x21)
        f2 = _make_frame(
            (12, 4, 10),
            names=["chassis", "armor"],
            links=[("chassis", "armor", 2, 4, None)],
        )
        res2 = bind(f2, cells2, labels2)
        _verify_rust_joints((12, 4, 10), cells2, res2)
        right_pins = [p for p in res2["pins"] if p[0][0] >= 10]
        left_pins = [p for p in res2["pins"] if p[0][0] < 5]
        self.assertEqual(len(right_pins), 2)
        self.assertEqual(len(left_pins), 4)

    def test_split_base_bridged_by_child_member(self):
        size = (10, 4, 4)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (0, 0, 0), (3, 2, 4), "chassis", code=0x11)
        _fill_box(cells, labels, (7, 0, 0), (10, 2, 4), "chassis", code=0x11)
        _fill_box(cells, labels, (2, 2, 1), (8, 4, 3), "crossbar", code=0x31)

        f = _make_frame(
            size,
            names=["chassis", "crossbar"],
            links=[("chassis", "crossbar", 2, 2, None)],
            core=(0, 0, 1, 2),
        )
        res = bind(f, cells, labels)
        _verify_rust_joints(size, cells, res)
        left_side = [p for p in res["pins"] if p[0][0] <= 2]
        right_side = [p for p in res["pins"] if p[0][0] >= 7]
        self.assertGreaterEqual(len(left_side), 1)
        self.assertGreaterEqual(len(right_side), 1)

    def test_tiny_unsupported_island_retagging_and_protection(self):
        size = (10, 6, 4)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (0, 0, 0), (8, 3, 4), "chassis", code=0x11)
        _fill_box(cells, labels, (2, 3, 1), (6, 5, 3), "turret", code=0x21)
        _fill_box(cells, labels, (6, 3, 1), (10, 5, 3), "gun", code=0x34)
        # Stray 1-cell gun artifact stuck on chassis, disconnected from main gun and turret.
        cells[(0, 3, 0)] = 0x31
        labels[(0, 3, 0)] = "gun"

        f = _make_frame(
            size,
            names=["chassis", "turret", "gun"],
            links=[
                ("chassis", "turret", 2, 4, None),
                ("turret", "gun", 1, 4, None),
            ],
        )
        res = bind(f, cells, labels)
        owner_map = _verify_rust_joints(size, cells, res)
        # Stray speck must be retagged into chassis; no spurious chassis<->gun pin created.
        self.assertEqual(owner_map[(0, 3, 0)], 0)
        for at, axis in res["pins"]:
            p = tuple(at)
            q = list(p)
            q[axis] += 1
            pair = {res["names"][owner_map[p]], res["names"][owner_map[tuple(q)]]}
            self.assertNotEqual(pair, {"chassis", "gun"})

        # Protected barrel cell must NOT be retagged; instead falls back to bridge.
        cells_b = dict(cells)
        labels_b = dict(labels)
        f_b = _make_frame(
            size,
            names=["chassis", "turret", "gun"],
            links=[
                ("chassis", "turret", 2, 4, None),
                ("turret", "gun", 1, 4, None),
            ],
            barrels=[((0, 3, 0), (1, 4, 1), 0)],
        )
        res_b = bind(f_b, cells_b, labels_b)
        owner_map_b = _verify_rust_joints(size, cells_b, res_b)
        self.assertEqual(owner_map_b[(0, 3, 0)], 2)

    def test_non_parent_fallback_bridge_only_when_disconnected(self):
        # Chain chassis -- mid -- tip where tip's declared parent is chassis (no contact).
        size = (12, 3, 3)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (0, 0, 0), (4, 3, 3), "chassis", code=0x11)
        _fill_box(cells, labels, (4, 0, 0), (8, 3, 3), "mid", code=0x21)
        _fill_box(cells, labels, (8, 0, 0), (12, 3, 3), "tip", code=0x31)

        f = _make_frame(
            size,
            names=["chassis", "mid", "tip"],
            links=[
                ("chassis", "mid", 2, 4, None),
                ("chassis", "tip", 2, 4, None),
            ],
        )
        res = bind(f, cells, labels)
        owner_map = _verify_rust_joints(size, cells, res)
        bridge_pins = [
            p
            for p in res["pins"]
            if p[1] == 0 and p[0][0] == 7
        ]
        self.assertEqual(len(bridge_pins), 8)
        self.assertEqual(owner_map[(8, 0, 0)], 2)

        # Control: when tip ALSO touches chassis, non-parent mid <-> tip must NOT be pinned.
        cells2 = {}
        labels2 = {}
        _fill_box(cells2, labels2, (0, 0, 0), (12, 2, 3), "chassis", code=0x11)
        _fill_box(cells2, labels2, (0, 2, 0), (6, 4, 3), "mid", code=0x21)
        _fill_box(cells2, labels2, (6, 2, 0), (12, 4, 3), "tip", code=0x31)
        f2 = _make_frame(
            (12, 4, 3),
            names=["chassis", "mid", "tip"],
            links=[
                ("chassis", "mid", 2, 4, None),
                ("chassis", "tip", 2, 4, None),
            ],
        )
        res2 = bind(f2, cells2, labels2)
        owner_map2 = _verify_rust_joints((12, 4, 3), cells2, res2)
        for at, axis in res2["pins"]:
            p = tuple(at)
            q = list(p)
            q[axis] += 1
            pair = {res2["names"][owner_map2[p]], res2["names"][owner_map2[tuple(q)]]}
            self.assertNotEqual(pair, {"mid", "tip"})

    def test_multi_island_partial_fallback_bridge(self):
        # Armor has two large halves: half A touches chassis, half B touches only turret.
        size = (12, 5, 4)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (0, 0, 0), (6, 3, 4), "chassis", code=0x11)
        _fill_box(cells, labels, (6, 0, 0), (12, 3, 4), "turret", code=0x21)
        _fill_box(cells, labels, (0, 3, 0), (4, 5, 4), "armor", code=0x31)
        _fill_box(cells, labels, (8, 3, 0), (12, 5, 4), "armor", code=0x31)

        f = _make_frame(
            size,
            names=["chassis", "turret", "armor"],
            links=[
                ("chassis", "turret", 2, 4, None),
                ("chassis", "armor", 2, 4, None),
            ],
        )
        res = bind(f, cells, labels)
        owner_map = _verify_rust_joints(size, cells, res)
        # Half A pinned to chassis, half B bridged to turret (neither half deleted).
        pairs = set()
        for at, axis in res["pins"]:
            p = tuple(at)
            q = list(p)
            q[axis] += 1
            pairs.add(frozenset((res["names"][owner_map[p]], res["names"][owner_map[tuple(q)]])))
        self.assertIn(frozenset(("chassis", "armor")), pairs)
        self.assertIn(frozenset(("turret", "armor")), pairs)

    def test_impossible_designs_raise_diagnostics(self):
        # 1. Floating air-gap island.
        size = (10, 4, 4)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (0, 0, 0), (3, 2, 2), "chassis", code=0x11)
        _fill_box(cells, labels, (6, 0, 0), (9, 2, 2), "pod", code=0x21)
        f = _make_frame(size, names=["chassis", "pod"], links=[("chassis", "pod", 1, 2, None)])
        with self.assertRaisesRegex(ValueError, "pod"):
            bind(f, cells, labels)

        # 2. Empty declared member must never be silently deleted.
        cells2 = {}
        labels2 = {}
        _fill_box(cells2, labels2, (0, 0, 0), (4, 2, 2), "chassis", code=0x11)
        f2 = _make_frame(size, names=["chassis", "ghost"], links=[("chassis", "ghost", 1, 2, None)])
        with self.assertRaisesRegex(ValueError, "ghost"):
            bind(f2, cells2, labels2)

        # 3. Explicit hold exceeding available contact faces.
        cells3 = {}
        labels3 = {}
        _fill_box(cells3, labels3, (0, 0, 0), (4, 2, 2), "chassis", code=0x11)
        _fill_box(cells3, labels3, (4, 0, 0), (6, 2, 2), "cap", code=0x21)
        f3 = _make_frame(size, names=["chassis", "cap"], links=[("chassis", "cap", 2, 4, 5)])
        with self.assertRaisesRegex(ValueError, "hold 5"):
            bind(f3, cells3, labels3)

        # 4. Explicit hold on non-touching link.
        cells4 = {}
        labels4 = {}
        _fill_box(cells4, labels4, (0, 0, 0), (3, 2, 2), "chassis", code=0x11)
        _fill_box(cells4, labels4, (3, 0, 0), (6, 2, 2), "mid", code=0x21)
        _fill_box(cells4, labels4, (6, 0, 0), (9, 2, 2), "tip", code=0x31)
        f4 = _make_frame(
            size,
            names=["chassis", "mid", "tip"],
            links=[("chassis", "mid", 1, 4, None), ("chassis", "tip", 1, 4, 2)],
        )
        with self.assertRaisesRegex(ValueError, "no shared contact faces"):
            bind(f4, cells4, labels4)

        # 5. Air code 0 rejected.
        bad_cells = {(0, 0, 0): 0}
        with self.assertRaises(ValueError):
            bind(_make_frame((2, 2, 2), names=["chassis"]), bad_cells, {(0, 0, 0): "chassis"})

    def test_hold_tuning_light_exposed_heavy_and_no_brittle_cascade(self):
        def run_case(child_hi, pads, faces, add_grandchild=False):
            size = (16, 18, 16)
            cells = {}
            labels = {}
            _fill_box(cells, labels, (0, 0, 0), (16, 3, 16), "chassis", code=0x11)
            _fill_box(cells, labels, (2, 3, 2), child_hi, "part", code=0x21)
            names = ["chassis", "part"]
            links = [("chassis", "part", pads, faces, None)]
            if add_grandchild:
                y_top = child_hi[1]
                _fill_box(cells, labels, (4, y_top, 4), (8, y_top + 2, 8), "sub", code=0x34)
                names.append("sub")
                links.append(("part", "sub", 2, 4, None))
            f = _make_frame(size, names=names, links=links)
            res = bind(f, cells, labels)
            owner_map = _verify_rust_joints(size, cells, res)
            ret = {
                (p, c): h for p, c, h in res["retention"]
            }
            return res, owner_map, ret.get(("chassis", "part"), 1)

        # Same pin count P=8: light/exposed thin sheet vs heavy bulky block vs heavy hub.
        _, _, hold_light_8 = run_case((10, 4, 4), pads=2, faces=4)
        _, _, hold_medium_8 = run_case((10, 6, 6), pads=2, faces=4)
        res_heavy_8, omap_heavy_8, hold_heavy_8 = run_case((12, 11, 10), pads=2, faces=4)
        _, _, hold_hub_8 = run_case((12, 11, 10), pads=2, faces=4, add_grandchild=True)

        self.assertGreaterEqual(hold_light_8, 2)
        self.assertLess(hold_light_8, hold_heavy_8)
        self.assertLessEqual(hold_light_8, hold_medium_8)
        self.assertLessEqual(hold_medium_8, hold_heavy_8)
        self.assertLessEqual(hold_hub_8, hold_heavy_8)
        self.assertLessEqual(hold_heavy_8, 6)

        # Proportional scaling with pin count P=12 vs P=8.
        _, _, hold_light_12 = run_case((10, 4, 5), pads=3, faces=4)
        _, _, hold_heavy_12 = run_case((12, 13, 12), pads=3, faces=4)
        self.assertGreater(hold_light_12, hold_light_8)
        self.assertGreater(hold_heavy_12, hold_heavy_8)
        self.assertLess(hold_light_12, hold_heavy_12)

        # Verify no brittle immediate cascade: removing 2 pinned cells still keeps seam live.
        pins_8 = res_heavy_8["pins"]
        self.assertEqual(len(pins_8), 8)
        damaged = set(omap_heavy_8.keys())
        for at, _ in pins_8[:2]:
            damaged.discard(tuple(at))
        live_pins = _count_live_seam_pins(damaged, omap_heavy_8, pins_8, 0, 1)
        self.assertGreaterEqual(live_pins, hold_heavy_8)

        # P=2 must never set hold=2 automatically (no 1-hit brittle drop).
        size_s = (6, 4, 4)
        cells_s = {}
        labels_s = {}
        _fill_box(cells_s, labels_s, (0, 0, 0), (4, 2, 2), "chassis", code=0x11)
        _fill_box(cells_s, labels_s, (0, 2, 0), (2, 4, 1), "lug", code=0x21)
        f_s = _make_frame(size_s, names=["chassis", "lug"], links=[("chassis", "lug", 2, 4, None)])
        res_s = bind(f_s, cells_s, labels_s)
        _verify_rust_joints(size_s, cells_s, res_s)
        self.assertEqual(len(res_s["pins"]), 2)
        self.assertEqual(res_s["retention"], [])

    def test_explicit_hold_honored_and_formatted(self):
        size = (8, 5, 4)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (0, 0, 0), (8, 2, 4), "chassis", code=0x11)
        _fill_box(cells, labels, (1, 2, 0), (7, 4, 4), "turret", code=0x21)
        _fill_box(cells, labels, (2, 4, 1), (6, 5, 3), "hatch", code=0x31)

        f = _make_frame(
            size,
            names=["chassis", "turret", "hatch"],
            links=[
                ("chassis", "turret", 2, 4, 6),
                ("turret", "hatch", 2, 2, 1),
            ],
        )
        res = bind(f, cells, labels)
        _verify_rust_joints(size, cells, res)
        self.assertEqual(res["retention"], [["chassis", "turret", 6]])

    def test_multi_parent_stud_collision_avoidance_and_conflict(self):
        # Case A: L-bracket thick enough (x=1..3) so constrained post->cap takes x=1
        # and chassis->cap takes x=2, allowing BOTH explicit hold=2 rules to succeed.
        size = (5, 4, 4)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (0, 0, 0), (4, 1, 3), "chassis", code=0x11)
        _fill_box(cells, labels, (0, 1, 0), (1, 3, 3), "post", code=0x21)
        _fill_box(cells, labels, (1, 1, 0), (3, 2, 3), "cap", code=0x31)

        f_ok = _make_frame(
            size,
            names=["chassis", "post", "cap"],
            links=[
                ("chassis", "post", 1, 3, None),
                ("chassis", "cap", 1, 2, 2),
                ("post", "cap", 1, 2, 2),
            ],
        )
        res_ok = bind(f_ok, cells, labels)
        _verify_rust_joints(size, cells, res_ok)
        ret_map = {(p, c): h for p, c, h in res_ok["retention"]}
        self.assertEqual(ret_map[("chassis", "cap")], 2)
        self.assertEqual(ret_map[("post", "cap")], 2)

        # Case B: 1-cell-thick strip at x=1 where every cap cell touches both chassis and post.
        cells_thin = {}
        labels_thin = {}
        _fill_box(cells_thin, labels_thin, (0, 0, 0), (3, 1, 4), "chassis", code=0x11)
        _fill_box(cells_thin, labels_thin, (0, 1, 0), (1, 3, 4), "post", code=0x21)
        _fill_box(cells_thin, labels_thin, (1, 1, 0), (2, 2, 4), "cap", code=0x31)

        # Automatic holds avoid Rust multi-role stud collision cleanly.
        f_auto = _make_frame(
            size,
            names=["chassis", "post", "cap"],
            links=[
                ("chassis", "post", 1, 4, None),
                ("chassis", "cap", 1, 4, None),
                ("post", "cap", 1, 4, None),
            ],
        )
        res_auto = bind(f_auto, cells_thin, labels_thin)
        _verify_rust_joints(size, cells_thin, res_auto)

        # Conflicting explicit hold=4 on both rules must fail with clear diagnostics.
        f_bad = _make_frame(
            size,
            names=["chassis", "post", "cap"],
            links=[
                ("chassis", "post", 1, 4, None),
                ("chassis", "cap", 1, 4, 4),
                ("post", "cap", 1, 4, 4),
            ],
        )
        with self.assertRaisesRegex(ValueError, "multi-role"):
            bind(f_bad, cells_thin, labels_thin)

    def test_determinism_under_input_shuffling(self):
        size = (10, 6, 8)
        base_cells = {}
        base_labels = {}
        _fill_box(base_cells, base_labels, (0, 0, 0), (10, 3, 8), "chassis", code=0x11)
        _fill_box(base_cells, base_labels, (2, 3, 1), (8, 5, 7), "turret", code=0x21)
        _fill_box(base_cells, base_labels, (0, 3, 0), (2, 5, 2), "lugs", code=0x31)
        _fill_box(base_cells, base_labels, (8, 3, 6), (10, 5, 8), "lugs", code=0x31)
        f = _make_frame(
            size,
            names=["chassis", "turret", "lugs"],
            links=[
                ("chassis", "turret", 2, 4, None),
                ("chassis", "lugs", 2, 4, None),
            ],
        )
        ref = bind(f, base_cells, base_labels)
        keys = list(base_cells.keys())
        for seed in (1, 7, 42):
            rng = random.Random(seed)
            rng.shuffle(keys)
            c_shuf = {k: base_cells[k] for k in keys}
            l_shuf = {k: base_labels[k] for k in keys}
            self.assertEqual(bind(f, c_shuf, l_shuf), ref)

    def test_60k_cell_performance_and_correctness(self):
        # 60 x 25 x 40 = 60,000 live cells across chassis, turret, skirts and 4 lugs.
        size = (60, 25, 40)
        cells = {}
        labels = {}
        _fill_box(cells, labels, (0, 0, 4), (60, 15, 36), "chassis", code=0x11)
        _fill_box(cells, labels, (0, 0, 0), (60, 15, 4), "skirt_l", code=0x21)
        _fill_box(cells, labels, (0, 0, 36), (60, 15, 40), "skirt_r", code=0x21)
        _fill_box(cells, labels, (12, 15, 8), (48, 25, 32), "turret", code=0x31)
        # Fill remaining corners of the 60x25x40 volume as 4 separated turret lugs + hull deck
        # to hit exact 60,000 cells while keeping multi-island connectivity non-trivial.
        _fill_box(cells, labels, (0, 15, 0), (12, 25, 40), "deck_f", code=0x41)
        _fill_box(cells, labels, (48, 15, 0), (60, 25, 40), "deck_r", code=0x41)
        _fill_box(cells, labels, (12, 15, 0), (48, 25, 8), "fender", code=0x51)
        _fill_box(cells, labels, (12, 15, 32), (48, 25, 40), "fender", code=0x51)
        self.assertEqual(len(cells), 60000)

        f = _make_frame(
            size,
            names=["chassis", "skirt_l", "skirt_r", "turret", "deck_f", "deck_r", "fender"],
            links=[
                ("chassis", "skirt_l", 4, 8, None),
                ("chassis", "skirt_r", 4, 8, None),
                ("chassis", "turret", 4, 8, None),
                ("chassis", "deck_f", 2, 8, None),
                ("chassis", "deck_r", 2, 8, None),
                ("chassis", "fender", 4, 4, None),
            ],
            drive=["skirt_l", "skirt_r"],
            core=(26, 5, 16, 8),
        )
        t0 = time.perf_counter()
        res = bind(f, cells, labels)
        elapsed = time.perf_counter() - t0

        self.assertLess(elapsed, 5.0, f"60K cell bind took too long: {elapsed:.2f}s")
        _verify_rust_joints(size, cells, res)
        self.assertEqual(len(res["owners"]), 60000 * 2)
        self.assertEqual(len(res["retention"]), 6)


if __name__ == "__main__":
    unittest.main()
