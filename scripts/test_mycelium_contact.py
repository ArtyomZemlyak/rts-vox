"""Geometry, witness timing and missing evidence in the mycelium-basins audit."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

if __package__:
    from . import mycelium_contact as check
else:
    import mycelium_contact as check


class Contact(unittest.TestCase):
    def setUp(self):
        self.settings = dict(smell=3, range_limit=30, reach=100, surveyed=False)
        self.net = check.Tissue()
        self.net.update(0, [(0, 0, 10, 10, 10, 1, 1, -1, 1)], [(0, 0, 0, 0)], (1, 1, 1), 0)

    def seen(self, xyz, kind="sensed"):
        return check.first_event(1, [dict(event=kind, xyz=xyz)], self.net, self.settings)

    def test_integer_radius_three_dimensions_and_root_without_flag(self):
        self.assertEqual(check.radius((0, 0, 0), (24, 5, 8), self.settings), 12)
        self.assertEqual(check.radius((0, 0, 0), (90, 5, 8), self.settings), 30)
        self.assertEqual(self.seen((13, 10, 10))["sensors"][0]["id"], 0)
        self.assertEqual(self.seen((13, 11, 10))["reason"], "no_previous_sensor")
        self.assertEqual(self.seen((111, 10, 10))["reason"], "outside_root_reach")

    def test_all_possible_sensors_and_slot_reuse(self):
        self.net.update(1, [(1, 1, 11, 10, 10, 1, 1, 0, 1), (1, 2, 10, 10, 11, 1, 0, -1, 1)],
                        [(1, 1, 1, 0), (1, 2, 1, 0)], (3, 3, 2), 1)
        self.assertEqual([s["id"] for s in self.seen((12, 10, 10))["sensors"]], [0, 1])
        self.net.update(2, [(2, 1, 9, 10, 10, 1, 1, 0, 1)], [], (3, 3, 2), 1)
        self.assertNotIn((11, 10, 10), self.net.cells)
        self.assertEqual(self.seen((14, 10, 10))["reason"], "no_previous_sensor")

    def test_uncover_and_survey_do_not_establish_a_sensor(self):
        self.assertTrue(check.unveiled((12, 9, 10), (12, 10, 10)))
        self.assertFalse(check.unveiled((12, 11, 10), (12, 10, 10)))
        self.assertEqual(self.seen((11, 10, 10), "uncover_possible")["reason"], "uncover_possible")
        self.settings["surveyed"] = True
        self.assertEqual(self.seen((11, 10, 10))["reason"], "surveyed")

    def test_packet_geometry_identity_and_loss(self):
        dig = (1, 0, 11, 9, 10, 17, 420)
        packet = (1, 10, 10, 10, 17, 420)
        for cargo, reason in [([packet], "unique_adjacent"), ([packet, packet], "ambiguous_packets"),
                              ([(1, 10, 10, 11, 17, 420)], "no_adjacent_packet"),
                              ([(1, 10, 12, 10, 17, 420)], "no_adjacent_packet"),
                              ([(1, 10, 10, 10, 17, 1)], "no_adjacent_packet"),
                              ([(1, 10, 10, 10, 18, 420)], "no_adjacent_packet")]:
            self.assertEqual(check.pickup(dig, cargo, self.net.cells, False)[0], reason)
        self.assertEqual(check.pickup(dig, [packet], {}, False)[0], "no_live_carrier")
        self.assertEqual(check.pickup(dig, [packet], self.net.cells, True)[0], "packet_origin_uncertain")
        self.assertEqual(check.pickup((1, -1, -1, -1, -1, 0, 420), [], {}, False)[0],
                         "unlocated_extraction")

    def recording(self, root):
        folder = Path(root)
        tuning = folder / "growth.ron"
        tuning.write_text("(smell:3, range_limit:30,)", encoding="utf-8")
        (folder / "source.ron").write_text("(colony:Some((root:(10,7,10),reach:100,)),)", encoding="utf-8")
        (folder / "verified.txt").write_text("ticks=2", encoding="utf-8")
        rows = {
            "ticks": ["0,1,1,1,0,0,0,0,0,0,0,0,0", "1,2,2,2,1,0,0,0,0,0,0,0,0",
                      "2,2,2,2,0,420,420,0,0,0,0,0,0"],
            "nodes": ["0,0,10,10,10,1,1,-1,1", "1,1,11,10,10,1,1,0,1"],
            "strands": ["0,0,0,0", "1,1,1,0"],
            "sensed": ["1,12,9,10,17,1", "2,12,9,10,17,0"],
            "cargo": ["2,11,10,10,17,420"],
            "harvest": ["2,0,12,9,10,17,420"],
            "branches": ["0,0,0,0,0,0,0,0", "1,1,1,0,0,0,0,0", "2,1,1,0,0,0,1,0"],
            "columns": ["0,12,10,1"],
            "basins": ["0,12,9,10,13,10,11,17,1,2,1,420,0"],
        }
        headings = dict(check.HEADINGS, ticks=check.TICKS, columns="basin x z cells", basins=check.BASINS)
        for name, lines in rows.items():
            (folder / (name + ".csv")).write_text(
                headings[name].replace(" ", ",") + "\n" + "\n".join(lines) + "\n", encoding="utf-8")
        return folder, tuning

    def test_later_tip_cannot_confirm_earlier_discovery(self):
        with TemporaryDirectory() as root:
            folder, tuning = self.recording(root)
            result = check.audit(folder, tuning)
            self.assertFalse(result["issues"])
            basin = result["basins"][0]
            self.assertEqual([s["id"] for s in basin["contact"]["sensors"]], [0])
            self.assertEqual(basin["delay_ticks"], 1)
            prefix = check.audit(folder, tuning, 1)["basins"][0]
            self.assertIsNone(prefix["pickup"])
            self.assertIsNone(prefix["delay_ticks"])
            tuning.write_text("(smell:2,range_limit:30,)", encoding="utf-8")
            self.assertEqual(check.audit(folder, tuning)["issues"][0]["reason"], "no_previous_sensor")

    def test_missing_evidence_rejected(self):
        for name in ("branches", "ticks", "strands", "nodes", "sensed", "harvest", "cargo", "columns"):
            with self.subTest(name=name), TemporaryDirectory() as root:
                folder, tuning = self.recording(root)
                path = folder / (name + ".csv")
                path.write_text(path.read_text().splitlines()[0] + "\n", encoding="utf-8")
                with self.assertRaises(ValueError):
                    check.audit(folder, tuning)


if __name__ == "__main__":
    unittest.main()
