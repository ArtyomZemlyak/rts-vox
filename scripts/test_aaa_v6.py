import ast
import json
import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import numpy as np
from PIL import Image

from aaa_audit import surface_samples
from aaa_blender_kit import prepare_registered_detail_maps, unpaint
from aaa_materials import finish_tile, grain_ratio, part_phase
from aaa_recipe import Finish, MODELS
from aaa_strip_test import continuity, registration

ROOT = Path(__file__).resolve().parents[1]


class MaterialTests(unittest.TestCase):
    @unittest.skipUnless(importlib.util.find_spec("bpy"), "requires Blender shader nodes")
    def test_team_graph_overrides_in_provenance(self):
        import bpy
        from aaa_blender_kit import make_pbr_material, material_record
        from aaa_materials import team_paint
        with tempfile.TemporaryDirectory() as tmp:
            panel = make_pbr_material("test-alloy", reg_cache_dir=Path(tmp),
                                      finish=Finish(grain=.15, scratches=True))
            team = team_paint(panel, "team-test", metallic_scale=.025)
            try:
                plain, iff = map(material_record, (panel,team))
                self.assertTrue(plain["finish"]["scratches"])
                self.assertAlmostEqual(plain["finish"]["grain"], .15)
                self.assertFalse(iff["finish"]["scratches"])
                self.assertAlmostEqual(iff["finish"]["grain"], .15*.4)
                self.assertAlmostEqual(iff["metallic"], .025)
            finally:
                for mat in (team,panel):
                    bpy.data.materials.remove(mat)

    def test_paint_does_not_change_substrate(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)/"panel.png"
            base = np.full((256,256), 153, np.uint8)
            base[:,110:118] = 51
            base[110:119,138:147] = 241
            mask = np.zeros_like(base)
            mask[60:160,80:160] = 255
            def maps(lum, **opts):
                Image.fromarray(lum).save(path)
                files = prepare_registered_detail_maps(path, path.parent, 256, **opts)
                return files, [np.array(Image.open(f)) for f in files]
            _, reference = maps(base)
            painted = np.where(mask, np.uint8(35), base)
            files, plain = maps(painted)
            keyed, protected = maps(painted, mask=Image.fromarray(mask), substrate=Image.fromarray(base))
            self.assertNotEqual(files, keyed)
            self.assertNotEqual(files, maps(painted, deadzone=.01)[0])
            self.assertLess(plain[0][65,100], protected[0][65,100])
            for a,b in zip(reference, protected):
                np.testing.assert_array_equal(a,b)
            self.assertLess(protected[0][111,114], protected[0][111,94])
            self.assertGreater(protected[0][114,142], protected[0][111,94])
            flat = np.where(mask, 51., 153.)
            np.testing.assert_allclose(unpaint(flat, mask), 153.)

    def test_normalization_and_two_depths(self):
        f = Finish(grain=.2, scratches=True)
        tile = finish_tile(f)
        np.testing.assert_array_equal(tile, finish_tile(f))
        ratio = tile[:,:,0]* (2/255)
        self.assertAlmostEqual(ratio.mean(), 1., places=5)
        self.assertGreater(ratio.std(), .1)
        self.assertTrue(np.all(grain_ratio(np.zeros(4)) == .68))
        d = tile[:,:,1]/255
        self.assertTrue(np.any((d > f.primer) & (d < f.bare)))
        self.assertTrue(np.any(d > f.bare))
        self.assertNotEqual(part_phase("hull"), part_phase("turret"))
        with self.assertRaises(ValueError):
            Finish(primer=.8, bare=.3)

    def test_fragment_and_shifted_uv(self):
        v = np.zeros((6,12))
        v[:3,:3] = [[0,0,0],[1,0,0],[0,0,1]]
        v[3:,:3] = v[:3,:3] + [0,1,0]
        v[:,6:8] = .3 + v[:,[0,2]]*.25
        t = np.array([([0,1,2],0,0,0),([3,4,5],1,1,1)],
                     dtype=[("v","i4",3),("o","i4"),("l","i4"),("f","i4")])
        args = (t, np.array([[0,0,0],[0,1,0]]), np.ones((1,2,1)),
                {"orm":np.arange(64).reshape(8,8)}, 1)
        result = surface_samples(v,*args)
        self.assertEqual(len(result["samples"]), 2)
        self.assertLess(result["max_error"], 1e-10)
        shifted = v.copy()
        shifted[3:,6] += .125
        with self.assertRaisesRegex(ValueError, "registration"):
            surface_samples(shifted,*args,reference=result["samples"])


class StripTests(unittest.TestCase):
    def test_sweep_requires_motion_and_rejects_lost_highlights(self):
        x = np.arange(64)[None,:]
        off = np.stack([np.exp(-((x-i)/8)**2) for i in (15,23,31,39,47)])
        self.assertTrue(continuity(off*.98,off)["passed"])
        self.assertFalse(continuity(np.roll(off,18,axis=-1),off)["passed"])
        self.assertFalse(continuity(off,off)["passed"])
        static = np.repeat(off[:1], 5, axis=0)
        self.assertFalse(continuity(static*.98,static)["passed"])
        with self.assertRaisesRegex(ValueError, "UV registration"):
            registration(x,x+.125)


class LookupTests(unittest.TestCase):
    def lookup(self,*args):
        # Audit opens in the actual CLI process, including imports and failed opens.
        script = """
import runpy,sys,os
def audit(event,args):
    if event=='open' and not isinstance(args[0],int):
        name=os.fsdecode(args[0]).lower()
        if name.endswith(('.glb','.gltf','.vxm','.html','.png','.jpg','.jpeg','.webp','.qoi','.log')):
            print('Unexpected asset read', name, file=sys.stderr)
            os._exit(91)
sys.addaudithook(audit)
sys.path.insert(0,'scripts')
sys.argv=['scripts/asset-studio.py','styles',*sys.argv[1:],'--json']
runpy.run_path(sys.argv[0],run_name='__main__')
"""
        output = subprocess.check_output([sys.executable,"-B","-c",script,*args],cwd=ROOT)
        return json.loads(output)

    def test_source_symbols_and_lightweight_lookups(self):
        cards = self.lookup()
        self.assertEqual(len(cards), 12)
        self.assertEqual(len({c["id"] for c in cards}), len(cards))
        for card in cards:
            path = (ROOT/card["source"]).resolve()
            self.assertTrue(path.is_relative_to(ROOT))
            tree = ast.parse(path.read_text(encoding="utf-8-sig"))
            self.assertIn(card["entry"], {n.name for n in tree.body if isinstance(n,ast.FunctionDef)})
        aaa = self.lookup("--pipeline","VXM2-v1")
        self.assertEqual({c["model_id"] for c in aaa}, set(MODELS))
        for card in aaa:
            self.assertEqual(card, self.lookup("show",card["id"]))
            code = self.lookup("code",card["id"])
            self.assertEqual(code["entry"],card["entry"])
            self.assertEqual(code["source"], "scripts/"+MODELS[card["model_id"]].builder+".py")
            for name in "mechanism keep change control risk evidence required_views".split():
                self.assertTrue(card[name])
        self.assertEqual(self.lookup("eclipse")[0]["id"],"eclipse")
        self.assertEqual(self.lookup("eclipse_t1")[0]["id"],"aaa-eclipse-obsidian-edge")
        self.assertEqual(self.lookup("--damage","intact","--material","sand"), [aaa[0]])


if __name__ == "__main__":
    unittest.main()
