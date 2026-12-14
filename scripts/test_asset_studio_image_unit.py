"""Independent contract checks across AI masks, simulation bytes and renderer quadrants."""

import runpy
import unittest
from unittest.mock import patch
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
studio = runpy.run_path(str(ROOT / "scripts/asset-studio.py"))
unit = studio["image_unit"]
if __package__:
    from .asset_studio_image_relief import relief
    from .asset_studio_image_paint import bake
else:
    from asset_studio_image_relief import relief
    from asset_studio_image_paint import bake


class ImageUnitTests(unittest.TestCase):
    def test_material_fit_prefers_large_residual_to_unimportant_variation(self):
        # A solid opposite panel is much brighter than the alternation of two dark greys.
        faces = [(0,(4,4,4,4)), (2,(4,2,2,4)), (4,(8,8,8,8))]
        distance = {(a,b): sum((x-y)**2 for x,y in zip(c,d))
                    for a,c in unit.PALETTE.items() for b,d in unit.PALETTE.items()}
        chosen, side, detail = unit.paint.fit_faces(faces, 4, distance)
        self.assertEqual((chosen, side, detail), (4,4,(8,)*4))
        for base in (2,4,8):
            for target in range(3):
                error = sum(distance[base,c] for j,(_,block) in enumerate(faces)
                            if target != j for c in block)
                self.assertGreaterEqual(error, 2*distance[2,4])

    def test_substrate_changes_only_finish_and_reorders_quadrants(self):
        tiles = bytes([0,0,0,0,0,8,8,8,8, 0,0,0,0,2,4,2,8,6])
        body, micro = unit.fit_tiles(tiles, bytes([0x41,0,0x93]), (3,1,1))
        self.assertEqual(body, bytes([0x81,0,0x93]))
        self.assertEqual(micro, "0000024826")

    def test_panel_filter_preserves_keys_strong_edges_and_row_boundaries(self):
        p = [(3,5,7),(100,100,100),(102,102,102),unit.KEY,(4,6,8),(100,100,100)]
        raw = bytes(v for color in p for v in color)
        # 2 columns, last sample of row 0 is close only to row 1's first sample.
        self.assertEqual(unit.paint.clean_panel(raw, 2, bytes([1,1])), raw)
        adjacent = bytes([100,100,100,104,104,104])
        self.assertEqual(unit.paint.clean_panel(adjacent, 2, bytes([1])), bytes([102]*6))

    def test_color_score_reads_positive_side_against_unfiltered_input(self):
        size = (1,1,2)
        vol = bytes([0x41, 0x41])
        micro = "00000522220000142384"
        views = [[[4,4]], [[4]], [[4],[4]]]
        panels = list(unit.raster.compare_views(size,vol,micro,views,None,positive_side=True))
        self.assertEqual(panels[1][3], bytes([0x23,0x84]))
        src = dict(front=bytes(unit.KEY)*8, top=bytes(unit.KEY)*8,
                   side=bytes(v for i in [2,3,8,4] for v in unit.PALETTE[i]))
        score = unit.measure_color(panels,src)
        self.assertEqual(score["samples"], 4)
        self.assertEqual(score["rgb_rmse"], 0)
        self.assertEqual(score["true_edge_recall"], 1)

    def test_hybrid_recess_needs_a_full_neighbourhood(self):
        n = 7
        size, solid = (n,)*3, bytes([1])*n**3
        masks = dict.fromkeys(unit.VIEWS, bytes([1])*n**2)
        def depth(patch):
            return bytes(c for y in range(n*2) for x in range(n*2)
                         for c in [0 if (x//2,y//2) in patch else 255]*3)
        colors = dict.fromkeys(unit.VIEWS, depth({(3,3)}))
        self.assertEqual(relief(size, solid, masks, masks, colors, coherent=True)[0], solid)
        colors["top"] = depth({(x,y) for x in range(2,5) for y in range(2,5)})
        body, report = relief(size, solid, masks, masks, colors, coherent=True)
        self.assertEqual(report["removed"], {"top":9, "front":0, "side":0})
        self.assertEqual(sum(body), n**3-9)

    def test_paired_sides_protect_thin_walls_across_depth_ranges(self):
        def wall(nz, lo, hi):
            size = (7, 7, nz)
            dims = {"side": (7,7), "top": (7,nz), "front": (nz,7)}
            masks = {k: bytes([1])*w*h for k,(w,h) in dims.items()}
            colors = {}
            for k,(w,h) in dims.items():
                patch = {(x,y) for x in range(2,5) for y in range(2,5)} if k == "side" else {(0,0)}
                colors[k] = bytes(c for y in range(h*2) for x in range(w*2)
                                  for c in [lo if (x//2,y//2) in patch else hi]*3)
            return relief(size, bytes([1])*49*nz, masks, masks, colors, coherent=True)[0]

        for lo,hi in ((0,255), (165,250), (10,110)):
            self.assertEqual(wall(2,lo,hi), bytes([1])*98)
            slab = wall(3,lo,hi)
            self.assertEqual(slab[:49], slab[-49:])
            self.assertEqual(sum(slab[:49]), 40)
            self.assertEqual(slab[49:98], bytes([1])*49)

    def test_filter_stops_at_rejected_mask_cells(self):
        raw = bytes([100]*6 + [106]*6)*2
        self.assertEqual(unit.paint.clean_panel(raw, 4, bytes([1,0])), raw)

    def test_uniform_face_uses_substrate_and_unknown_finish_fails(self):
        tiles = bytes([0,0,0,0,0,8,8,8,8])
        self.assertEqual(unit.fit_tiles(tiles, b"\x41", (1,1,1)), (b"\x81", ""))
        for bad in (0,1,15):
            with self.assertRaisesRegex(ValueError, "unknown image-unit finish"):
                unit.fit_tiles(tiles, bytes([bad*16+1]), (1,1,1))

    def test_legacy_replay_and_unknown_profile(self):
        with patch.object(unit, "compile_body") as compiler:
            studio["raster_body"]({"ai_sheet":"a.png"}, ROOT, (6,6,6), 2, True)
            self.assertEqual(compiler.call_args.args[-1], "classic")
        with self.assertRaisesRegex(ValueError, "ai_profile"):
            studio["raster_body"]({"ai_sheet":"a.png", "ai_profile":"invalid"},
                                  ROOT, (6,6,6), 2, True)

    def test_inspector_keeps_each_original_quadrant(self):
        n = 7
        masks = dict.fromkeys((*unit.VIEWS, "section"), bytes([1])*n*n)
        colors = dict.fromkeys(masks, bytes(unit.PALETTE[4])*(4*n*n))
        top = bytearray(colors["top"])
        for code, p in zip((2,4,8,6), (0,1,2*n,2*n+1)):
            top[3*p:3*p+3] = bytes(unit.PALETTE[code])
        colors["top"] = bytes(top)
        comparisons = []
        with patch.object(unit, "read_sheet", return_value=((n,)*3,masks,colors,{})):
            unit.compile_body(None,None,(n,)*3,2,True,[],comparisons,{},profile="hybrid")
        self.assertEqual(unit.base64.b64decode(comparisons[2]["sheet"])[:2], bytes([0x24,0x86]))

    def test_sheet_is_the_only_shape_authority(self):
        size = (7, 7, 7)
        colors = dict.fromkeys((*unit.VIEWS, "section"), bytes([170, 80, 20])*196)

        def compile_sheet(opening):
            masks = dict.fromkeys(colors, bytes([1])*49)
            side = bytearray(masks["side"])
            side[24] = int(not opening)
            masks["side"] = masks["section"] = bytes(side)
            stats = {}
            with patch.object(unit, "read_sheet", return_value=(size,masks,colors.copy(),{})):
                volume, anchor = unit.compile_body(None,None,size,2,True,[],[],stats)
            self.assertTrue(anchor)
            self.assertEqual(stats["image_unit"]["final_iou"], dict.fromkeys(unit.VIEWS, 1))
            self.assertEqual({v & 15 for v in volume if v}, {1,2,3,5})
            return volume

        filled = compile_sheet(False)
        open_body = compile_sheet(True)
        self.assertTrue(all(filled))
        self.assertEqual([i for i,v in enumerate(open_body) if not v], [24+49*z for z in range(7)])
        self.assertEqual(compile_sheet(True), open_body)

    def test_raster_renderer_scanline_order_on_every_axis(self):
        palette = {i: (i, i, i) for i in range(1, 5)}
        for key, face in zip(unit.VIEWS, [0, 4, 2]):
            views = dict.fromkeys(unit.VIEWS, bytes([1]*12))
            views[key] = bytes([1]*3 + [2]*3 + [3]*3 + [4]*3)
            tiles, _ = bake((1,1,1), b"\x01", views, palette)
            self.assertEqual(unit.ron_tiles(tiles, b"\x11", (1,1,1)), f"00000{face}1234")

    def test_front_reflects_subpixels_too(self):
        pixels = [(0,0,0)]*(unit.EDGE*2)
        pixels[:2] = [(10,20,30), (40,50,60)]
        pixels[-unit.EDGE:-unit.EDGE+2] = [(70,80,90), (100,110,120)]
        mask, raw = unit.sample(pixels, bytes([1])*len(pixels), (0,0,2,2), 1, 1, True)
        self.assertEqual(mask, b"\x01")
        self.assertEqual(raw, bytes([40,50,60,10,20,30,100,110,120,70,80,90]))

    def test_reject_crossing_and_missing_views(self):
        for value in (0, 1):
            with self.assertRaises(ValueError):
                unit.bounds(bytes([value])*10000, 100)

    def test_no_geometry_overrides_or_path_escape(self):
        for override in ({"grid":"guide.png"}, {"parts":[]}, {"cut":1}, {"ai_depth":"../x.png"}):
            with self.assertRaises(ValueError):
                studio["raster_body"]({"ai_sheet":"a.png", **override}, ROOT, (6,6,6), 2, True)

    def test_relief_preserves_silhouettes_and_connectivity(self):
        n = 9
        size = (n,)*3
        masks = dict.fromkeys(unit.VIEWS, bytes([1])*n**2)
        colors = dict.fromkeys(unit.VIEWS, bytes([0]*6 + [255]*6)*n**2)
        result, report = relief(size, bytes([1])*n**3, masks, masks, colors)
        solid = {(i%n, i//n%n, i//(n*n)) for i,b in enumerate(result) if b}
        self.assertEqual(unit.raster.connected(solid), solid)
        self.assertLess(len(solid), n**3)
        for k in range(3):
            self.assertEqual(len({unit.raster.project(*p,n)[k] for p in solid}), n*n)
        with self.assertRaisesRegex(ValueError, "silhouette"):
            relief(size, result, masks, dict(masks, top=bytes(n*n)), colors)
        with self.assertRaisesRegex(ValueError, "grayscale"):
            relief(size, result, masks, masks, dict(colors, front=bytes([255,0,0])*4*n*n))
