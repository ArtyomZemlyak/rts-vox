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
