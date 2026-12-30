"""Small graph fixtures. These never start the game."""
import unittest

if __package__:
    from .mycelium_channel import Network, Channel
else:
    from mycelium_channel import Network, Channel


def add(net, t, i, loc, parent, *, present=1, scout=True):
    net.apply(t, [(t, i, *loc, present, present, parent, 1)], [(t, i, int(scout) * 8, 0)])


def bend():
    n = Network()
    add(n, 0, 0, (1, 1, 1), -1, scout=False)
    add(n, 1, 1, (2, 1, 1), 0)
    add(n, 2, 2, (3, 1, 1), 1)
    add(n, 3, 3, (4, 2, 2), 2)
    add(n, 3, 4, (4, 2, 3), 3)
    add(n, 4, 5, (5, 2, 3), 4)
    return n


def capture(net):
    return Channel(dict(basin=9, contact=dict(tick=2, sensors=[dict(id=1, xyz=(2, 1, 1))]),
                        pickup=dict(tick=4, xyz=(6, 1, 3))), 5, net)


class ChainAtPickup(unittest.TestCase):
    def test_history_follows_nonaxial_cells_and_independent_transport(self):
        n = bend()
        ch = capture(n)
        r = ch.report
        self.assertTrue(r["anchor_in_range"])
        self.assertTrue(ch.observe(4, n))
        self.assertEqual(r["changes"], [[2, 1, 0, 0], [3, 3, 0, 0], [4, 4, 0, 0]])
        self.assertEqual(r["length"], 4)
        self.assertEqual(r["distance_dm"], 4.73)
        n.apply(5, [], [(5, i, 4, 1) for i in (4, 5)])
        self.assertTrue(ch.observe(5, n))
        self.assertEqual(r["changes"][-1], [5, 4, 2, 0])
        n.apply(6, [], [(6, i, 4, 2 if i == 5 else 1) for i in (2, 3, 5)])
        self.assertTrue(ch.observe(6, n))
        n.apply(7, [], [(7, i, 4, 2) for i in (2, 3, 4)])
        self.assertFalse(ch.observe(7, n))
        self.assertEqual([r[k] for k in ("started", "crossed", "reinforced")], [5, 6, 7])
        self.assertEqual(r["changes"][-1], [7, 4, 4, 4])

    def test_rejoining_an_old_slot_does_not_extend_the_same_observation(self):
        n = bend()
        ch = capture(n)
        add(n, 5, 3, (4, 2, 2), -1, present=0, scout=False)
        add(n, 6, 3, (4, 2, 2), 2)
        self.assertFalse(ch.observe(6, n))
        self.assertEqual(ch.report["ended"], 6)

    def test_new_parent_stops_series_even_if_position_has_not_changed(self):
        n = bend()
        ch = capture(n)
        add(n, 5, 5, (5, 2, 3), 3)
        self.assertFalse(ch.observe(5, n))
        self.assertEqual(ch.report["ended"], 5)

    def test_already_working_tissue_is_not_reported_as_new_traffic(self):
        n = bend()
        n.apply(4, [], [(4, 2, 4, 1)])
        ch = capture(n)
        self.assertFalse(ch.report["fresh"])
        self.assertFalse(ch.observe(4, n))
        self.assertEqual(ch.report["changes"], [])

    def test_guard_against_loops_and_teleporting_carriers(self):
        for par in (5, 1):
            n = bend()
            add(n, 4, 4, (4, 2, 3), par)
            with self.assertRaises(ValueError):
                capture(n)


if __name__ == "__main__":
    unittest.main()
