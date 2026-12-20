"""Focused unit tests for `scripts/vxm2_compile.py` (QOI encoding, VXM2 header & binary invariants)."""
from __future__ import annotations

import struct
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
from PIL import Image
import trimesh

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))

import vxm2_compile as vc  # noqa: E402


def _decode_qoi_py(blob: bytes) -> tuple[int, int, np.ndarray]:
    """Minimal reference QOI decoder to cross-check our encoder independently."""
    assert blob[:4] == b"qoif"
    w, h, ch, cs = struct.unpack(">IIBB", blob[4:14])
    assert ch == 4
    out = bytearray(w * h * 4)
    index = [(0, 0, 0, 0)] * 64
    r, g, b, a = 0, 0, 0, 255
    p = 14
    run = 0
    end = len(blob) - 8
    for px in range(w * h):
        if run > 0:
            run -= 1
        elif p < end:
            b1 = blob[p]
            p += 1
            if b1 == 0xFE:
                r, g, b = blob[p], blob[p + 1], blob[p + 2]
                p += 3
            elif b1 == 0xFF:
                r, g, b, a = blob[p], blob[p + 1], blob[p + 2], blob[p + 3]
                p += 4
            elif (b1 & 0xC0) == 0x00:
                r, g, b, a = index[b1]
            elif (b1 & 0xC0) == 0x40:
                r = (r + ((b1 >> 4) & 3) - 2) & 0xFF
                g = (g + ((b1 >> 2) & 3) - 2) & 0xFF
                b = (b + (b1 & 3) - 2) & 0xFF
            elif (b1 & 0xC0) == 0x80:
                b2 = blob[p]
                p += 1
                vg = (b1 & 0x3F) - 32
                r = (r + vg - 8 + ((b2 >> 4) & 0x0F)) & 0xFF
                g = (g + vg) & 0xFF
                b = (b + vg - 8 + (b2 & 0x0F)) & 0xFF
            elif (b1 & 0xC0) == 0xC0:
                run = b1 & 0x3F
            index[(r * 3 + g * 5 + b * 7 + a * 11) & 63] = (r, g, b, a)
        o = px * 4
        out[o : o + 4] = bytes((r, g, b, a))
    return w, h, np.frombuffer(bytes(out), dtype=np.uint8).reshape((h, w, 4))


