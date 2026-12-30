"""Independent removal oracle and delta fixtures for mycelium_resilience."""
from itertools import combinations
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

if __package__:
    from . import mycelium_resilience as graph
else:
    import mycelium_resilience as graph


def reachable(edges, skip):
    seen = set()
    pending = [0]
    while pending:
        i = pending.pop()
        if i != skip and i not in seen:
            seen.add(i)
            pending.extend(edges[i])
    return seen


class Resilience(unittest.TestCase):
    def test_one_pass_matches_every_removal_on_small_graphs(self):
        pairs = list(combinations(range(5), 2))
        checked = 0
        for bits in range(1 << len(pairs)):
            edges = {i: [] for i in range(5)}
            for k, (a, b) in enumerate(pairs):
                if bits & (1 << k):
                    edges[a].append(b)
                    edges[b].append(a)
            if len(reachable(edges, None)) != 5:
                continue
            checked += 1
            after = [reachable(edges, i) for i in edges]
            for payload in range(16):
                carriers = {i + 1 for i in range(4) if payload & (1 << i)}
                expected = {i: len(carriers - after[i] - {i}) for i in edges}
                self.assertEqual(graph.severance(edges, carriers), expected)
        self.assertEqual(checked, 728)

    def test_full_length_channel_uses_no_python_recursion(self):
        n = 16384
        chain = {i: [j for j in (i - 1, i + 1) if 0 <= j < n] for i in range(n)}
        lost = graph.severance(chain, {n - 1})
        self.assertEqual(lost[n - 1], 0)
        self.assertEqual(sum(lost.values()), n - 1)

    def test_scouts_can_carry_a_detour_but_are_not_counted_as_lost_cargo_routes(self):
        nodes = {0: (0, 3, 0, -1), 1: (1, 3, 0, 0), 2: (2, 3, 0, 1),
                 3: (1, 3, 1, 0), 4: (-1, 3, 0, 0)}
        masks = {0: 0, 1: 0, 2: 4, 3: 8, 4: 9}
        unprotected = graph.sample(nodes, masks, set())
        self.assertEqual(unprotected["loss"], 1)
        self.assertEqual(unprotected["cut_dm"], [1, 3, 0])
        self.assertEqual(unprotected["inner"]["safe"], 0)
        alternate = graph.sample(nodes, masks, {(2, 3)})
        self.assertEqual(alternate["loss"], 0)
        self.assertIsNone(alternate["cut_dm"])
        self.assertEqual(alternate["inner"], dict(search=1, tips=1, safe=1, through=1))
        self.assertIsNone(graph.summarize([alternate])["outer"]["safe_pct"])

    def test_coverage_excludes_the_trunk_and_counts_each_occupied_metre_once(self):
        # The test root is off the world grid. A scout is close to two
        # branches in projection and another scout shares a transport cell.
        nodes = {0: (903, 99, 723, -1), 1: (1003, 86, 723, 0),
                 2: (1005, 86, 723, 1), 3: (983, 86, 723, 0),
                 4: (1303, 96, 723, 1), 5: (1283, 96, 723, 4),
                 6: (1284, 96, 723, 5), 7: (953, 98, 723, 0)}
        masks = {i: graph.SCOUT if i in (3, 5) else 0 for i in nodes}
        bands = {i: 2 if i in (1, 2, 4, 7) else 0 for i in nodes}
        stats = graph.surroundings(nodes, masks, bands)
        self.assertEqual(stats["inner"], dict(nearby=1, channel=1))
        self.assertEqual(stats["middle"], dict(nearby=1, channel=1))
        self.assertEqual(stats["outer"], dict(nearby=0, channel=1))
        self.assertTrue(all(x == dict(nearby=0, channel=0)
                            for x in graph.surroundings({}, {}, {}).values()))

    def test_peak_and_duration_retain_short_lived_disconnections(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            census = root / "ticks.csv"
            census.write_text(graph.TICKS.replace(" ", ",") + "\n" +
                              "".join(f"{t},12,12,{m},0,0,0,0,0,0,0,0,0\n"
                                      for t, m in enumerate([12, 2, 12, 10, 8, 12, 8])),
                              encoding="utf8")
            self.assertEqual(graph.detachment(root, 2, None),
                             dict(ticks=5, peak=4, first_peak=4, node_ticks=10))
            self.assertEqual(graph.detachment(root, 2, 3),
                             dict(ticks=2, peak=2, first_peak=3, node_ticks=2))
            self.assertIsNone(graph.detachment(root, 0, 0)["first_peak"])
            with census.open("a", encoding="utf8") as out:
                out.write("7,12,12,13,0,0,0,0,0,0,0,0,0\n")
            with self.assertRaisesRegex(ValueError, "invalid colony census"):
                graph.detachment(root, 0, None)

    def test_slot_reuse_and_lost_root(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            def write(name, text):
                (root / (name + ".csv")).write_text(text, encoding="utf8")
            write("nodes", "tick,id,x,y,z,live,connected,parent,strength\n"
                  "0,0,0,7,0,1,1,-1,1\n0,1,1,7,0,1,1,0,78\n0,2,2,7,0,1,1,1,78\n"
                  "0,3,1,7,1,1,1,0,1\n1,3,1,7,1,0,0,-1,0\n2,3,2,7,1,1,1,2,1\n"
                  "3,0,0,7,0,0,0,-1,0\n3,1,1,7,0,1,0,-1,1\n"
                  "3,2,2,7,0,1,0,-1,1\n3,3,2,7,1,1,0,-1,1\n")
            write("strands", "tick,id,mask,band\n0,0,0,0\n0,1,0,0\n0,2,4,1\n"
                  "0,3,9,0\n1,3,0,0\n2,3,9,0\n3,3,0,0\n")
            write("crosslinks", "tick,a,b,present\n0,2,3,1\n1,2,3,0\n")
            write("ticks", "tick,nodes,live,connected,sources,mined,carried,delivered,"
                  "lost,stock,contacts,damage,changes\n" +
                  "".join(f"{t},4,{l},{c},0,0,0,0,0,0,0,0,0\n"
                          for t, (l, c) in enumerate([(4, 4), (3, 3), (4, 4), (3, 0)])))
            all_ticks = list(graph.snapshots(root, 0, None, 1))
            self.assertEqual([a["loss"] for a in all_ticks], [0, 1, 1, 0])
            self.assertEqual(list(graph.snapshots(root, 0, 2, 2)), all_ticks[::2])
            write("crosslinks", "tick,a,b,present\n0,2,3,1\n")
            with self.assertRaises(ValueError):
                list(graph.snapshots(root, 2, 2, 1))

    def test_cuts_are_weighted_by_count_and_empty_intervals_are_explicit(self):
        a = dict(search=4, tips=1, safe=1, through=1)
        b = dict(search=2, tips=2, safe=0, through=3)
        result = graph.summarize([dict.fromkeys(graph.BANDS, a), dict.fromkeys(graph.BANDS, b)])
        self.assertEqual(result["middle"]["safe_pct"], 25)
        self.assertEqual(result["middle"]["mean_search"], 3)
        self.assertEqual(result["outer"]["mean_tips"], 1.5)
        with self.assertRaises(ValueError):
            graph.summarize([])
        with self.assertRaises(ValueError):
            graph.severance({0: [], 1: []}, {1})


if __name__ == "__main__":
    unittest.main()
