"""Headless V5 package tests. No bpy, GPU, executable, or source art required."""
from pathlib import Path
import json
import struct
import tempfile
import unittest

import numpy as np
from PIL import Image

from aaa_audit import basis, check_matched, check_scenes, check_survival, glb_chunks, read_glb, read_vxm, view_bytes
from aaa_blender_kit import embed_maps
from aaa_build import Run, STAGES
from aaa_recipe import MAPS, MODELS, SCENES, fingerprint, verify_manifest
from aaa_showcase_html import slots
import vxm2_compile as compiler


class BuildTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_hash_order_and_recipe_changes(self):
        self.assertEqual(fingerprint({"x":2, "y":1}), fingerprint({"y":1, "x":2}))
        self.assertNotEqual(fingerprint({"x":2}), fingerprint({"x":3}))
        self.assertEqual(len({fingerprint(s.manifest()) for s in MODELS.values()}), len(MODELS))

    def test_failed_or_partial_run_preserves_previous_pointer(self):
        def new():
            return Run(self.root, MODELS["nimbus"], "draft", "showcase")
        first = new()
        for stage in STAGES:
            first.stage(stage)
        (first.path/"proof").write_bytes(b"first")
        first.finish()
        pointer = first.home/"CURRENT"
        for failure in (RuntimeError("after bake"), None):
            attempt = new()
            for name in STAGES[:4]:
                attempt.stage(name)
            attempt.finish(failure)
            self.assertEqual(pointer.read_text().strip(),first.id)
            self.assertFalse(verify_manifest(attempt.path)["complete"])
        self.assertTrue(verify_manifest(first.path)["complete"])
        (first.path/"proof").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "Changed artifact"):
            verify_manifest(first.path)

    def test_pipeline_order_and_unverified_slots(self):
        run = Run(self.root, MODELS["nimbus"], "draft", "showcase")
        with self.assertRaisesRegex(ValueError, "Unexpected stage"):
            run.stage("capture")
        for stage in STAGES:
            run.stage(stage)
        (run.path/"proof").write_text("ok")
        run.finish()
        run.data["slots"] = {"cells":"shots/break/0000.preview.jpg"}
        (run.path/"manifest.json").write_text(json.dumps(run.data))
        with self.assertRaisesRegex(ValueError, "Unverified capture"):
            verify_manifest(run.path)

    def test_survival_requires_live_breach_core_and_cold_fragments(self):
        replay = "".join(f"{name} tick={tick} alive=true cells={count} detached={100-count} "
                         "revision=0 hash=1234567890abcdef\n" for name, tick, count in
                         [("before", 0, 100), ("survival", 20, 95), ("end", 700, 95)]) + "intact core=27"
        capture = ("STUDIO matched=1\nSTUDIO shell state=Powered lit=true\n"
                   "STUDIO shell state=Unpowered lit=false\nSTUDIO pbr_cut state=Powered lit=false")
        self.assertEqual(check_survival(replay, capture, 100, 27)["intact_core"], 27)
        for bad in ("alive=false", "cells=96", "detached=0", "core=26"):
            old = dict(alive="true", cells="95", detached="5", core="27")
            key = bad.split("=")[0]
            with self.assertRaises(ValueError):
                check_survival(replay.replace(key+"="+old[key], bad), capture, 100, 27)
        for bad in ("Unpowered lit=true", "Burned lit=false", "pbr_cut state=Unpowered"):
            old = "pbr_cut state=Powered" if bad.startswith("pbr_cut") else "Unpowered lit=false"
            with self.assertRaises(ValueError):
                check_survival(replay, capture.replace(old, bad), 100, 27)

    def test_exact_match_count_and_slot_semantics(self):
        check_matched("STUDIO matched=2", 2)
        for log in ["", "STUDIO matched=1", "STUDIO matched=20", "STUDIO matched=2\nSTUDIO matched=1"]:
            with self.assertRaises(ValueError):
                check_matched(log, 2)
        shot = self.root/"break"/"0000.preview.jpg"
        shot.parent.mkdir()
        shot.write_bytes(b"preview")
        caption = slots(dict(ingame_f3=shot))[0]["caption"]
        self.assertNotIn("F3",caption)
        self.assertNotEqual(caption,slots(dict(slots={"cells":shot}))[0]["caption"])

    def test_published_capture_names_distinguish_aim_and_ready(self):
        run = Run(self.root, MODELS["behemoth"], "final", "showcase")
        for stage in STAGES:
            run.stage(stage)
        paths = {"clean":"captures/showcase/0000.preview.jpg",
                 "cells":"captures/cells/0000.preview.jpg",
                 "rot90":"captures/rot90/01-aim.preview.jpg"}
        ready = "captures/rot90/00-ready.preview.jpg"
        for path in [*paths.values(), ready]:
            (run.path/path).parent.mkdir(parents=True, exist_ok=True)
            (run.path/path).write_bytes(b"preview")
        run.data["slots"] = paths
        run.data["provenance"]["captures"] = {key:["blast.exe"] for key in paths}
        folder = run.finish()
        self.assertEqual(verify_manifest(folder)["slots"], paths)
        paths["rot90"] = ready
        (folder/"manifest.json").write_text(json.dumps(run.data))
        with self.assertRaisesRegex(ValueError, "Unverified capture"):
            verify_manifest(folder)

    def test_template_sha_detects_equal_count_role_finish_and_stale_dims(self):
        grid = np.array([[[0x52,0x63,0x11],[0x11,0x24,0x24]]],np.uint8)
        cells = [(x,y,z,int(grid[z,y,x])) for z,y,x in np.argwhere(grid)]
        compiler.write_studio_scenes(self.root, (3,2,1), 200, 1, 1, cells)
        signatures = check_scenes(self.root,grid,200,1)
        self.assertEqual(set(signatures),set(SCENES))
        self.assertEqual(len(set(signatures.values())),1)
        path = self.root/"impact.ron"
        original = path.read_text()
        for old,new in [("526311","526315"), ("526311","526321"), ("(3, 2, 1)","(2, 3, 1)"),
                        ("cell_mm:Some(200)","cell_mm:Some(100)"), ("rotating_at:Some(1)","rotating_at:Some(0)")]:
            self.assertIn(old,original)
            path.write_text(original.replace(old,new))
            with self.assertRaisesRegex(ValueError,"Stale impact"):
                check_scenes(self.root,grid,200,1)

    def test_embed_replacement_no_bloat_and_missing_tangents(self):
        path = self.root/"mesh.glb"
        doc = dict(asset={"version":"2.0"},buffers=[{"byteLength":4}],
                   bufferViews=[dict(buffer=0,byteLength=4)],accessors=[dict(bufferView=0)],
                   materials=[dict(name="panel")], meshes=[dict(primitives=[dict(attributes={})])])
        meta = json.dumps(doc).encode()
        meta += b" "*(-len(meta)%4)
        path.write_bytes(struct.pack("<4sIII4s",b"glTF",2,32+len(meta),len(meta),b"JSON")+meta+
                         struct.pack("<I4s",4,b"BIN\0")+b"mesh")
        maps = {k:self.root/(k+".png") for k in MAPS}
        for p in maps.values():
            Image.new("RGB",(16,16)).save(p)
        embed_maps(path,maps)
        first = path.read_bytes()
        embed_maps(path,maps)
        self.assertEqual(first,path.read_bytes())
        Image.new("RGB",(16,16),(0,0,1)).save(maps["orm"])
        pngs = {k:p.read_bytes() for k,p in maps.items()}
        with self.assertRaisesRegex(ValueError,"Stale embedded orm"):
            read_glb(path,pngs)
        embed_maps(path,maps)
        doc, buf = glb_chunks(path)
        self.assertEqual(view_bytes(doc,buf,0),b"mesh")
        self.assertEqual(len(doc["bufferViews"]),5)
        self.assertEqual(view_bytes(doc,buf,doc["images"][2]["bufferView"]),pngs["orm"])
        with self.assertRaisesRegex(ValueError,"tangents"):
            read_glb(path,pngs)
        before = path.read_bytes()
        maps["albedo"].unlink()
        with self.assertRaises(FileNotFoundError):
            embed_maps(path,maps)
        self.assertEqual(path.read_bytes(),before)

    def test_independent_binary_reader_rejects_bad_flags_qoi_and_truncation(self):
        q = compiler.encode_qoi(Image.new("RGB",(16,16)))
        v = np.zeros((3,12),np.float32)
        v[1,0] = v[2,1] = v[:,5] = v[:,8] = v[:,11] = 1.
        path = self.root/"model.vxm"
        compiler.write_vxm2(path,100,0,0,1,1,"A","B",q,b"",b"",b"",(1,1,1),
                            [(0,0,0,17)],v,[(0,1,2,0,0,0)])
        raw = path.read_bytes()
        self.assertEqual(read_vxm(path)["frames"][0]["used"],3)
        for bad in [raw[:-1],raw+b"x",raw[:5]+b"\1"+raw[6:],raw[:-1]+b"\2",raw.replace(b"qoif",b"qoiX")]:
            path.write_bytes(bad)
            with self.assertRaises(ValueError):
                read_vxm(path)

    def test_basis_rejects_parallel_and_accepts_mirror(self):
        n = np.array([[0.,0.,1.]])
        self.assertEqual(basis(n,np.array([[1.,0.,0.,-1.]])),0.)
        with self.assertRaises(ValueError):
            basis(n,np.array([[0.,0.,1.,1.]]))


if __name__ == "__main__":
    unittest.main()