class Vxm2CompileTests(unittest.TestCase):
    def test_qoi_roundtrip_gradient_and_runs(self) -> None:
        h, w = 32, 32
        img = np.zeros((h, w, 4), dtype=np.uint8)
        for y in range(h):
            for x in range(w):
                if y < 8:
                    img[y, x] = (40, 180, 255, 255)  # long run
                else:
                    img[y, x] = ((x * 7) & 255, (y * 11) & 255, ((x ^ y) * 5) & 255, 255)
        pil_img = Image.fromarray(img, mode="RGBA")
        enc = vc.encode_qoi(pil_img, 32, channels=4)
        dw, dh, dec = _decode_qoi_py(enc)
        self.assertEqual((dw, dh), (w, h))
        np.testing.assert_array_equal(dec, img)

    def test_compile_simple_glb_to_vxm2(self) -> None:
        import json
        import subprocess

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            dummy_im = Image.new("RGB", (4, 4), (128, 128, 128))
            hull = trimesh.creation.box(extents=(3.0, 1.0, 2.0))
            hull.apply_translation((0.0, 0.5, 0.0))
            hull.visual = trimesh.visual.TextureVisuals(
                uv=np.tile(np.array([[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]), (len(hull.vertices) // 4 + 1, 1))[: len(hull.vertices)],
                image=dummy_im,
            )
            turret = trimesh.creation.box(extents=(1.6, 0.7, 1.2))
            turret.apply_translation((0.2, 1.35, 0.0))
            turret.visual = trimesh.visual.TextureVisuals(
                uv=np.tile(np.array([[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]]), (len(turret.vertices) // 4 + 1, 1))[: len(turret.vertices)],
                image=dummy_im,
            )
            scene = trimesh.Scene()
            scene.add_geometry(hull, node_name="hull_body", geom_name="hull_body")
            scene.add_geometry(turret, node_name="turret_main", geom_name="turret_main")
            glb_path = root / "tank.glb"
            scene.export(str(glb_path))

            for name, rgb in (("albedo.png", (120, 140, 160)), ("normal.png", (128, 128, 255)), ("orm.png", (255, 110, 180)), ("emissive.png", (0, 200, 255))):
                Image.new("RGB", (64, 64), rgb).save(root / name)

            out_dir = root / "studio"
            res = subprocess.run(
                [
                    sys.executable,
                    str(ROOT / "vxm2_compile.py"),
                    "--glb", str(glb_path),
                    "--albedo", str(root / "albedo.png"),
                    "--normal", str(root / "normal.png"),
                    "--orm", str(root / "orm.png"),
                    "--emissive", str(root / "emissive.png"),
                    "--out", str(out_dir),
                    "--title", "TestUnit",
                    "--callsign", "TST-1",
                    "--target-length", "5.0",
                    "--mm", "200",
                    "--tex-size", "64",
                    "--turret-y-frac", "0.55",
                    "--emissive-strength", "5.5",
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertIn("[OK] VXM2 compiled", res.stdout)
            vxm_path = out_dir / "model.vxm"
            self.assertTrue(vxm_path.exists())
            blob = vxm_path.read_bytes()
            self.assertEqual(blob[:4], b"VXM2")
            stats = json.loads((out_dir / "stats.json").read_text(encoding="utf-8"))
            self.assertGreater(stats["cells"], 10)
            self.assertGreater(stats["sliced_tris"], 400)
            self.assertTrue((out_dir / "scene.ron").exists())
            self.assertTrue((out_dir / "duel.ron").exists())

            # Verify binary VXM2 has ZERO unsliced giant triangles (> 1.02 cell span)
            at = 4 + 6 + 12
            at += 1 + blob[at]
            at += 1 + blob[at]
            for _ in range(4):
                ql, = struct.unpack_from("<I", blob, at)
                at += 4 + ql
            nx, ny, nz, count = struct.unpack_from("<BBBH", blob, at)
            at += 5 + count * 5
            vcnt, = struct.unpack_from("<I", blob, at)
            at += 4
            verts = np.frombuffer(blob, dtype="<f4", count=vcnt * 12, offset=at).reshape((vcnt, 12))
            at += vcnt * 48
            tcnt, = struct.unpack_from("<I", blob, at)
            at += 4
            tris = np.array([struct.unpack_from("<III", blob, at + i * 16) for i in range(tcnt)])
            tp = verts[tris, :3]
            max_span = float((tp.max(axis=1) - tp.min(axis=1)).max())
            self.assertLessEqual(max_span, 1.02, f"Unsliced triangle span {max_span} cells > 1.02!")

    def test_tangent_handedness_matches_bevy_opengl_normal_maps(self) -> None:
        # Quad in XY plane facing +Z, with glTF top-down V (y=1 -> v=0 top, y=0 -> v=1 bottom)
        pos = np.array([[0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 0.0]], dtype=np.float64)
        nrm = np.tile(np.array([[0.0, 0.0, 1.0]], dtype=np.float64), (4, 1))
        uv = np.array([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], dtype=np.float64)
        faces = np.array([[0, 2, 1], [0, 3, 2]], dtype=np.int64)
        tan = vc.compute_tangents(pos, nrm, uv, faces)
        # Bevy calculates B = w * cross(N, T). OpenGL +G (+Nt.y) must tilt world normal UP (+Y)!
        for i in range(4):
            t_vec = tan[i, :3]
            w = tan[i, 3]
            b_vec = w * np.cross(nrm[i], t_vec)
            np.testing.assert_allclose(t_vec, [1.0, 0.0, 0.0], atol=1e-5)
            np.testing.assert_allclose(b_vec, [0.0, 1.0, 0.0], atol=1e-5)


if __name__ == "__main__":
    unittest.main()
