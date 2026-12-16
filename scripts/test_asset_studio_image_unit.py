"""Independent contract checks across AI masks, simulation bytes and renderer quadrants."""

import runpy
import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

class DiscoveryTests(unittest.TestCase):
    def test_cli_discovers_rooms_only_with_colour_and_void_plans(self):
        import contextlib
        import io
        import sys
        api = runpy.run_path(str(Path(__file__).with_name("asset-studio.py")))
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "unit.png"
            for name in ("unit.png", "unit-depth.png", "unit-rooms.png"):
                (Path(tmp) / name).write_bytes(b"\\x89PNG\\r\\n\\x1a\\n")
            def invoke(*extra):
                argv = ["asset-studio", "image-unit", str(src), "--out", str(Path(tmp) / "out"), *extra]
                with patch.object(sys, "argv", argv), \
                     patch.object(api["image_unit"], "recipe", side_effect=lambda *a: {"assets": [{"raster": {}}]}), \
                     patch.object(api["pipeline"], "run") as run:
                    api["main"]()
                    return run.call_args.args[1]["assets"][0]["raster"]
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                self.assertNotIn("ai_rooms", invoke())
                with self.assertRaises(SystemExit) as failure:
                    invoke("--rooms", str(Path(tmp) / "unit-rooms.png"))
                self.assertEqual(failure.exception.code, 1)
                (Path(tmp) / "unit-cuts.png").write_bytes(src.read_bytes())
                self.assertEqual(invoke()["ai_rooms"], "rooms.png")
                self.assertNotIn("ai_rooms", invoke("--profile", "hybrid"))

    def test_jpeg_in_png_and_jpeg_companions(self):
        with tempfile.TemporaryDirectory() as tmp:
            src,depth,cuts=(Path(tmp)/name for name in ("unit.png","unit-depth.jpg","unit-cuts.jpeg"))
            src.write_bytes(b"\xff\xd8\xff\xe0")
            self.assertEqual(unit.image_suffix(src),".jpg")
            depth.touch()
            cuts.touch()
            self.assertEqual(unit.resolve_inputs(src,require_complete=True),("studio",depth,cuts,cuts))
            src.write_bytes(b"\x89PNG\r\n\x1a\n")
            self.assertEqual(unit.image_suffix(src),".png")

    def test_crop_only_thin_extended_floor(self):
        edge=100
        mask=bytearray(edge*edge)
        for y in range(10,90):
            for x in (20,65):
                mask[y*edge+x:y*edge+x+15]=bytes([1])*15
        box=(10,10,90,90)
        mask[89*edge+10:89*edge+90]=bytes([1])*80
        self.assertEqual(unit.crop_ground_line(bytes(mask),box,edge),(20,10,80,89))
        for y in (87,88):
            mask[y*edge+10:y*edge+90]=bytes([1])*80
        self.assertEqual(unit.crop_ground_line(bytes(mask),box,edge),box)

    def test_size_cap_preserves_proportions(self):
        boxes={k:(0,0,100,100) for k in (*unit.VIEWS,"section")}
        self.assertEqual(unit.dimensions(boxes,48),(48,)*3)
        for bad in (1,129,False,23.5):
            with self.assertRaises(ValueError):
                unit.dimensions(boxes,bad)

    def test_require_complete_rejects_lost_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            src, depth, cuts = (Path(tmp)/name for name in ("unit.jpg", "unit-depth.png", "unit-cuts.png"))
            src.touch()
            with self.assertRaisesRegex(ValueError, "depth, layers, voids"):
                unit.resolve_inputs(src, require_complete=True)
            depth.touch()
            with self.assertRaisesRegex(ValueError, "layers, voids"):
                unit.resolve_inputs(src, require_complete=True)
            cuts.touch()
            self.assertEqual(unit.resolve_inputs(src, require_complete=True), ("studio", depth, cuts, cuts))
            self.assertEqual(unit.resolve_inputs(src, "hybrid"), ("hybrid", None, None, None))
            self.assertEqual(unit.resolve_inputs(src, "studio"), ("studio", None, None, None))
            with self.assertRaisesRegex(ValueError, "voids"):
                unit.resolve_inputs(src, layers=cuts, require_complete=True)
            with self.assertRaisesRegex(ValueError, "layers"):
                unit.resolve_inputs(src, voids=cuts, require_complete=True)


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

    def test_layers_use_nearest_sample_in_model_coordinates(self):
        size = nx,ny,nz = (3,8,9)
        index = lambda x,y,z: x+nx*(y+ny*z)
        body = bytearray([0x61])*(nx*ny*nz)
        plans = [bytearray([code])*(nx*nz) for code in (2,4,8,10)]
        plans[2][1+nx] = 0
        plans[1][1+nx] = 12
        body[index(1,2,1)] = 0x62
        body[index(2,2,1)] = 0
        skin = bytearray(len(body))
        skin[index(1,3,1)] = 1
        result, changed = unit.apply_layers(size,bytes(body),plans,skin)
        self.assertEqual(changed, sum(a!=b for a,b in zip(body,result)))
        self.assertEqual([result[index(0,y,1)]>>4 for y in range(ny)], [2,2,4,4,8,8,10,10])
        self.assertEqual(result[index(1,4,1)], 0xc1)
        self.assertEqual(result[index(1,5,1)], 0xa1)
        for i in [index(1,2,1),index(1,3,1),index(2,2,1),index(0,5,4)]:
            self.assertEqual(result[i],body[i])
        self.assertEqual([b&15 for b in result],[b&15 for b in body])

    def test_joint_import_places_roles_before_cutaway_and_deck_voids(self):
        n = 16
        size = (n,) * 3
        masks = dict.fromkeys((*unit.VIEWS, "section"), bytes([1]) * n**2)
        # A large open service bay occupies most of the front. Placing the
        # core on the wrong side, then moving it after carving, cannot work.
        masks["section"] = bytes(
            not (x >= 9 and 1 <= row <= 13)
            for row in range(n) for x in range(n)
        )
        colors = dict.fromkeys(masks, bytes(unit.PALETTE[6]) * 4 * n**2)
        def plans(*args, air):
            air.extend([bytes([1]) * n**2] * 4)
            return [bytes([6]) * n**2] * 4, {}

        with patch.object(unit, "read_sheet", return_value=(size, masks, colors, {})), \
             patch.object(unit, "read_layers", side_effect=plans):
            stats = {}
            volume, fuel = unit.compile_body(
                None, None, size, 3, True, [], None, stats,
                profile="studio", voids="plans.png", mobility="Joint",
            )
        functional = [i for i, v in enumerate(volume) if (v & 15) > 1]
        self.assertEqual(len(functional), 27 + 8 + 1)
        self.assertTrue(all(i % n >= n // 2 + n // 10 for i in functional))
        self.assertGreaterEqual(fuel[0], n // 2 + n // 10)
        self.assertGreater(stats["image_unit"]["section"]["carved_voxels"], 0)
        self.assertGreater(stats["image_unit"]["voids"]["removed"], 0)

    def test_layers_only_touch_enclosed_finishes(self):
        n = 9
        size = (n,)*3
        masks = dict.fromkeys((*unit.VIEWS,"section"), bytes([1])*n**2)
        colors = dict.fromkeys(masks, bytes(unit.PALETTE[6])*4*n**2)
        cuts = [bytes([v])*n**2 for v in (2,4,8,10)]
        def compile_one(path):
            stats, micro = {}, []
            with patch.object(unit,"read_sheet",return_value=(size,masks,colors.copy(),{})), \
                 patch.object(unit,"read_layers",return_value=(cuts,[])):
                body, fuel = unit.compile_body(None,None,size,2,True,micro,None,stats,
                                               profile="hybrid",layers=path)
            return body,fuel,micro,stats["image_unit"]
        before,anchor,detail,old = compile_one(None)
        after,fuel,micro,new = compile_one("cuts.png")
        self.assertEqual((fuel,micro,new["color"]),(anchor,detail,old["color"]))
        self.assertNotIn("layers",old)
        self.assertGreater(new["layers"]["recoloured"],0)
        for i,(a,b) in enumerate(zip(before,after)):
            self.assertEqual(a&15,b&15)
            if a&15!=1 or any(v in (0,n-1) for v in (i%n,i//n%n,i//n//n)):
                self.assertEqual(a,b)

    def test_sealed_ramp_survives_horizontal_carving(self):
        n = 15
        size = (n,)*3
        i = 6+n*(5+n*3)
        body = bytearray([0x61])*n**3
        for hole in (i-1, i+n, i+1+2*n):
            body[hole] = 0
        shapes = {}
        unit.slope_runs(size, body, shapes, {"run":0})
        self.assertEqual(shapes[i],2)
        skin = bytes(int(min(x,y,z)==0 or max(x,y,z)==n-1)
                     for z in range(n) for y in range(n) for x in range(n))
        air = [bytes([1])*n**2]*4
        raw,_ = unit.carve_plans(size,body,air,skin)
        self.assertEqual((raw[i],raw[i-n]),(0,0))
        result,_ = unit.carve_plans(size,body,air,skin,cuts=f"{i:05x}2")
        self.assertEqual((result[i],result[i-n],result[i+n]),(0x61,0x61,0))

    def test_horizontal_voids_require_structure_and_protect_role_and_hull(self):
        n = 15
        size = (n,)*3
        idx = lambda x,y,z: x+n*(y+n*z)
        skin = bytes(int(min(x,y,z)==0 or max(x,y,z)==n-1)
                     for z in range(n) for y in range(n) for x in range(n))
        body = bytearray([0x61])*n**3
        body[idx(6,5,3)] = 0x52
        body[idx(7,5,3)] = 0x23
        body[idx(5,5,3)] = 0
        air = [bytearray(n*n) for _ in range(4)]
        for z in range(1,9):
            for x in range(1,10):
                air[1][x+n*z] = 1
        for x in range(1,13):
            air[1][x+n*12] = 1
        result, stats = unit.carve_plans(size,bytes(body),air,skin)
        self.assertGreater(stats["removed"],0)
        self.assertEqual(stats["removed"],sum(a!=b for a,b in zip(body,result)))
        self.assertEqual(result[idx(4,5,3)],0)
        for i in [idx(6,5,3),idx(7,5,3),idx(5,5,3),idx(4,5,7),idx(4,5,12),idx(4,12,3)]:
            self.assertEqual(result[i],body[i])
        self.assertTrue(all(a==b for a,b,s in zip(body,result,skin) if s))
        self.assertEqual(stats["components"],1)

    def test_thin_black_outlines_do_not_excavate_rooms(self):
        n = 9
        seam = bytes(int(i//n==3) for i in range(n*n))
        with self.assertRaisesRegex(ValueError,"no enclosed voids"):
            unit.carve_plans((n,)*3,b"\x61"*n**3,[seam]*4,bytes(n**3))

    def test_void_masks_preserve_connectivity_across_a_critical_bridge(self):
        n=15
        idx = lambda x,y,z: x+n*(y+n*z)
        air = [bytearray(n*n) for _ in range(4)]
        for x in range(3,10):
            for z in range(1,6):
                air[1][x+n*z]=1
        body=bytearray([0x61])*n**3
        skin=bytearray(n**3)
        skin[idx(6,5,3)]=1
        result,stats=unit.carve_plans((n,)*3,body,air,skin)
        self.assertGreater(stats["restored"],0)
        self.assertEqual(result[idx(6,5,3)],0x61)
        self.assertEqual(stats["components"],1)
        self.assertEqual(stats["removed"]+stats["restored"],sum(stats["candidates"]))



    def test_layer_decoder_distinguishes_dark_finish_from_void_before_resizing(self):
        # Four 4x4 panels, each sampled to a 2x2 material plane.
        boxes = dict(zip(("top","side","front","section"),
                         [(0,0,4,4),(4,0,8,4),(0,4,4,8),(4,4,8,8)]))
        pixels = []
        for y in range(8):
            for x in range(8):
                if y%4 < 2:
                    pixels.append(unit.PALETTE[4] if x%4 < 2 else (0,0,0))
                else:
                    pixels.append(unit.PALETTE[(7,9,10,12)[x//4+2*(y//4)]])
        with patch.object(unit,"EDGE",8),patch.object(unit,"bounds",return_value=boxes):
            air = []
            layers,_ = unit.read_layers(None,lambda *args:pixels,(2,4,2),bytes([1])*4,air=air)
            self.assertEqual(air,[bytes([0,1,0,0])]*4)
            self.assertEqual(layers,[bytes([4,0,k,k]) for k in (7,9,10,12)])
            with self.assertRaisesRegex(ValueError, "aspect ratio mismatch"):
                unit.read_layers(None,lambda *args:pixels,(2,4,4),bytes([1])*8)

    def test_layers_reject_mismatch_and_duplicate_images(self):
        top = bytes([1])*16
        read = lambda *args: [(25,60,150)]*64
        views = dict.fromkeys((*unit.VIEWS, "section"),(0,0,8,8))
        with patch.object(unit,"EDGE",8),patch.object(unit,"bounds",return_value=views):
            with self.assertRaisesRegex(ValueError, "footprint mismatch"):
                unit.read_layers(None,read,(4,4,4),bytes(16))
            with self.assertRaisesRegex(ValueError, "identical"):
                unit.read_layers(None,read,(4,4,4),top)
            greys = [(v,v,v) for v in (80,130,180,220) for _ in range(16)]
            boxes = dict(zip(views,[(0,0,4,4),(4,0,8,4),(0,4,4,8),(4,4,8,8)]))
            with patch.object(unit,"bounds",return_value=boxes),patch.object(unit,"EDGE",8):
                mixed = [(25,60,150) if i//8 < 4 or i%8 < 4 else p
                         for i,p in enumerate(greys)]
                with self.assertRaisesRegex(ValueError, "layer 4 needs coloured"):
                    unit.read_layers(None,lambda *args:mixed,(2,2,2),bytes([1])*4)
        with self.assertRaisesRegex(ValueError, "hybrid"):
            unit.compile_body(None,None,(4,4,4),2,True,[],None,None,layers="l.png")
        with self.assertRaises(ValueError):
            studio["raster_body"]({"ai_sheet":"a.png","ai_layers":"../l.png"},
                                  ROOT,(6,6,6),2,True)

    def test_width_evidence_trims_center_only_and_keeps_projected_support(self):
        size = nx,ny,nz = 5,3,12
        body = bytes([1])*(nx*ny*nz)
        mask = bytes([1])*(nx*ny)
        rows = [240,240,40,240,240]
        raw = bytes(v for v in rows for _ in range(6))*(ny*2)
        out, report = unit.constrain_width(size,body,mask,mask,raw)
        self.assertGreater(report["removed"],0)
        self.assertEqual(sum(out)+report["removed"],sum(body))
        for x in range(nx):
            for z in range(nz):
                self.assertTrue(any(out[x+nx*(y+ny*z)] for y in range(ny)))
            for y in range(ny):
                row = out[x+nx*y::nx*ny]
                self.assertTrue(any(row))
                self.assertEqual(row,row[::-1])
                if x!=2:
                    self.assertTrue(all(row))
        with self.assertRaisesRegex(ValueError,"width silhouette"):
            unit.constrain_width(size,body,mask,bytes(len(mask)),raw)
        with self.assertRaisesRegex(ValueError,"contrasting grayscale"):
            unit.constrain_width(size,body,mask,mask,bytes([128])*len(raw))

    def test_width_one_sample_gap_requires_confirmation_on_two_axes(self):
        size = nx,ny,nz = 5,5,12
        body = bytes([1])*(nx*ny*nz)
        mask = bytes([1])*(nx*ny)
        registered = bytearray(mask)
        registered[12] = 0
        for rows, inferred in (([240,40,40,40,240],1), ([240,240,40,240,240],0)):
            raw = bytes(v for v in rows for _ in range(6))*(ny*2)
            out, report = unit.constrain_width(size,body,mask,registered,raw)
            self.assertEqual(report["interpolated"],inferred)
            self.assertEqual(sum(out[12::nx*ny])<nz,bool(inferred))

    def test_top_step_has_no_phantom_ceiling_or_next_slice(self):
        # The next slice starts solid. It cannot cover the higher shoulder.
        layer = bytes([0x61]*6+[0,0x61,0x61]+[0,0,0x61])
        shapes, sources = {}, {"run":0}
        unit.slope_runs((3,4,3),layer*3,shapes,sources)
        self.assertEqual(shapes,{7:2,19:2,31:2})

    def test_width_spurs_count_towards_target(self):
        size = nx,ny,nz = 5,3,24
        mask = bytes([1])*(nx*ny)
        body = bytearray([1])*(nx*ny*nz)
        i = 2+nx
        body[i::nx*ny] = bytes(z in (0,11,12,13,23) for z in range(nz))
        for level,expected in ((32,[11,12,13]),(43,[0,11,12,13,23]),(55,[0,11,12,13,23])):
            raw = bytes(v for v in [240,level,level,level,240] for _ in range(6))*(ny*2)
            result,_ = unit.constrain_width(size,body,mask,mask,raw)
            self.assertEqual([z for z,v in enumerate(result[i::nx*ny]) if v],expected)

    def test_contour_below_overhang_uses_real_supported_diagonal(self):
        cells = bytes([0x61]*3+[0,0x61,0x61]+[0,0,0x61]+[0]*3+[0x61]*3)
        shapes, sources = {}, {"run":0}
        unit.slope_runs((3,5,1), cells, shapes, sources)
        self.assertEqual(shapes, {4:2})
        self.assertEqual(sources["run"],1)
        for override in (0x62,0):
            shapes.clear()
            unit.slope_runs((3,5,1),cells[:4]+bytes([override])+cells[5:],shapes,sources)
            self.assertNotIn(4,shapes)

    def test_width_path_cannot_escape_recipe(self):
        with self.assertRaises(ValueError):
            studio["raster_body"]({"ai_sheet":"a.png","ai_width":"../w.png"},ROOT,(6,6,6),2,True)
        with self.assertRaisesRegex(ValueError, "boolean"):
            studio["raster_body"]({"ai_sheet":"a.png","ai_contour_fit":"true"},ROOT,(6,6,6),2,True)

    def test_depth_camera_stretch_checked_before_resizing(self):
        boxes = {k:(10,20,110,120) for k in unit.VIEWS}
        self.assertEqual(unit.depth_registration(boxes,boxes),dict.fromkeys(unit.VIEWS,1))
        with self.assertRaisesRegex(ValueError,"side depth aspect"):
            unit.depth_registration(boxes,dict(boxes,side=(0,0,180,100)))

    def test_measured_roof_slab_and_depth_direction(self):
        size = nx,ny,nz = 3,3,1
        color = bytes([80,90,120])
        side = bytearray(color*4*nx*ny)
        front = color*4*ny
        volume = bytes([0x61]*6+[0,0x61,0x61])
        panels = {"side":side,"front":front}
        depth = {"top":b"".join(bytes([v]*6) for v in [10,100,200]*2)}
        cuts,stats=unit.roof_shapes(size,volume,panels,depth)
        self.assertEqual(cuts,"000072")
        self.assertEqual(stats["wedges"],1)
        side[6:12]=bytes(unit.KEY)*2
        cuts,stats=unit.roof_shapes(size,volume,panels,depth)
        self.assertEqual(cuts,"000071")
        self.assertEqual(stats["slabs"],1)
        self.assertEqual(unit.roof_shapes(size,volume[:7]+b"\x62\x61",panels,depth)[0],"")

    def test_roof_wedges_cover_all_four_rotations(self):
        for lo,hi,code in [(3,5,2),(5,3,3),(1,7,4),(7,1,5)]:
            colors={"side":bytes([90]*108),"front":bytes([90]*108)}
            volume=bytearray([0x61]*27)
            volume[lo%3+3*(2+3*(lo//3))]=0
            depth=bytearray([100]*108)
            for x in range(6):
                for z in range(6):
                    i=z//2*3+x//2
                    depth[3*(6*z+x):3*(6*z+x+1)]=bytes([10 if i==lo else 200 if i==hi else 100])*3
            packed,_=unit.roof_shapes((3,3,3),volume,colors,{"top":depth})
            self.assertIn(f"00010{code}",packed)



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
