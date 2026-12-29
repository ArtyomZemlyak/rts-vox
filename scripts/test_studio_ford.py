"""Small synthetic receipts. Malformed rows are rehashed to exercise the physical checks."""
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import json
import unittest

if __package__:
    from . import studio_ford as ford
else:
    import studio_ford as ford


class TestFord(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.scene = "a"*64
        self.terrain = "b"*16

    def write(self, *, walk=False, edit=None, change=None):
        start, goal = ((38, 32), (20, 23)) if walk else ((20, 23), (20, 41))
        rows = [ford._HEADER]
        for t in range(17):
            x, z = (38-t, 32-t//2) if walk else (20, 23+t)
            wet = int(4 <= t <= 12)
            sole = int(walk)*wet
            bed = 78 if wet else 80
            row = [t, x, bed-4*sole, z, 20 << 32 if t else 0, 0, 0 if walk else 25*wet,
                   1000, 10, 5, 0, 0, bed, 25*wet, 25*wet, 1, int(walk)*3, sole,
                   x if sole else -1, 78 << 32 if sole else -1, z if sole else -1,
                   wet, 25*wet, 100, bed+wet, int(wet and not walk)]
            row.extend([x+1, 78 << 32, z, 78, 78, 25] if wet and not walk else [-1]*6)
            if edit:
                edit(t, row)
            rows.append(",".join(map(str, row)))
        data = ("\n".join(rows)+"\n").encode()
        saved = b"opaque snapshot"
        (self.root / "contact.csv").write_bytes(data)
        (self.root / "wet.bin").write_bytes(saved)
        proof = (
            f"{'Strider' if walk else 'Tank'} terrain={self.terrain} "
            f"start=[{start[0]}, 80, {start[1]}] goal=[{goal[0]}, 80, {goal[1]}] "
            "entered=4 wet_save=8 last_wet=12 wet_ticks=9 arrived=16 units=1000 "
            "restored_tail=abcdef0123456789 workers=1 channel_entered=4 channel_last_wet=12 "
            f"seeded_span_dm=4..13 axis={int(not walk)} footprint=-2..2 radius=2\n"
            f"route={start[0]},{start[1]},{goal[0]},{goal[1]} scene_sha256={self.scene} "
            f"csv_sha256={sha256(data).hexdigest()} wet_sha256={sha256(saved).hexdigest()}\n")
        if change:
            proof = proof.replace(*change)
        (self.root / "verified.txt").write_text(proof, encoding="ascii")

    def load(self):
        return ford.load_trip(self.root, terrain=self.terrain, scene_sha256=self.scene)

    def test_both_actors_reverse_diagonal_and_integer_lane_rounding(self):
        for walk in (False, True):
            self.write(walk=walk)
            result = self.load()
            track = result.pop("track")
            self.assertEqual(len(track), 17)
            self.assertEqual(track[8], [30, 74, 28, 0, 78, .25, 3, 1, 1, 0, 0] if walk else
                             [20, 78, 31, 25, 78, .25, 0, 0, 1, 1, 1])
            self.assertEqual(result, dict(actor="Шагоход" if walk else "Танк", walk=walk,
                delta=405**.5 if walk else 18, first=4, last=12, span=9, enter=4, save=8,
                exit=13, end=16, tail="abcdef0123456789",
                route=[38, 32, 20, 23] if walk else [20, 23, 20, 41]))

    def test_routes_accept_windows_and_a_custom_pair(self):
        args = SimpleNamespace(ford=[[10,23,30,42]], ford_x=[[21,17,31,20]],
                               ticks=600, start=None, goal=None)
        self.assertEqual(list(map(ford._route_points, ford.routes(args))),
                         [[20,23,20,41], [21,18,30,18]])
        args.start = [20,23]
        self.assertRaises(ValueError, ford.routes, args)
        args.goal = [21,41]
        self.assertRaises(ValueError, ford.routes, args)
        args.ford_x = None
        for window in (args.ford, None):
            args.ford = window
            self.assertEqual(ford._route_points(ford.routes(args)[0]), [20,23,21,41])
        args.ticks = 0
        self.assertRaises(ValueError, ford.routes, args)

    def test_portable_launch_text_uses_the_map_and_its_own_start(self):
        root = self.root.resolve()
        record = dict(zones=0, files={})
        command, note, mode = ford.launch_hint(root / "out/Моя карта", root, record)
        self.assertEqual(command, "./scripts/play-range.ps1 -WorldFolder 'out/Моя карта'")
        self.assertIn("обзоре", mode)
        for item in (root.parent / "outside", root / "x;exit", root / "a'b", root / "<tag>"):
            command, note, _ = ford.launch_hint(item, root, record)
            self.assertTrue(command.endswith("'out/map'"))
            self.assertIn("пример", note)
        for record in [dict(files={"source/spawn.json":"hash"}, zones=0), dict(files={}, zones=1)]:
            self.assertIn("управлением", ford.launch_hint(root / "map", root, record)[2])

    def test_release_only_complete_matching_reports(self):
        src, out = self.root / "map", self.root / "report"
        (src / "surface").mkdir(parents=True)
        scene = src / "scene.ron"
        scene.write_text("original")
        (src / "world.json").write_text("{}")
        (src / "surface/survey.bin").write_bytes(b"surface")
        exe = self.root / "probe"
        exe.write_bytes(b"probe")
        record = dict(files={key: ford._hash(src / key) for key in ("scene.ron","surface/survey.bin")})
        meta = dict(ground_key=self.terrain, size_dm=[512,512])
        self.write()
        raw = (self.root / "verified.txt").read_text().split(" scene_sha256=")[0]

        def probe(_, model, dest, *args):
            dest.mkdir()
            for child in ["contact.csv", "wet.bin"]:
                (dest / child).write_bytes((self.root / child).read_bytes())
            (dest / "verified.txt").write_text(raw+"\n", encoding="ascii")
            if model == "strider":
                scene.write_text("changed")

        def run(actors, window):
            ford.prove(src, out, record, meta, "cG5n", [window], actors, 60, exe, probe)

        window = ("--ford",10,23,30,42)
        with self.assertRaisesRegex(ValueError, "requested route"):
            run("tank", ("--ford",10,22,30,42))
        self.assertFalse(out.exists())
        with self.assertRaisesRegex(ValueError, "scene after driving"):
            run("both", window)
        self.assertFalse(out.exists())
        scene.write_text("original")
        run("tank", window)
        summary = json.loads((out / "report.json").read_bytes())
        self.assertEqual(summary["scene_sha256"], ford._hash(scene))
        self.assertEqual(summary["trips"][0]["save"], 8)
        page = (out / "index.html").read_text(encoding="utf8")
        self.assertIn(summary["probe_sha256"], page)
        self.assertNotIn("__RELIEF__", page)
        self.assertNotIn("/*PROOF*/", page)
        self.assertNotIn(str(src), page)
        self.assertNotIn("__MAP_", page)
        self.assertIn("Проиграть запись", page)
        self.assertIn("./scripts/play-range.ps1 -WorldFolder", page)
        self.assertNotIn("href=", page)

    def test_binding(self):
        for name in ("verified.txt", "contact.csv", "wet.bin"):
            self.write()
            with (self.root / name).open("ab") as out:
                out.write(b"x")
            self.assertRaises(ValueError, self.load)
        self.write()
        for terrain, scene in [(self.terrain, "0"*64), ("0"*16, self.scene)]:
            self.assertRaises(ValueError, ford.load_trip, self.root, terrain=terrain, scene_sha256=scene)

    def test_receipt_must_reproduce_both_thirds_and_first_checkpoint(self):
        for old, new in [("channel_entered=4", "channel_entered=5"),
                         ("channel_last_wet=12", "channel_last_wet=11"),
                         ("wet_save=8", "wet_save=9"), ("wet_ticks=9", "wet_ticks=8"),
                         ("axis=1", "axis=0"), ("radius=2", "radius=3"),
                         ("route=20", "route=21"), ("workers=1", "workers=2")]:
            with self.subTest(old=old):
                self.write(change=(old, new))
                self.assertRaises(ValueError, self.load)

    def test_rehashed_inconsistent_rows(self):
        # Tick, pose, mass, water, tank above the bed, actual stance and units.
        for walk, col, value in [(False, 0, 9), (False, 1, 999), (False, 2, 77),
                                 (False, 6, 0), (False, 7, 999), (False, 10, 1100),
                                 (False, 13, 24), (False, 14, 0), (False, 22, 0),
                                 (True, 15, 0), (True, 16, 0), (True, 18, -1),
                                 (True, 21, 0), (True, 23, 101)]:
            with self.subTest(walk=walk, col=col):
                def edit(t, row):
                    if t == 8:
                        row[col] = value
                self.write(walk=walk, edit=edit)
                self.assertRaises(ValueError, self.load)

    def test_tread_surface_gap_and_dry_exit(self):
        def surface(t, row):
            if row[21]:
                row[27] += 1 << 30  # exact surface of a quarter-filled voxel
        self.write(edit=surface)
        self.assertEqual(self.load()["save"], 8)
        for tick, field, value in [(8, 27, (78 << 32)+(1 << 30)+1), (8, 2, 83),
                                   (8, 24, 78), (8, 25, 0), (8, 31, 0), (16, 25, 1)]:
            with self.subTest(field=field, value=value):
                def edit(t, row):
                    if t == tick:
                        row[field] = value
                self.write(edit=edit)
                self.assertRaises(ValueError, self.load)

    def test_wet_neighbours_footprint_and_distinct_majority(self):
        for excluded in ({7}, {9}, {4, 5, 6}, {10, 11, 12}, {5, 6, 10, 11, 12}):
            def sidestep(t, row):
                if t in excluded:
                    row[1] -= 2  # offset +2 lies outside [-2, 2)
            self.write(edit=sidestep)
            self.assertRaises(ValueError, self.load)
        # Repeat a puddle to outnumber dry ticks, but not unique dry positions.
        samples = [(i, i in (0, 5, 6, 7, 11)) for i in range(12)]
        samples[7:7] = [(6, True)] * 12
        self.assertRaisesRegex(ValueError, "majority", ford._proof, samples, 12, 0, 6, 23)


if __name__ == "__main__":
    unittest.main()
