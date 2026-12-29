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
        cls.packed = field[1]
        cls.patches = tuple(pg.cliffs.Patch((int(x),int(z)),int(cell),(int(w),int(d)),bytes.fromhex(data))
                            for x,z,cell,w,d,data in re.findall(
                                r'origin: \((\d+),(\d+)\), cell: (\d+), size: \((\d+),(\d+)\), offsets: "([0-9a-f]+)"',
                                cls.text))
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

        return (row(k)*(16-dz) + row(k+625)*dz + 128)//256 + sum(p.at(x,z) for p in self.patches)

    def test_patch_rounding_and_validation(self):
        for centre in (-127, -3, -1, 1, 3, 127):
            p = pg.cliffs.Patch.from_samples((8, 24), 2, (3, 3), [0]*4+[centre]+[0]*4)
            self.assertEqual(p.at(10,26),centre)
            self.assertEqual(p.at(9,26), (1 if centre > 0 else -1)*((abs(centre)+1)//2))
            self.assertEqual(p.at(8,26),0)
            self.assertEqual(p.at(10,24),0)
            self.assertEqual(p.at(12,26),0)
            self.assertEqual(p.at(100,300),0)
        for k in (0, 1, 3, 5, 6, 8):
            bad = [0]*9
            bad[k] = 1
            with self.assertRaisesRegex(ValueError, "outer ring"):
                pg.cliffs.Patch.from_samples((8,24),2,(3,3),bad)
        with self.assertRaisesRegex(ValueError, "signed byte"):
            pg.cliffs.Patch.from_samples((8,24),2,(3,3),[0]*4+[128]+[0]*4)

    def test_patch_face_limits_retain_anchors_and_do_not_steepen_old_breaks(self):
        w = 17
        base = [250 + (38 if i%w > 10 else 0) + (i//w) for i in range(w*7)]
        source = [0 if i%5 == 0 else 126 - (i * 43)%254 for i in range(len(base))]
        offsets = list(source)
        pg.cliffs.bound_faces(base, offsets, w, 2)
        twice = offsets.copy()
        pg.cliffs.bound_faces(base, twice, w, 2)
        self.assertEqual(offsets, twice)
        for i,k in enumerate(offsets):
            self.assertTrue(min(0,source[i]) <= k <= max(0,source[i]))
            for dx,dz,jump in ((1,0,10),(0,1,10),(1,1,16),(-1,1,16)):
                j = i+dz*w+dx
                if 0 <= i%w+dx < w and j < len(base):
                    old = base[i]-base[j]
                    self.assertLessEqual(abs(old + k-offsets[j]),max(abs(old),jump))

    def test_published_relief_is_local_smooth_and_matches_the_generator(self):
        authored = pg.finished_terrain(self.packed)
        self.assertEqual(authored.patches,self.patches)
        self.assertEqual([p.cell for p in self.patches],[2,2,1,4,8,8])
        for p in self.patches:
            minimum = 18_000 if p.cell == 8 else 20_000
            self.assertGreater(sum(n != 0 for n in p.offsets),minimum)
            self.assertIn(p.ron(),self.text)
        for x,z,_ in pg.GROVES:
            self.assertEqual(authored.offset(x,z),0)
        for rect,_,_ in pg.BASINS:
            x,z,u,v = rect
            for i in range(x,u,3):
                for j in range(z,v,3):
                    self.assertEqual(authored.offset(i,j),0)
        # Match the 40 cm far stencil. A diagonal rise above 8 times the
        # spacing would force a return to the block outline.
        p = self.patches[1]
        x,z = p.origin
        w,d = p.size
        rows = [[self.ground_at(i,j) for i in range(x+2,x+w*2-2,4)]
                for j in range(z+2,z+d*2-2,4)]
        biggest = max(abs(a-b) for r0,r1 in zip(rows,rows[1:])
                      for pair in ((r0,r1),(r0,r1[1:]),(r0[1:],r1),(r0[1:],r0))
                      for a,b in zip(*pair))
        self.assertLessEqual(biggest, 32)

    def test_north_shelves_lock_to_the_grade_and_stay_above_the_road(self):
        patch = self.patches[3]
        packed = bytes.fromhex(self.packed)
        record = pg.erosion_payload()[-pg.headland.RECORD:]
        self.assertEqual(pg.headland.read(packed, record), patch)
        with self.assertRaisesRegex(ValueError, "North relief mismatch"):
            pg.headland.read(packed[2:]+packed[:2], record)
        with self.assertRaisesRegex(ValueError, "North relief mismatch"):
            pg.headland.read(packed, record[:125]+bytes([record[125]^1])+record[126:])
        x,z = patch.origin
        w,_ = patch.size
        face = cut = 0
        margin = 1.e9
        for i,k in enumerate(memoryview(patch.offsets).cast('b')):
            if k:
                a,b = x + i%w * patch.cell, z + i//w * patch.cell
                margin = min(margin,b-.4476*(a-5780)-7180)
                face += k>=55
                cut += k<=-10
        self.assertGreater(margin, 222.)
        self.assertGreater(face, 5000)
        self.assertGreater(cut, 2000)

    def test_northern_fir_stands_have_supported_roots_and_open_gaps(self):
        cover = re.findall(r'habitat: "([0-9a-f]+)"',self.text)[pg.WOODS.index(pg.NORTH_WOOD)]
        x,z,u,_,d = pg.NORTH_WOOD
        width = (u+27)//28 - x//28
        west = north = 0
        for i,n in enumerate(cover):
            if n=="0":
                continue
            cx,cz = x//28+i%width, z//28+i//width
            a,b = pg.tree_position(cx,cz)
            seed = (cx*73_856_093 ^ cz*19_349_663) & 0xFFFFFFFF
            if seed%100 >= (d*int(n,16)+7)//15:
                continue
            if a<pg.WEST_LIMIT:
                self.assertTrue(pg.west_cell(a,b))
                west += 1
                continue
            north += 1
            self.assertGreater(b-.4476*(a-5780)-7180, 240.)
            self.assertTrue(5400<a<7232 and 7748<b<9560)
            here = self.ground_at(a,b)
            plate = [self.ground_at(a+dx,b+dz)-here for dx,dz in (
                (11,0),(-11,0),(0,11),(0,-11),(8,8),(-8,8),(8,-8),(-8,-8))]
            self.assertGreater(min(plate),-12)
            self.assertLess(max(plate),18)
        self.assertGreater(west,4000)
        self.assertTrue(100<north<225)

    def test_foreland_uses_the_same_profile_and_leaves_both_zones_level(self):
        a,b = self.patches[-2:]
        w,d = a.size
        self.assertEqual(a.size,b.size)
        self.assertEqual(a.offsets,b.offsets[::-1])
        self.assertEqual(tuple(pg.SIDE-i-(n-1)*a.cell for i,n in zip(a.origin,a.size)), b.origin)
        values = [(v^128)-128 for v in a.offsets]
        self.assertTrue(-16 <= min(values) < -5)
        self.assertTrue(68 < max(values) <= 100)
        # One complete 8 dm interval clear of the 55 m levelled zones,
        # including the left and bottom sides of each half-open rectangle.
        for j in range(d):
            for i in range(w):
                if a.origin[0]+i*a.cell >= 536 and a.origin[1]+j*a.cell >= 536:
                    self.assertEqual(values[j*w+i],0)
        for t in range(550,2100):
            self.assertEqual(a.at(550,t),0)
            self.assertEqual(a.at(t,550),0)
            self.assertEqual(b.at(pg.SIDE-550,pg.SIDE-t),0)
            self.assertEqual(b.at(pg.SIDE-t,pg.SIDE-550),0)

    def test_ridge_caps_expose_stone_and_suppress_regrowth(self):
        stride = pg.SIDE//pg.CELL
        survey = (pg.HOME/'range-ground.bin').read_bytes()
        offset = 80 + 2*stride*stride*4
        for start in (0,stride-130):
            cells = [offset+4*(z*stride+x) for z in range(start,start+130)
                     for x in range(start,start+130)]
            rock = [survey[i] for i in cells if survey[i+1]>155]
            plain = [survey[i] for i in cells if survey[i+1]<33]
            self.assertGreater(len(rock),1100)
            self.assertLess(sum(rock)/len(rock),.31*sum(plain)/len(plain))

    def test_runoff_conserves_each_bank_and_leaves_clearance(self):
        p = self.patches[2]
        x,z = p.origin
        w,d = p.size
        self.assertEqual(p.cell,1)
        self.assertEqual(x+w-1,5880)
        self.assertEqual(z+d-1,4340)
        signed = p.offsets.translate(bytes((v+128) % 256 for v in range(256)))
        values = [b-128 for b in signed]
        self.assertLess(min(values),-3)
        self.assertGreater(max(values),3)
        self.assertGreater(sum(k for k in values if k>0),60_000)
        centres = (5400,5560,5720)
        for j in range(d):
            v = z+j
            row = values[j*w:(j+1)*w]
            # Test the final decimetre topology, including interpolated
            # rows and both ends of a cross-section at the firing lane.
            for left,right in zip((x,*centres),(*centres,x+w)):
                self.assertEqual(sum(row[left-x:right-x]),0)
            for cx,cz in zip(centres,(4030,4140,4210)):
                gap = 55 if cz-18<=v<=cz+70 else 32
                self.assertFalse(any(row[cx-gap-x:cx+gap+1-x]))
            if v < 4020:
                self.assertFalse(any(row[5850-x:]))
            if v <= 3826:
                self.assertFalse(any(row[:5257-x]))
        for cx,cz,_ in pg.GROVES:
            if x<=cx<x+w and z<=cz<z+d:
                self.assertFalse(any(p.at(i,j)
                                     for i in range(cx-4,cx+5) for j in range(cz-4,cz+5)))

    def test_habitat_is_sampled_at_the_same_roots_as_simulation(self):
        self.assertIn("    scattered_forest: true,", self.text)
        for cx,cz,x,z in [(0,0,15,12),(1,4,46,137),(27,38,775,1084),
                          (190,98,5342,2765),(290,340,8138,9540),
                          (316,336,8865,9428),(357,357,9997,10021)]:
            self.assertEqual(pg.tree_position(cx,cz),(x,z))
            self.assertEqual((x//28,z//28),(cx,cz))

    def test_cut_for_a_stem_matches_simulation_around_two_bends(self):
        # Natural height from the survey with offsets, followed by height
        # of the same column from landscape-sample --window. Several plants
        # passed a 0.4 slope in the source but faced grades over 3 in play.
        for x,z,natural,expected in (
                (6936,5059,377,377),(6936,5011,375,343),(6914,5013,382,327),
                (6885,5045,389,330),(6896,5008,387,305),(6769,5135,453,302),
                (6813,4886,462,405),(5728,6545,511,401),(5710,6541,509,366),
                (5735,6514,503,335)):
            self.assertEqual(pg.roadbed_y(x,z,natural),expected,(x,z))
        # One horizontal road is 8 m wide. A one-decimetre rise rounds
        # up exactly 4 m past the verge. Depressions stay below the datum.
        for dz,y in [(0,0),(40,0),(79,0),(80,1),(81,1),(120,1)]:
            self.assertEqual(pg.roadbed_y(5920,3240+dz,273),272+y)
            self.assertEqual(pg.roadbed_y(5920,3240+dz,260),260)

    def test_habitat_respects_the_final_road_cut_on_all_verges(self):
        masks = re.findall(r'habitat: "([0-9a-f]+)"',self.text)
        supported = rejected = 0
        for (x,z,x1,_,_),cover in zip(pg.WOODS,masks,strict=True):
            w = (x1+27)//28 - x//28
            for i, density in enumerate(cover):
                u,v = pg.tree_position(x//28+i%w,z//28+i//w)
                if (u//128,v//128) not in pg.VERGES:
                    continue
                here = self.ground_at(u,v)
                cut = pg.roadbed_y(u,v,here)
                if cut == here:
                    continue
                def y(a,b):
                    return pg.roadbed_y(u+a,v+b,self.ground_at(u+a,v+b))
                dx,dz = y(10,0)-y(-10,0), y(0,10)-y(0,-10)
                if dx*dx+dz*dz >= 17**2:
                    self.assertEqual(density,"0",(u,v))
                    rejected += 1
                elif density != "0":
                    near = [y(a,b)-cut for a,b in
                            ((11,0),(-11,0),(0,11),(0,-11),(8,8),(-8,8),(8,-8),(-8,-8))]
                    self.assertGreater(min(near),-12)
                    self.assertLess(max(near),18)
                    supported += 1
        self.assertGreater(rejected,100)
        self.assertGreater(supported,30)

    def test_upland_forest_checks_root_support_and_manual_stem_clearance(self):
        masks = re.findall(r'habitat: "([0-9a-f]+)"',self.text)
        admitted = set()
        for (x,z,x1,_,_),cover in zip(pg.WOODS,masks,strict=True):
            w = (x1+27)//28 - x//28
            for i, density in enumerate(cover):
                if density=="0":
                    continue
                cx,cz = x//28+i%w, z//28+i//w
                u,v = pg.tree_position(cx,cz)
                if (4690<u<6520 and 4260<v<5080) or (2460<u<4110 and 3500<v<5020):
                    admitted.add((u,v))
        self.assertGreater(len(admitted),300)
        for u,v in admitted:
            self.assertGreater(min((u-x)**2+(v-z)**2 for x,z,_ in pg.GROVES),24**2)
            here = self.ground_at(u,v)
            rel = [self.ground_at(u+a,v+b)-here for a,b in
                   ((11,0),(-11,0),(0,11),(0,-11),(8,8),(-8,8),(8,-8),(-8,-8))]
            self.assertGreater(min(rel),-16)
            self.assertLess(max(rel),29)

    def test_scree_moves_only_available_material_on_the_bake_grid(self):
        origin, size = (3610,3850), (12,12)
        # Centre of the cut in a synthetic 2 m patch. The movable part
        # occupies high ground only, the outer ring must stay fixed.
        samples = [0]*144
        samples[6*12+6] = 14
        pg.cliffs.settle_scree(lambda x,z: 0,samples,origin,2,size)
        self.assertEqual(sum(samples),14)
        self.assertLess(samples[6*12+6],14)
        self.assertGreaterEqual(min(samples),0)
        pg.cliffs.Patch.from_samples(origin,2,size,samples)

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
        residual, masks, soil = pg.erosion_fields(source)
        stride = pg.SIDE//pg.CELL
        count = stride**2
        self.assertEqual(len(residual), count)
        self.assertEqual(len(masks), 2*count)
        self.assertEqual(len(soil), count)
        self.assertLess(min(soil), 24)
        self.assertGreater(max(soil), 218)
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
        # Lighting grids, four ridge quadrants, floodplain and scree.
        survey = (pg.HOME/'range-ground.bin').read_bytes()
        self.assertEqual(survey[:8], b'RTSVGS10')
        self.assertEqual(len(survey), 80 + count*96)
        survey = survey[80:]
        catchment = survey[88*count:92*count]
        transport = survey[92*count:96*count]
        for channel in range(4):
            self.assertGreater(sum(v>50 for v in transport[channel::4]), count//40)
        for channel in range(4):
            self.assertGreater(sum(v>50 for v in catchment[channel::4]), count//40)
        for x,z in [(pg.LAKE_X,pg.LAKE_Z),(pg.POND_X,pg.POND_Z)]:
            k = 4*(z//pg.CELL*stride+x//pg.CELL)
            self.assertEqual(catchment[k:k+4],bytes(4))
            self.assertEqual(transport[k:k+4],bytes(4))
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
                u,v = pg.tree_position(cx,cz)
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
        # Budgets include both the sheltered and exposed tree. At long
        # range no extra woody triangles should enter the standing pair.
        budgets = (
            ((1182, 348, 48, 951), (1072, 318, 42, 834)),
            ((1350, 342, 48, 936), (1254, 318, 44, 810)),
            ((694, 222, 36, 636), (650, 210, 34, 576)),
        )
        for form, pair in enumerate(budgets):
            for variant, counts in enumerate(pair):
                for lod, (x, y, z) in enumerate(nature.PINE_BOUNDS):
                    scale = (1., .91, .97)[form]
                    bounds = (tuple(c * scale for c in x), ((y[0], .035, .224)[form], y[1]),
                              tuple(c * scale for c in z))
                    verts = conifers.pine(lod, form, variant)
                    self.assertEqual(len(verts), counts[lod] * 3)
                    for axis, (low, high) in enumerate(bounds):
                        self.assertAlmostEqual(min(v[axis] for v in verts), low)
                        self.assertAlmostEqual(max(v[axis] for v in verts), high)
                    for v in verts:
                        self.assertAlmostEqual(sum(c*c for c in v[3:6]), 1.)
                        self.assertTrue(all(.0 < c < 1. for c in v[6:8]))
                    if lod == 0:
                        cells = {int(p[6]*2) + 2*int(p[7]*2) for p in verts}
                        self.assertEqual(cells, {1, 2} if form == 1 else {0, 2, 3})
                stem = conifers.stems(form, variant)
                trunk = nature.pine_trunk()
                self.assertEqual(stem[:len(trunk)], trunk)
                self.assertEqual(len(stem), 3 * counts[3])
                self.assertLessEqual(counts[0] + counts[3], 2300)
                for v in stem[len(trunk):]:
                    self.assertAlmostEqual(sum(c*c for c in v[3:6]), 1.)
                    self.assertLessEqual(max(map(abs, v[:3])), 1.037)
                    self.assertLessEqual(max(map(abs, v[6:8])), 32)
            self.assertNotEqual(conifers.pine(0, form), conifers.pine(0, form, 1))
        for params in ((0, 3), (0, 0, 2), (3, 0)):
            with self.assertRaises(ValueError):
                conifers.pine(*params)

    def test_secondary_sprays_attach_to_their_parent_branch(self):
        if __package__:
            from .world_recipes import conifers
        else:
            from world_recipes import conifers
        for form, tree in enumerate(conifers.habitat.library()[0]):
            for variant in (0, 1):
                for arm in conifers._arms(form, variant):
                    _, _, _, cell, y, angle, reach, drop, _, _ = arm
                    shoots = list(conifers._shoots(tree, arm, 0))
                    if cell == 3:
                        self.assertFalse(shoots)
                        continue
                    self.assertEqual(len(shoots), tree.forks)
                    daughter = shoots[0][0]
                    joint = conifers._joint(y, reach, drop, angle, .31)
                    self.assertEqual(daughter(0., 0.), joint)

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
