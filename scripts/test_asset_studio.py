import base64
import copy
import json
from pathlib import Path
import runpy
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]
studio = runpy.run_path(str(ROOT / "scripts/asset-studio.py"))
raster = studio["raster"]
reconstruction = raster.reconstruction
compile_scene = studio["compile_scene"]
mask_terrain = studio["mask_terrain"]
terrain_cells = studio["terrain_cells"]


class AssetStudioTests(unittest.TestCase):
    def setUp(self):
        self.spec = json.loads((ROOT / "data/asset-studio/quarry.json").read_text(encoding="utf-8"))

    def test_compiles_all_four_kinds_deterministically(self):
        scene = compile_scene(self.spec)
        self.assertEqual(scene, compile_scene(json.loads(json.dumps(self.spec))))
        self.assertIn("heightfield: Some(", scene)
        self.assertIn("(kind:Tank, at:(218,80,303)", scene)
        self.assertIn("(kind:Base, at:(323,80,302)", scene)
        self.assertIn("(min:(139,80,313),max:(169,88,343),material:6)", scene)

    def test_protects_every_sample_outside_mask_and_ignores_candidate_placements(self):
        candidate = copy.deepcopy(self.spec)
        candidate["terrain"]["legend"]["."] = [125, "grass"]
        candidate["assets"].clear()
        mask = ["0" * 16] * 16
        mask[6] = "0000100000000000"
        merged = mask_terrain(self.spec, candidate, mask)
        _, before = terrain_cells(self.spec["terrain"])
        _, after = terrain_cells(merged["terrain"])
        self.assertEqual(merged["assets"], self.spec["assets"])
        self.assertEqual(after[6][4], [125, "grass"])
        self.assertEqual([(x, z) for z in range(16) for x in range(16)
                          if before[z][x] != after[z][x]], [(4, 6)])

    def test_rejects_fractional_object_scale(self):
        self.spec["assets"][2]["scale"] = 1.5
        with self.assertRaisesRegex(ValueError, "object scale"):
            compile_scene(self.spec)

    def test_authored_unit_can_specify_finish_scale_and_loadout(self):
        unit = self.spec["assets"][0]
        unit.update(cell_mm=200, loadout="Annihilation")
        unit["parts"][0]["finish"] = "Rubber"
        scene = compile_scene(self.spec)
        self.assertIn("cell_mm:Some(200)", scene)
        self.assertIn("weapon:Some(Annihilation)", scene)
        self.assertIn("role:Armour,finish:Some(Rubber)", scene)
        unit["cell_mm"] = 150
        with self.assertRaisesRegex(ValueError, "100 or 200 mm"):
            compile_scene(self.spec)

    def test_body_views_keep_clearance_and_protect_every_unmasked_voxel(self):
        size = (8, 6, 8)
        front = [[8] * 8 for _ in range(6)]
        front[-1][2:6] = [0] * 4
        front[-2][2:6] = [0] * 4
        views = (front, [[8] * 8 for _ in range(6)], [[8] * 8 for _ in range(8)])
        before, fuel = reconstruction(size, views, 2, True)
        paint = tuple([[7 if code else 0 for code in row] for row in view] for view in views)
        mask = [((0, 3, 0), (4, 6, 8))]
        edited, edited_fuel = reconstruction(size, views, 2, True, paint, mask)
        self.assertEqual(fuel, edited_fuel)
        self.assertEqual(sum(bool(code) for code in before), 8 * 6 * 8 - 8 * 2 * 4)
        self.assertEqual(before[3 * 6 * 8], 0)
        self.assertTrue(any(x != y for x, y in zip(before, edited)))
        for index, (old, new) in enumerate(zip(before, edited)):
            x, y = index % 8, index // 8 % 6
            self.assertEqual(old & 15, new & 15)
            if x >= 4 or y < 3:
                self.assertEqual(old, new)
        misaligned = (front, [[0] * 8 for _ in range(6)], paint[2])
        with self.assertRaisesRegex(ValueError, "paint pass.*silhouette mismatch"):
            reconstruction(size, views, 2, True, misaligned, mask)

    def test_detail_panel_classifies_finishes_and_preserves_a_recess(self):
        for rgb, finish in [((243, 103, 26), raster.ENAMEL), ((163, 74, 22), raster.COPPER),
                            ((13, 69, 103), raster.SMOKED), ((61, 190, 197), raster.DISPLAY),
                            ((201, 202, 205), raster.ALLOY), ((67, 78, 82), raster.SLATE)]:
            self.assertEqual(raster.material(rgb), finish)
        size = (9, 9, 9)
        views = [[[8] * 9 for _ in range(9)] for _ in range(3)]
        views[2][4][4] = raster.SMOKED
        single, _ = reconstruction(size, views, 2, False, detailed=True)
        self.assertEqual(single[(4 * 9 + 8) * 9 + 4] >> 4, raster.SMOKED)
        views[2][4][5] = raster.SMOKED
        data, _ = reconstruction(size, views, 2, False, detailed=True)
        self.assertEqual(data[(4 * 9 + 8) * 9 + 4], 0)
        self.assertEqual(data[(4 * 9 + 7) * 9 + 4] >> 4, raster.SMOKED)
        self.assertEqual(data[(4 * 9 + 8) * 9 + 3] >> 4, raster.IVORY)

    def test_windscreen_keeps_steps_solid_on_a_shallow_slope(self):
        nx, ny, nz = 48, 52, 10
        for run in range(1, 9):
            with self.subTest(run=run):
                side = [[raster.SMOKED if y <= 3 + x // run else 0 for x in range(nx)]
                        for y in reversed(range(ny))]
                front = [[raster.SMOKED] * nz if any(row) else [0] * nz for row in side]
                top = [[raster.SMOKED] * nx for _ in range(nz)]
                data, _ = reconstruction((nx, ny, nz), (front, side, top), 2, False, detailed=True)
                for x in range(2, nx - 2):
                    h = 3 + x // run
                    for z in range(2, nz - 2):
                        self.assertEqual(data[(z * ny + h) * nx + x] >> 4, raster.SMOKED)
                        self.assertNotEqual(data[(z * ny + h - 1) * nx + x], 0)

    def test_glass_shadows_preserve_frame_and_true_dark_paint(self):
        grid = [[raster.SMOKED] * 8 for _ in range(7)]
        for row in grid:
            row[1] = raster.RUBBER
        grid[2][4] = grid[2][5] = grid[3][4] = grid[4][4] = raster.RUBBER
        grid[4][2] = grid[5][2] = raster.RUBBER
        grid[4][5] = raster.DISPLAY
        tiles = {(4, 2): (4, 4, 4, 11)}
        raster.refine_panel(grid, tiles, {(1, 2), (4, 2), (5, 2), (4, 3), (4, 4), (2, 4)}, {(8, 4)})
        self.assertEqual(grid[2][4:6], [raster.SMOKED] * 2)
        self.assertEqual(grid[2][1], raster.RUBBER)
        self.assertEqual(grid[3][4], raster.SMOKED)
        self.assertEqual(grid[4][2], raster.RUBBER)
        self.assertEqual(grid[5][2], raster.RUBBER)
        self.assertEqual(grid[4][5], raster.DISPLAY)
        self.assertFalse(tiles)

    def test_only_weak_isolated_micro_samples_are_rejected(self):
        grid = [[8] * 4 for _ in range(2)]
        tiles = {(0, 0): (8, 8, 8, 9), (1, 1): (9, 8, 8, 8),
                 (2, 0): (8, 12, 8, 8), (3, 1): (8, 8, 8, 10)}
        raster.refine_panel(grid, tiles, set(), {(1, 1), (2, 2), (5, 0)})
        self.assertNotIn((2, 0), tiles)
        self.assertEqual(len(tiles), 3)
        self.assertEqual(tiles[0, 0][-1], 9)
        self.assertEqual(tiles[3, 1][-1], 10)

    def test_plain_roof_keeps_a_contrasting_facade_at_a_sharp_corner(self):
        n = 9
        views = [[[c]*n for _ in range(n)] for c in (9, 10, 8)]
        micro = []
        data, _ = reconstruction((n, n, n), views, 2, False, detailed=True,
                                 tiles=[{}, {}, {}], micro=micro)
        index = (4*n+8)*n+8
        self.assertEqual(data[index] >> 4, 8)
        self.assertIn(f"{index:05x}09999", micro[0])

    def test_comparison_rays_pick_the_nearest_surface_on_every_axis(self):
        nx, ny, nz = size = 5, 3, 4
        dims = ((nz, ny), (nx, ny), (nx, nz)) * 2
        views = [[[8] * w for _ in range(h)] for w, h in dims]
        for side in range(6):
            codes = bytearray(nx * ny * nz)
            cells = [(4, 1, 1), (2, 1, 0), (2, 2, 1), (0, 1, 1), (2, 1, 3), (2, 0, 1)]
            for x, y, z in cells:
                codes[(z*ny+y)*nx+x] = 0x81
            x, y, z = cells[side]
            index = (z*ny+y)*nx+x
            micro = f"{index:05x}{raster.FACE[side]}9abc"
            panels = list(raster.compare_views(size, codes, micro, views, []))
            for i, (w, h, sheet, body) in enumerate(panels):
                self.assertEqual((w, h), dims[i])
                self.assertEqual(sheet, b"\x88" * (w*h*2))
                self.assertEqual(len(body), len(sheet))
                self.assertEqual(body.count(bytes.fromhex("9abc")), int(i == side))
            w, h, _, body = panels[side]
            u, v = raster.project(x, y, z, ny)[side % 3]
            k = 2*(v*w+u)
            self.assertEqual(body[k:k+2], bytes.fromhex("9abc"))

    def test_micro_samples_and_reversal_preserve_quadrant_order(self):
        # Four in-cell swatches on a magenta matte, with no colour mixing.
        colors = [(245, 91, 4), (133, 63, 23), (220, 220, 220), (69, 78, 82)]
        pixels = [(255, 0, 255)] * 16**2
        for y in range(2, 14):
            for x in range(2, 14):
                pixels[16 * y + x] = colors[int(x >= 8) + 2 * int(y >= 8)]
        sub = {}
        raster.panel_grid(pixels, 16, 16, 0, (1, 1), raster.material, "synthetic", sub)
        self.assertEqual(sub[0, 0], (9, 10, 13, 14))
        views = [sub] * 6
        size = (13, 4, 9)
        self.assertEqual(raster.tile_at(views, size, 3, 8, 0), (10, 9, 14, 13))
        self.assertEqual(raster.tile_at(views, size, 4, 12, 0), (10, 9, 14, 13))
        self.assertEqual(raster.tile_at(views, size, 5, 0, 8), (13, 14, 9, 10))

    def test_micro_paint_clears_old_detail_only_inside_mask(self):
        n = 9
        views = [[[8] * n for _ in range(n)] for _ in range(3)]
        tiles = [{}, {}, {(4, 4): (8, 9, 8, 9), (5, 4): (8, 9, 8, 9)}]
        before, after = [], []
        args = ((n, n, n), views, 2, False)
        base = reconstruction(*args, detailed=True, tiles=tiles, micro=before)
        edited = reconstruction(*args, views, [((4, 8, 4), (5, 9, 5))], detailed=True,
                                tiles=tiles, micro=after, paint_tiles=[{}, {}, {}])
        self.assertEqual(base, edited)
        self.assertEqual(len(before[0]), 20)
        self.assertEqual(after[0], before[0][10:])
        self.assertEqual(after[0], f"{(4*n+8)*n+5:05x}28989")

        # A caller with only a full-cell paint sheet still clears old subtiles.
        flat = []
        reconstruction(*args, views, [((4, 8, 4), (5, 9, 5))], detailed=True,
                       tiles=tiles, micro=flat)
        self.assertEqual(flat, after)

    def test_radial_registration_matches_repeated_hubs_across_mirrored_sides(self):
        radial = studio["radial"]
        w, h = 32, 16
        depth = [[[1]*w for _ in range(h)] for _ in range(6)]
        panels = [[[8]*w for _ in range(h)] for _ in range(6)]
        tiles = [{} for _ in range(6)]
        for side in (1, 4):
            for cx in (8, 24):
                for u, v, dx, dy in radial.disc(cx, 8, 6):
                    a = u if side == 1 else w-1-u
                    r2 = dx*dx+dy*dy
                    depth[side][v][u] = 1 if r2 < 5 else 3 if r2 < 12 else 2
                    panels[side][v][a] = raster.ENAMEL if r2 < 5 else raster.ALLOY
        depth[4][8][9] = 3
        panels[4][8][w-1-9] = raster.STEEL
        paint = copy.deepcopy(panels)
        paint[1][8][8] = raster.COPPER
        old = copy.deepcopy(depth)
        centres, colour, shape = radial.fit((w,h,12), panels, tiles, depth, (1,4), 2, 6,
                                            paint, [{} for _ in range(6)])
        self.assertEqual(centres, [(8,8), (24,8)])
        self.assertEqual((colour, shape), (None, None))
        self.assertEqual(paint[1][8][8], raster.COPPER)
        self.assertEqual(paint[4], panels[4])
        self.assertEqual(depth[1], depth[4])
        self.assertEqual(depth[4][8][9], 1)
        self.assertEqual(panels[4][8][w-1-9], raster.ENAMEL)
        for u, v, dx, dy in radial.disc(8, 8, 6):
            self.assertEqual(depth[1][v][u], depth[4][v][u+16])
            a = raster.tile_at(tiles, (w,h,12), 1, u, v)
            b = raster.tile_at(tiles, (w,h,12), 4, u+16, v)
            self.assertEqual(a, b)
        self.assertEqual(old[2], depth[2])
        self.assertEqual(old[1][0], depth[1][0])

    def test_radial_binds_eight_painted_blades_to_six_physical_blades(self):
        import math
        radial = studio["radial"]
        samples = [(dx,dy) for _,_,dx,dy in radial.disc(12, 12, 10)]
        material = [(x,y,13 if math.cos(8*math.atan2(y,x)) > 0 else 4) for x,y in samples]
        relief = [(x,y,2 if math.cos(6*math.atan2(y,x)) < 0 else 4) for x,y in samples]
        ink = radial.harmonic(material, 10, radial.LIGHT.get)
        depth = radial.harmonic(relief, 10, lambda c: -c)
        self.assertEqual((ink[0], depth[0]), (8, 6))
        finish = radial.profile(material, ink, depth, 10)
        height = radial.profile(relief, depth, depth, 10)
        for i in range(12):
            angle = i*math.pi/6
            p = 6*math.cos(angle), 6*math.sin(angle)
            self.assertEqual((finish(*p), height(*p)), (13,2) if i%2 else (4,4))

    def test_radial_rejects_misaligned_rows_and_missing_hubs(self):
        radial = studio["radial"]
        panel = [[2]*32 for _ in range(20)]
        for x,y in [(8,6),(24,13)]:
            for v in range(y-1,y+1):
                panel[v][x-1:x+1] = [1,1]
        with self.assertRaisesRegex(ValueError, "drift"):
            radial.register([panel], (0,), 2, 5)
        with self.assertRaisesRegex(ValueError, "expected 3"):
            radial.register([panel], (0,), 3, 5)
        with self.assertRaisesRegex(ValueError, "registered depth"):
            studio["raster_body"]({"grid":"test.png", "radial":{"view":"top", "count":2, "radius":5}},
                                  ROOT, (32,20,20), 2, False)

    def test_radial_landing_avoids_steps_and_leaves_room_for_wall_and_deck(self):
        radial = studio["radial"]
        w, h = 30, 18
        surface = [[12 if x < 22 else 6 for x in range(w)] for _ in range(h)]
        full = [[13]*w for _ in range(h)]
        shape = lambda dx, dy: 4
        centres = [(10, 9), (20, 9)]
        self.assertEqual(radial.landing(surface, centres, 4, full, shape), (-2, 0))
        full[8][21] = 4
        self.assertEqual(radial.landing(surface, centres, 4, full, shape), (-2, 2))
        shell = [[[12]*h for _ in range(13)], [[17]*w for _ in range(13)], surface,
                 [[12]*h for _ in range(13)], [[17]*w for _ in range(13)]]
        depth = [[[1]*len(panel[0]) for _ in panel] for panel in shell]
        depth[1][2][6] = 3
        space = radial.roof_space(shell, depth, [((7, 0, 3), (8, 11, 4), [[1]])])
        self.assertEqual([space[z][6] for z in range(5)], [2,2,2,2,13])
        self.assertEqual(space[3][7], 2)
        with self.assertRaisesRegex(ValueError, "flat panels"):
            radial.landing([[i%2 for i in range(w)] for _ in range(h)], centres, 4, full, shape)

    def test_top_alignment_moves_detail_without_touching_a_taller_tower(self):
        radial = studio["radial"]
        w, h = 30, 18
        surface = [[12 if x < 22 else 6 for x in range(w)] for _ in range(h)]
        surface[9][2] = 15
        shell = [[[12]*h for _ in range(13)], [[17]*w for _ in range(13)], surface,
                 [[12]*h for _ in range(13)], [[17]*w for _ in range(13)]]
        depth = [[[1]*len(panel[0]) for _ in panel] for panel in shell]
        depth[2][9][10] = 4
        panel = [[x for x in range(w)] for _ in range(h)]
        marks = {(10, 9): (1, 2, 3, 4), (2, 9): (4, 3, 2, 1)}
        places = radial.align(shell, [(10, 9), (20, 9)], 4, depth,
                              [(panel, marks)], lambda dx, dy: 2, [])
        self.assertEqual(places, [(8, 9), (18, 9)])
        self.assertEqual((panel[9][8], depth[2][9][8], marks[8, 9]), (10, 4, (1, 2, 3, 4)))
        self.assertEqual((panel[9][2], marks[2, 9]), (2, (4, 3, 2, 1)))

    def test_radial_priority_keeps_backing_when_two_depth_passes_cross(self):
        n = 12
        full = {(x,y,z) for x in range(n) for y in range(n) for z in range(n)}
        front, top = (11,8,6), (8,11,6)
        for expected in [top, front]:
            solid = full.copy()
            edges = {}
            surface = raster.surface_map(solid, n, 6, edges)
            depth = [[[1]*n for _ in range(n)] for _ in range(6)]
            depth[0][3][6] = depth[2][6][8] = 4
            cuts = raster.carve_depth(solid, surface, edges, {}, depth, [], set(), {expected})
            self.assertEqual(list(cuts), [expected])
            self.assertIn((8,8,6), solid)

    def test_depth_sheet_rejects_coloured_art_and_decodes_grey_steps(self):
        grid = studio["grid"]
        self.assertEqual([grid.depth_code((v,)*3) for v in (255,170,85,0)], [1,2,3,4])
        self.assertEqual(grid.depth_code((255,102,0)), 5)
        size = (11,9,7)
        frames = list(grid.frames(size))
        base = [[[8]*w for _ in range(h)] for _, _, _, _, w, h in frames[:3]]
        def source(path, width, height):
            px = [grid.KEY]*(width*height)
            for _, pitch, x, y, w, h in frames:
                for v in range(h*pitch):
                    for u in range(w*pitch):
                        px[(y+v)*width+x+u] = mark if u < pitch and v < pitch else fill
            return px
        with tempfile.TemporaryDirectory() as d:
            path = Path(d)/"depth.png"
            path.write_bytes(grid.guide(size, base))
            mark, fill = (0,0,0), (255,255,255)
            front, back, _, scores = grid.read_atlas(path, size, source, base, depth=True)
            self.assertTrue(all(x == y for x,y in scores))
            registered = front + raster.register_reverse(base, back)
            self.assertEqual(registered[3][0][-1], 4)
            self.assertEqual(registered[5][-1][0], 4)
            self.assertEqual(registered[1][1][0], 1)
            fill = (255,102,0)
            with self.assertRaisesRegex(ValueError, "grayscale"):
                grid.read_atlas(path, size, source, base, depth=True)

    def test_depth_relocates_detail_preserving_every_projection_and_the_base(self):
        n = 12
        views = [[[8]*n for _ in range(n)] for _ in range(3)]
        depth = [[[1]*n for _ in range(n)] for _ in range(6)]
        depth[2][5][6] = 4
        depth[0][n-1][6] = depth[5][4][4] = 4
        tiles = [{} for _ in range(6)]
        tiles[2][6,5] = (9,10,13,14)
        micro, offsets = [], []
        data, _ = reconstruction((n,n,n), views, 2, False, detailed=True, locked=True,
                                 reverse=views, tiles=tiles, micro=micro, depth=depth, offsets=offsets)
        self.assertEqual(data.count(0), 3)
        self.assertEqual(sum(sum(row) for row in offsets), 3)
        self.assertEqual(offsets[2][5*n+6], 3)
        self.assertEqual(micro[0], f"{(5*n+n-4)*n+6:05x}29ade")
        self.assertTrue(all(c for i,c in enumerate(data) if i//n%n == 0))
        for _, _, source, result in raster.compare_views((n,n,n), data, micro[0], views*2, tiles):
            self.assertEqual(list(map(bool, source)), list(map(bool, result)))

    def test_depth_preserves_two_layers_around_interior_and_keeps_thin_parts(self):
        n = 11
        views = [[[8]*n for _ in range(n)] for _ in range(3)]
        solid = raster.hull((n,n,n), views)
        edges = {}
        surface = raster.surface_map(solid, n, 6, edges)
        finishes = {p: 8 for p in surface}
        depth = [[[1]*n for _ in range(n)] for _ in range(6)]
        depth[2][4][5] = 4
        depth[2][6][5] = 4
        voids = {(5,6,4)}
        solid -= voids
        finishes[5,6,6] = raster.COPPER
        old = solid.copy()
        raster.carve_depth(solid, surface, edges, finishes, depth, [], voids)
        self.assertEqual(old, solid)
        # Three exposed layers cannot fit a three-cell recess plus its backing.
        slab = {p for p in old if p[1] >= 8}
        edges = {}
        surface = raster.surface_map(slab, n, 6, edges)
        self.assertFalse(raster.carve_depth(slab, surface, edges, {p:8 for p in surface},
                                            depth, [], set()))

    def test_grid_registration_preserves_size_axes_and_rejects_moved_views(self):
        size = (15, 7, 9)
        grid = studio["grid"]
        frames = list(grid.frames(size))
        edge, pitch = frames[0][:2]
        self.assertEqual(len(set(f[1] for f in frames)), 1)
        views = [[[8]*w for _ in range(h)] for _, _, _, _, w, h in frames[:3]]
        image = grid.guide(size, views)
        self.assertEqual(struct.unpack(">II", image[16:24]), (3*edge, 2*edge))
        self.assertEqual(image, grid.guide(size, views))

        def pixels(path, width, height):
            self.assertEqual((width, height), (3*edge, 2*edge))
            result = [grid.KEY] * (width*height)
            for i, (_, step, x, y, w, h) in enumerate(frames):
                offset = drift if i == 4 else 0
                for v in range(h*step):
                    for u in range(w*step):
                        colour = (245, 96, 7) if u < step and v < step else (228, 213, 178)
                        result[(y+v)*width+x+offset+u] = colour
            return result

        with tempfile.TemporaryDirectory() as d:
            path = Path(d)/"guide.png"
            path.write_bytes(image)
            drift = 0
            front, back, tiles, scores = grid.read_atlas(path, size, pixels, views)
            self.assertEqual(len(scores), 6)
            self.assertTrue(all(x == y for x, y in scores))
            registered = raster.register_reverse(front, back)
            self.assertEqual(registered[0][0][-1], raster.ENAMEL)
            self.assertEqual(registered[1][0][-1], raster.ENAMEL)
            self.assertEqual(registered[2][-1][0], raster.ENAMEL)
            self.assertEqual(grid.blueprint(path, size, pixels)[0][0][0], raster.RUBBER)
            drift = pitch
            with self.assertRaisesRegex(ValueError, "grid panel 5"):
                grid.read_atlas(path, size, pixels, views)
            path.write_bytes(grid.png([bytes(30)]*10, 10, 10))
            with self.assertRaisesRegex(ValueError, "3:2"):
                grid.read_atlas(path, size, pixels, views)

    def test_grid_paint_keeps_physical_shell_and_corner_details_outside_mask(self):
        n = 9
        views = [[[c]*n for _ in range(n)] for c in (8, 9, 6)]
        paint = [[[raster.RUBBER]*n for _ in range(n)] for _ in range(3)]
        tiles = [{} for _ in range(6)]
        tiles[0][4, 0] = (6, 8, 8, 6)
        params = ((n,n,n), views, 2, False)
        opts = dict(locked=True, detailed=True, reverse=views, tiles=tiles)
        full, patched, same = [], [], []
        before, _ = reconstruction(*params, micro=full, **opts)
        self.assertEqual(reconstruction(*params, **opts)[0], before)
        self.assertTrue(all(before))
        boxes = [((0,0,0), (3,n,n))]
        after, _ = reconstruction(*params, paint, boxes, reverse_paint=paint,
                                  paint_tiles=[{}]*6, micro=patched, **opts)
        clone, _ = reconstruction(*params, views, boxes, reverse_paint=views,
                                  paint_tiles=tiles, micro=same, **opts)
        self.assertEqual((before,full), (clone,same))
        self.assertNotEqual(before, after)
        self.assertTrue(all((a & 15) == (b & 15) for a,b in zip(before, after)))
        self.assertTrue(all(a == b for j,(a,b) in enumerate(zip(before, after)) if j%n >= 3))

        def outside(rows):
            return [rows[k:k+10] for k in range(0,len(rows),10) if int(rows[k:k+5],16)%n >= 3]
        self.assertTrue(outside(full[0]))
        self.assertEqual(outside(full[0]), outside(patched[0]))

    def test_grid_stepped_panel_keeps_one_finish_across_the_slope(self):
        # The front image says ivory, the roof says blue glass. Do not
        # alternate the two on every step, even for a perfect 45° slope.
        n = 15
        views = [[[8]*n for _ in range(n)],
                 [[8 if x >= n-1-v else 0 for x in range(n)] for v in range(n)],
                 [[raster.SMOKED]*n for _ in range(n)]]
        records = []
        data, _ = reconstruction((n,n,n), views, 2, False, detailed=True, locked=True,
                                 reverse=[views[0], [r[::-1] for r in views[1]], views[2]],
                                 tiles=[{}]*6, micro=records)
        marked = {int(records[0][k:k+5],16) for k in range(0,len(records[0]),10)}
        for x in range(3, n-3):
            index = (7*n+x)*n+x
            self.assertNotIn(index, marked)
            self.assertEqual(data[index]>>4, raster.SMOKED)

    def test_grid_deck_maps_equipment_to_the_specified_cells(self):
        grid = studio["grid"]
        dims = (17, 9)
        edge = 2*grid.DECK_EDGE
        x, y, pitch = grid.deck_frame(3, dims)
        pixels = [grid.KEY]*(edge*edge)
        for v in range(9*pitch):
            for u in range(17*pitch):
                rgb = (0,0,0)
                if u < pitch or v < pitch:
                    rgb = (255,255,255)
                if u//pitch == 4 and v//pitch == 6:
                    rgb = (255,128,0)
                pixels[(y+v)*edge+x+u] = rgb
        plan = grid.read_deck(pixels, 3, dims)
        self.assertEqual(plan[6][4], raster.MACHINE)
        self.assertEqual(plan[6][5], raster.AIR)
        with self.assertRaisesRegex(ValueError, "misaligned"):
            grid.read_deck(pixels, 2, dims)

    def test_deck_atlas_uses_the_selected_quadrant_and_rejects_bad_plans(self):
        n = raster.PANEL
        pixels = [(255, 0, 255)] * (4 * n * n)
        for z in range(16, 176):
            for x in range(16, 176):
                color = (0, 0, 0)
                if x < 36:
                    color = (255, 255, 255)
                elif z >= 136:
                    color = (255, 134, 0)
                pixels[(n + z) * 2 * n + n + x] = color
        grid = raster.read_deck(pixels, 3, (8, 8))
        self.assertEqual(grid[0][0], raster.WALL)
        self.assertEqual(grid[2][4], raster.AIR)
        self.assertEqual(grid[7][4], raster.MACHINE)
        with self.assertRaisesRegex(ValueError, "empty silhouette"):
            raster.read_deck(pixels, 1, (8, 8))
        with self.assertRaisesRegex(ValueError, "magenta"):
            raster.read_deck([(0, 0, 0)] * len(pixels), 0, (8, 8))

    def test_decks_are_physical_connected_and_protected_during_repainting(self):
        n = 16
        views = [[[8] * n for _ in range(n)] for _ in range(3)]
        plan = [[raster.AIR] * 12 for _ in range(12)]
        for row in plan[2:9]:
            row[1:5] = [raster.MACHINE] * 4
            row[8] = raster.WALL
        decks = [((2, 2, 2), (14, 12, 14), plan)]
        params = ((n, n, n), views, 2, True)
        before, fuel = reconstruction(*params, detailed=True, decks=decks)
        def code(x, y, z):
            return before[(z * n + y) * n + x]
        self.assertEqual(code(9, 6, 8), 0)
        self.assertEqual(code(10, 6, 8) >> 4, raster.IVORY)
        self.assertEqual(code(*fuel) & 15, raster.ENGINE)
        self.assertIn(fuel[0], range(3, 7))
        self.assertTrue(all(code(x, 15, z) for x in range(n) for z in range(n)))
        self.assertIn(raster.SENSOR, [code(x, 15, z) & 15 for x in range(n) for z in range(n)])
        paint = [[[raster.ENAMEL] * n for _ in range(n)] for _ in range(3)]
        after, anchor = reconstruction(*params, paint, [((4, 15, 4), (7, 16, 8))],
                                       detailed=True, decks=decks)
        self.assertEqual(fuel, anchor)
        changes = {i for i, (a, b) in enumerate(zip(before, after)) if a != b}
        self.assertEqual(changes, {(z * n + 15) * n + x for x in range(4, 7) for z in range(4, 8)})
        self.assertTrue(all((after[i] & 15) == (before[i] & 15) for i in changes))
        cut, _ = reconstruction(*params, detailed=True, decks=decks, cut=10)
        self.assertTrue(all(not c for i, c in enumerate(cut) if i // n % n >= 10))

    def test_offline_preview_roundtrips_long_runs_and_escapes_asset_ids(self):
        asset = {"size": [8, 8, 8], "id": "</script><p>", "raster": {}}
        data = bytes([0] * 300 + [0xe1] * 212)
        record = studio["inspection_body"](asset, data)
        runs = base64.b64decode(record["runs"])
        restored = b"".join(bytes([code]) * n for n, code in zip(runs[::2], runs[1::2]))
        self.assertEqual(restored, data)
        page = studio["inspection_page"]([record])
        self.assertNotIn(asset["id"], page)
        self.assertNotIn("__BODIES__", page)
        with self.assertRaisesRegex(ValueError, "raster body"):
            studio["inspection_page"]([])


    def test_reverse_elevations_and_underside_align_to_the_right_axis(self):
        n = 9
        views = [[[8] * n for _ in range(n)] for _ in range(3)]
        reverse = copy.deepcopy(views)
        for i, face in enumerate(reverse):
            face[3][2] = [raster.ENAMEL, raster.COPPER, raster.DISPLAY][i]
        buf, _ = reconstruction((n, n, n), views, 2, False, detailed=True, reverse=reverse)
        def finish(x, y, z):
            return buf[(z * n + y) * n + x] >> 4
        self.assertEqual(finish(0, 5, 6), raster.ENAMEL)
        self.assertEqual(finish(6, 5, 8), raster.COPPER)
        self.assertEqual(finish(2, 0, 5), raster.DISPLAY)
        self.assertEqual(finish(8, 5, 6), raster.IVORY)
        self.assertEqual(finish(6, 5, 0), raster.IVORY)
        self.assertEqual(finish(2, 8, 5), raster.IVORY)
        reverse[1] = [[0] * n for _ in range(n)]
        with self.assertRaisesRegex(ValueError, "reverse pass.*panel 2"):
            reconstruction((n, n, n), views, 2, False, detailed=True, reverse=reverse)

    def test_sheet_finds_a_real_gutter_if_a_sprite_crosses_a_third(self):
        def read(_, width, height):
            pixels = [(255, 0, 255)] * (width * height)
            for y in range(20, height - 20):
                for left, right, color in [(20, height - 30, (30, 34, 41)),
                                           (height - 5, 2 * height - 3, (224, 218, 198)),
                                           (2 * height + 8, width - 8, (29, 186, 168))]:
                    pixels[y * width + left:y * width + right] = [color] * (right - left)
            return pixels
        for grid, finish in zip(raster.read_views(Path("test"), (9, 8, 7), read), (4, 8, 7)):
            self.assertTrue(all(c == finish for row in grid for c in row))


    def test_failed_validation_does_not_replace_scene(self):
        publish = studio["publish"]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "scene.ron"
            path.write_text("previous")
            with patch.object(sys.modules["subprocess"], "run", side_effect=ValueError("rejected")):
                with self.assertRaisesRegex(ValueError, "rejected"):
                    publish(path, "candidate", "checker")
            self.assertEqual(path.read_text(), "previous")
            self.assertEqual(list(path.parent.iterdir()), [path])

    def test_baked_kilometre_dimensions_and_layer_validation(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            spec = {
                "version": 2, "ground": 256, "ceiling": 832, "focus": [5000, 5000],
                "terrain": {"cell": 10, "samples": 1000, "elevation": "height.r16", "materials": "material.u8"},
            }
            count = 1000 * 1000
            (path / "height.r16").write_bytes(struct.pack("<H", 256) * count)
            (path / "material.u8").write_bytes(bytes([7]) * count)
            scene = compile_scene(spec, path)
            self.assertIn("size: (10000,832,10000)", scene)
            self.assertIn('packed: "' + '1007' * count + '"', scene)
            (path / "material.u8").write_bytes(bytes([7]) * (count - 1))
            with self.assertRaisesRegex(ValueError, "1000000 bytes"):
                compile_scene(spec, path)


if __name__ == "__main__":
    unittest.main()
