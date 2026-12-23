"""GPU-free checks for the distributed Полигон v2 map and world-kit owners."""
from hashlib import sha256
import json
import re
import unittest

if __package__:
    from . import aaa_live_gallery as live
    from . import aaa_world_gallery as gallery, proving_ground as pg, world_kit as kit
else:
    import aaa_live_gallery as live
    import aaa_world_gallery as gallery
    import proving_ground as pg
    import world_kit as kit


class ProvingGroundTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scene = pg.MAP.read_bytes()
        cls.text = cls.scene.decode("utf8")
        cls.owners = json.loads(pg.BINDINGS.read_bytes())
        cls.spec = json.loads(pg.RECIPE.read_bytes())
        field = re.search(r'origin: \(0,0\), cell: 16, size: \(625,625\),\s*packed: "([0-9a-f]+)"',
                          cls.text)
        if not field or len(field[1]) != 625 * 625 * 4:
            raise ValueError("Expected a complete packed kilometre heightfield")
        raw = bytes.fromhex(field[1])
        cls.samples = [int.from_bytes(raw[i:i+2], "big") for i in range(0, len(raw), 2)]

    def test_combat_camera_fixture_only_changes_two_squads(self):
        trial = pg.frontline_scene(self.scene)
        old, new = self.scene.splitlines(), trial.splitlines()
        changes = [(a, b) for a, b in zip(old, new, strict=True) if a != b]
        self.assertEqual(len(changes), 8)
        self.assertTrue(all(b"allied:" in a and b"allied:" in b for a, b in changes))
        for kind in (b"EclipseT1", b"AegisVortexT1", b"BehemothT3", b"NimbusT4"):
            for team in (b"true", b"false"):
                self.assertEqual(trial.count(b"kind: " + kind + b", allied: " + team), 1)
        with self.assertRaisesRegex(ValueError, "opening unit"):
            pg.frontline_scene(trial)

    def test_published_scene_and_owners(self):
        battle, solo, recipe = pg.scenes()
        self.assertEqual(sha256(self.scene).digest(), sha256(battle).digest())
        self.assertEqual(recipe, self.spec)
        self.assertIn(b"battle: false", solo)
        self.assertNotIn(b"economy:", solo)
        for scene, jobs in ((self.scene, 1), (solo, 2)):
            parts = kit.compile_kit(self.spec, scene, jobs)
            self.assertEqual(parts["owners.bin"], pg.BINDINGS.read_bytes())
            self.assertEqual(parts["mesh.bin"], (pg.HOME / "mesh.bin").read_bytes())
        blocks, ground = kit.legacy._parse_scene_blocks_and_ground(self.text)
        self.assertEqual(self.owners["blocks"], blocks)
        self.assertEqual(self.owners["ground"], ground)
        self.assertEqual(len(blocks), 97 + sum(len(b[2]) for b in pg.BASINS) + 4*len(pg.GROVES))
        self.assertLessEqual(len(blocks), 384)
        self.assertEqual(sum(bool(k) for k in self.owners["kinds"]), 89 + 4*len(pg.GROVES))
        for block, kind in zip(blocks, self.owners["kinds"], strict=True):
            self.assertEqual(bool(kind), block[6] not in (0, 11))
            for lo, hi, limit in zip(block[:3], block[3:6], (10000, 1024, 10000)):
                self.assertTrue(0 <= lo < hi <= limit)

    def heights(self, x, z, u, w):
        # Include every sample contributing to bilinear interpolation over
        # this half-open rectangle, including its outermost corners.
        return {self.samples[j*625+i] >> 4
                for j in range((z-8)//16, (w-9)//16+2)
                for i in range((x-8)//16, (u-9)//16+2)}

    def ground_at(self, x, z):
        # Match RangeHeightfield::height at voxel resolution. Round only
        # once, after interpolating both axes around the sample centres.
        i, dx = divmod(x-8, 16)
        j, dz = divmod(z-8, 16)
        k = j*625+i

        def row(index):
            return (self.samples[index] >> 4)*(16-dx) + (self.samples[index+1] >> 4)*dx

        return (row(k)*(16-dz) + row(k+625)*dz + 128)//256

    def test_terrain(self):
        self.assertIn("authored_surface: true", self.text)
        self.assertIn("procedural_relief: false", self.text)
        self.assertTrue(all(0 < v >> 4 < 1024 and v & 15 in (0, 6, 7, 8, 10)
                            for v in self.samples))
        self.assertLessEqual(len(pg.WOODS), 16)
        self.assertTrue(all(1 <= d <= 100 and 0 <= x < u <= 10000 and 0 <= z < w <= 10000
                            for x,z,u,w,d in pg.WOODS))
        self.assertGreater(max(self.heights(5300,4400,5900,4700)), 460)
        for x in (5304,5480,5640,5816):
            self.assertGreater(min(self.heights(x,3890,x+1,3900)), 292)

    def test_ownership_preflight_rejects_a_shifted_stem(self):
        table = json.loads(pg.BINDINGS.read_bytes())
        scene = pg.MAP.read_bytes()
        self.assertEqual(kit.check_bindings(scene, pg.BINDINGS.read_bytes()), len(table["blocks"]))
        index = table["kinds"].index("pine")
        table["blocks"][index][1] += 3
        with self.assertRaisesRegex(ValueError, f"owner {index} "):
            kit.check_bindings(scene, json.dumps(table))

    def test_survey_and_erosion_follow_terrain(self):
        source = bytes.fromhex(pg.heightfield(apply_erosion=False))
        residual, masks = pg.erosion_for(source)
        stride = pg.SIDE//pg.CELL
        count = stride**2
        self.assertEqual(len(residual), count)
        self.assertEqual(len(masks), 2*count)
        self.assertLessEqual(max(map(abs, residual)), 14)
        self.assertGreater(sum(d != 0 for d in residual), count//30)
        for k, dh in enumerate(residual):
            v = (source[2*k]<<8 | source[2*k+1]) + (dh<<4)
            if self.samples[k] != v:
                self.fail(f"Stale physical relief at {k%stride}, {k//stride}")
        for road in pg.ROADS:
            self.assertTrue(all(residual[j*stride+i] == 0
                                for i,j,d in pg.road_distances(road,96)))
        for (x,z,u,w), *_ in pg.BASINS:
            for j in range(z//pg.CELL-1,w//pg.CELL+2):
                for i in range(x//pg.CELL-1,u//pg.CELL+2):
                    self.assertEqual(residual[j*stride+i], 0)
        # The shader reads the ground survey as eight RGBA layers.
        survey = (pg.HOME/'range-ground.bin').read_bytes()
        self.assertEqual(survey[:8], b'RTSVGS03')
        self.assertEqual(len(survey), 80 + count*32)
        survey = survey[80:]
        floor = survey[16*count:20*count]
        water = survey[24*count:28*count]
        for x,z,values in [(pg.LAKE_X,pg.LAKE_Z,[220,163,115,255]),
                           (pg.POND_X,pg.POND_Z,[69,42,35,0])]:
            first = 4*(z//16*stride+x//16)
            self.assertEqual(list(water[first:first+4]),values)
        for channel in range(4):
            self.assertGreater(max(floor[channel::4]), 155)
        for x,z in [(pg.LAKE_X,pg.LAKE_Z),(pg.POND_X,pg.POND_Z)]:
            self.assertEqual(floor[4*(z//16*stride+x//16)+2], 255)
        for cx, cz, *_ in pg.RIDGE_SPURS:
            k = cz//pg.CELL*stride + cx//pg.CELL
            self.assertEqual(int.from_bytes(survey[4*k+2:4*k+4],'little'), self.samples[k]>>4)

    def test_forest_mask_avoids_vertical_faces(self):
        masks = re.findall(r'habitat: "([0-9a-f]+)"', self.text)
        self.assertEqual(len(masks),len(pg.WOODS))
        covered = cliffs = 0
        for rect, cover in zip(pg.WOODS,masks,strict=True):
            x,z,x1,z1,_ = rect
            w = (x1+27)//28 - x//28
            self.assertEqual(len(cover),w*((z1+27)//28-z//28))
            if not (2480 <= x < 6400 and 2800 < z < 4960):
                continue
            for i, density in enumerate(cover):
                cx,cz = x//28+i%w, z//28+i//w
                seed = (cx*73856093 ^ cz*19349663) & 0xFFFFFFFF
                u,v = 28*cx+8+seed%11, 28*cz+8+(seed>>7)%11
                dx = self.ground_at(u+10,v)-self.ground_at(u-10,v)
                dz = self.ground_at(u,v+10)-self.ground_at(u,v-10)
                if dx*dx+dz*dz > 17**2:
                    self.assertEqual(density, "0")
                    cliffs += 1
                covered += int(density != "0")
        self.assertGreater(cliffs, 100)
        self.assertGreater(covered, 500)

    def test_backstop_spurs(self):
        # Sample the published surface. Each rib should crest in exposed
        # rock and fall away on both sides within 4.8 m.
        for x,z,*_ in pg.RIDGE_SPURS:
            with self.subTest(x=x, z=z):
                crest = self.ground_at(x,z)
                self.assertEqual(self.samples[z//16*625+x//16] & 15, 6)
                self.assertEqual(crest, max(self.ground_at(x,w) for w in range(4344,4800,pg.CELL)))
                for dx in (-48,48):
                    self.assertGreaterEqual(crest - self.ground_at(x+dx,z), 16)

    def test_broken_crests_and_grassed_pond_banks(self):
        for axis, _, end in pg.BERMS:
            rows = range(3848, end-54, pg.CELL)
            crests = [self.ground_at(axis, z) for z in rows]
            self.assertGreaterEqual(max(crests) - min(crests), 5)
            self.assertGreater(min(crests), pg.GROUND + 20)
            shoulders = [self.ground_at(axis-32, z) - self.ground_at(axis+32, z) for z in rows]
            self.assertLess(min(shoulders), -3)
            self.assertGreater(max(shoulders), 3)
            self.assertEqual({self.samples[z//16*625+axis//16] & 15 for z in rows}, {7})
        bank = [self.samples[z//16*625+x//16] & 15
                for x in range(pg.POND_X-160, pg.POND_X+161, pg.CELL)
                for z in range(pg.POND_Z-160, pg.POND_Z+161, pg.CELL)
                if 76**2 < (x-pg.POND_X)**2 + (z-pg.POND_Z)**2 < 145**2]
        self.assertGreater(bank.count(7), len(bank)*.6)
        self.assertTrue({6, 10}.issubset(bank))

    def test_contiguous_water_fills(self):
        boxes = [b for b in self.owners["blocks"] if b[6] == 11]
        self.assertLessEqual(sum((u-x)*(v-y)*(w-z) for x,y,z,u,v,w,_ in boxes), 262144)
        for (x,z,u,w), level, cuts in pg.BASINS:
            layers, boxes = boxes[:len(cuts)], boxes[len(cuts):]
            depth = {(a,b): level-self.ground_at(a,b) for a in range(x,u) for b in range(z,w)}
            wet = {p for p,d in depth.items() if d > 0}
            self.assertTrue(all(x < a < u-1 and z < b < w-1 for a,b in wet))
            self.assertEqual(max(depth.values()), cuts[-1])
            self.assertGreater(len(wet), (u-x)*(w-z)//2)
            for (a,y,b,c,v,d,_), start, end in zip(layers, (0,)+cuts[:-1], cuts, strict=True):
                self.assertEqual((v,y), (level-start,level-end))
                self.assertTrue(x <= a < c <= u and z <= b < d <= w)
                self.assertTrue(all(a <= i < c and b <= j < d for (i,j),h in depth.items() if h>start))
            todo = [next(iter(wet))]
            while todo:
                a,b = todo.pop()
                if (a,b) in wet:
                    wet.remove((a,b))
                    todo.extend(((a-1,b), (a+1,b), (a,b-1), (a,b+1)))
            self.assertEqual(len(wet), 0)
        self.assertFalse(boxes)

    def test_shelved_pond(self):
        x,z,u,w = pg.POND_BOX
        v = pg.GROUND+pg.WATERLINE
        y = v-27
        self.assertLess(v, pg.GROUND)
        self.assertLessEqual((u-x)*(v-y)*(w-z), 262144)
        # Seeding skips solid terrain. A dry border on every side means
        # no visible face of the water can be a clipped box edge.
        depth = {(a,b): v-self.ground_at(a,b) for a in range(x,u) for b in range(z,w)}
        wet = {p for p,d in depth.items() if d > 0}
        self.assertTrue(all(x < a < u-1 and z < b < w-1 for a,b in wet))
        self.assertGreater(len(wet), (u-x)*(w-z)//2)
        self.assertEqual(max(depth.values()), v-y)
        self.assertEqual(depth[pg.POND_X,pg.POND_Z], 27)
        self.assertGreater(sum(0 < d <= 5 for d in depth.values()), len(wet)//4)
        self.assertGreater(sum(d >= 20 for d in depth.values()), len(wet)//20)

        seen = set()
        todo = [(pg.POND_X, pg.POND_Z)]
        while todo:
            a,b = todo.pop()
            if (a,b) in seen:
                continue
            seen.add((a,b))
            for q in ((a-1,b), (a+1,b), (a,b-1), (a,b+1)):
                self.assertLessEqual(abs(depth[a,b]-depth[q]), 1)
                if q in wet:
                    todo.append(q)
                else:
                    self.assertEqual(self.samples[q[1]//16*625+q[0]//16] & 15, 10)
        self.assertEqual(seen, wet)
        # The eastern bank curves inward between the two lobes.
        east = [max(a for a,b in wet if b == pg.POND_Z+dz) for dz in (-32,0,32)]
        self.assertLess(east[1]+6, min(east[0],east[2]))

    def test_shore_rocks(self):
        x,z,u,w = pg.POND_BOX
        v = pg.GROUND+pg.WATERLINE
        mounds = self.text.split("    mounds: [", 1)[1].split("],", 1)[0]
        rocks = re.findall(r'min: \((\d+),(\d+),(\d+)\), max: \((\d+),(\d+),(\d+)\)', mounds)
        self.assertEqual(len(rocks), 8)
        self.assertIn(f"rock_mounds: {list(range(len(rocks)))}", self.text)
        for rock in rocks:
            a,lo,b,c,hi,d = map(int, rock)
            self.assertTrue(lo <= v < pg.GROUND < hi)
            self.assertTrue(x-32 <= a < c <= u+32 and z-32 <= b < d <= w+32)
            self.assertGreaterEqual(min(self.ground_at(i,j) for i in range(a,c) for j in range(b,d)), v)

    def test_western_pass(self):
        # Cross the high ridge on both sides of the spur. The engine's
        # short grade must meet a low shoulder, with hills still beyond it.
        for x,z in ((3297,5700), (3405,5540), (3513,5380)):
            for side in (-1,1):
                profile = [self.ground_at(x+side*d,z+side*d)-pg.GROUND
                           for d in range(0,401,16)]
                self.assertEqual(profile[:5], [0]*5)
                self.assertGreater(max(profile), 50)
                self.assertLessEqual(max(abs(a-b) for a,b in zip(profile,profile[1:])), 25)

    def test_bases_and_firing_lines(self):
        self.assertIn("battle: true", self.text)
        self.assertIn("ai: Some((", self.text)
        units = re.findall(r'kind: (\w+), allied: (true|false), at: \((\d+),(\d+),(\d+)\)', self.text)
        for side in ("true", "false"):
            kinds = [k for k,s,*_ in units if s == side]
            self.assertEqual(len(kinds), 13)
            self.assertTrue({"Commander","Base","Tank","Crawler","KilFactoryT1"} <= set(kinds))
        for _,_,x,y,z in units:
            x,y,z = int(x),int(y),int(z)
            self.assertEqual(self.heights(x-48,z-48,x+49,z+49), {y})
            self.assertFalse(any(a <= x < b and c <= z < d for a,c,b,d,_ in pg.WOODS))
        for x, target in ((5400,4026), (5560,4136), (5720,4206)):
            self.assertIn(f"spawn: ({x},290,3570), target: ({x},290,{target})", self.text)
            self.assertEqual(self.heights(x-12,3570,x+13,target), {pg.GROUND})
            hits = [(z,m) for a,b,z,u,v,w,m in self.owners["blocks"]
                    if a <= x < u and b <= 290 < v and w > 3570 and m]
            self.assertEqual(min(hits), (target-1, 3))

    def test_groves_keep_support_and_clear_sightlines(self):
        blocks = self.owners["blocks"]
        self.assertEqual(len(pg.GROVES), 64)
        for i, (x,z,h) in enumerate(pg.GROVES):
            start = len(blocks) - 4*len(pg.GROVES) + i*4
            tree = blocks[start:start+4]
            self.assertEqual([box[-1] for box in tree], [5,4,4,4])
            self.assertEqual(self.owners["kinds"][start:start+4], ["pine"]*4)
            self.assertEqual(tree[0][1], self.ground_at(x,z))
            # The hangar zone clamps ground after heightfield sampling.
            if 5850 <= x < 6360 and 3390 <= z < 4020:
                self.assertEqual(tree[0][1], pg.GROUND)
            self.assertEqual(tree[-1][4] - tree[0][1], h)
            for a,b in zip(tree,tree[1:]):
                self.assertEqual(a[4], b[1])
            for box in tree:
                lo,y,z0,hi,top,z1,_ = box
                for other in blocks[:start]:
                    if not other[-1]:
                        continue
                    a,b,c,u,v,w,_ = other
                    self.assertFalse(lo < u and hi > a and y < v and top > b
                                     and z0 < w and z1 > c, (i,box,other))
                for lane in (5400,5560,5720):
                    self.assertFalse(lo < lane+12 and hi > lane-12 and z0<4210 and z1>3460)

    def test_range_modules(self):
        if __package__:
            from .world_recipes import range_industrial
        else:
            from world_recipes import range_industrial
        packed = range_industrial.build()
        self.assertEqual(packed, range_industrial.DEST.read_bytes())
        self.assertLess(len(packed), 6_000_000)
        self.assertEqual((pg.HOME / 'range-sky.bin').stat().st_size, 4096*1024*2)

    def test_open_conifer_keeps_the_stem_pivot_and_lod_envelopes(self):
        if __package__:
            from .world_recipes import conifers, nature
        else:
            from world_recipes import conifers, nature
        budgets = [(624, 324, 48), (702, 354, 48), (396, 210, 36)]
        for form, counts in enumerate(budgets):
            for lod, envelope in enumerate(nature.PINE_BOUNDS):
                x, y, z = envelope
                scale = (1., .91, .97)[form]
                bounds = (tuple(c * scale for c in x), ((y[0], .035, .224)[form], y[1]),
                          tuple(c * scale for c in z))
                verts = conifers.pine(lod, form)
                self.assertEqual(len(verts), counts[lod] * 3)
                for axis, (low, high) in enumerate(bounds):
                    self.assertAlmostEqual(min(v[axis] for v in verts), low)
                    self.assertAlmostEqual(max(v[axis] for v in verts), high)
                for v in verts:
                    self.assertAlmostEqual(sum(c*c for c in v[3:6]), 1.)
                    self.assertTrue(all(.0 < c < 1. for c in v[6:8]))
        with self.assertRaises(ValueError):
            conifers.pine(0, 3)

    def test_gallery_pair(self):
        scene, = [s for s in gallery.SCENES if s.path == pg.MAP]
        self.assertEqual(scene.looks, ("golden", "dusk"))
        self.assertEqual(gallery.LIMIT, 5_000_000)
        images = {(s.slug, look): look.encode() for s in gallery.SCENES for look in s.looks}
        page = gallery.sized_gallery(images)
        self.assertLess(len(page), gallery.LIMIT)
        for look in scene.looks:
            self.assertIn(f'{scene.title} · {look.title()}'.encode(), page)


class LiveGalleryTests(unittest.TestCase):
    def test_concrete_apron_preserves_overview(self):
        # Original formation bounds projected onto the two overview axes.
        # Express them in the same integer basis as the pours. Flagship's
        # vertical bounds fit the viewport, so its original aim stays fixed.
        reference = {
            "titans-parade": (-19384.43, 55771.49, -548, 36387.06),
            "flagship-armada": (-8728.43, 12376.77, 1255, 3742.18),
            "citadel-industrial": (-25254.43, 53173.77, -778.5, 27919.34),
            "live-battle-dusk": (-15509.93, 15277.03, 1337.5, -232.9),
        }
        for scene in live.SCENES:
            with self.subTest(scene=scene.slug):
                floor = live.APRON[scene.slug]
                ron = live.scenario(scene)
                self.assertEqual(ron.count("material:2)"), len(floor))
                half = scene.side // 2
                limit = half if scene.battle else half - 128
                for a, b, c, d in floor:
                    self.assertTrue(-limit <= a < b <= limit and -limit <= c < d <= limit)
                for _, x, z, _ in scene.units:
                    self.assertTrue(any(a <= x-half < b and c <= z-half < d for a, b, c, d in floor))
                bottom, top, across, up = reference[scene.slug]
                corners = [(x, z) for a,b,c,d in floor for x in (a,b) for z in (c,d)]
                right = [64*x + 31*z for x,z in corners]
                vertical = [31*x - 64*z for x,z in corners]
                # The slab spans one voxel in Y, centred at 79.5 dm.
                dy = .5 * (64**2 + 31**2) / 50
                self.assertAlmostEqual(min(right) + max(right), across, delta=.51)
                self.assertAlmostEqual(min(bottom, min(vertical)-dy) + max(top, max(vertical)+dy),
                                       up, delta=.51)


if __name__ == "__main__":
    unittest.main()
