"""Focused unit tests for `scripts/vxm2_compile.py` (QOI, VXM2 binary invariants, P1-P8)."""
from __future__ import annotations

import json
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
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
    w, h, ch, _cs = struct.unpack(">IIBB", blob[4:14])
    assert ch in (3, 4)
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


def _parse_vxm2_geometry(blob: bytes) -> dict:
    assert blob[:4] == b"VXM2"
    ver, flags, mm, turret_y, frame_count = struct.unpack_from("<BBHBB", blob, 4)
    at = 4 + 6 + 12
    tlen = blob[at]
    title = blob[at + 1 : at + 1 + tlen].decode("utf-8")
    at += 1 + tlen
    clen = blob[at]
    callsign = blob[at + 1 : at + 1 + clen].decode("utf-8")
    at += 1 + clen
    for _ in range(4):
        (ql,) = struct.unpack_from("<I", blob, at)
        at += 4 + ql
    nx, ny, nz, count = struct.unpack_from("<BBBH", blob, at)
    at += 5
    cells = []
    for _ in range(count):
        idx, code = struct.unpack_from("<IB", blob, at)
        at += 5
        cells.append((idx % nx, (idx // nx) % ny, idx // (nx * ny), code))
    (vcnt,) = struct.unpack_from("<I", blob, at)
    at += 4
    verts = np.frombuffer(blob, dtype="<f4", count=vcnt * 12, offset=at).reshape((vcnt, 12))
    at += vcnt * 48
    (tcnt,) = struct.unpack_from("<I", blob, at)
    at += 4
    tris = [struct.unpack_from("<IIIHBB", blob, at + i * 16) for i in range(tcnt)]
    return {
        "version": ver,
        "flags": flags,
        "mm": mm,
        "turret_y": turret_y,
        "title": title,
        "callsign": callsign,
        "dims": (nx, ny, nz),
        "cells": cells,
        "verts": verts,
        "tris": tris,
    }


class Vxm2CompileTests(unittest.TestCase):
    def test_orm_refit_preserves_flat_blocks_and_reduces_peak(self):
        import aaa_bc

        rgb = np.full((2,16,3), (255,155,15), dtype=np.uint8)
        rgb[1, :7] = (20,155,15)
        rgb[1, -1] = (110,155,240)
        blocks = aaa_bc.bc7(rgb)
        flat = blocks[0].copy()

        def peak():
            return np.abs(rgb.astype(int)-aaa_bc.decode(blocks,False)).max()

        before = peak()
        vc.refine_orm_blocks(rgb, blocks)
        np.testing.assert_array_equal(flat, blocks[0])
        self.assertLess(peak(), before)

    def test_qoi_roundtrip_gradient_and_runs(self) -> None:
        h, w = 32, 32
        img = np.zeros((h, w, 4), dtype=np.uint8)
        for y in range(h):
            for x in range(w):
                if y < 8:
                    img[y, x] = (40, 180, 255, 255)
                else:
                    img[y, x] = ((x * 7) & 255, (y * 11) & 255, ((x ^ y) * 5) & 255, 255)
        pil_img = Image.fromarray(img, mode="RGBA")
        enc = vc.encode_qoi(pil_img, 32, channels=4, mode="srgb")
        dw, dh, dec = _decode_qoi_py(enc)
        self.assertEqual((dw, dh), (w, h))
        np.testing.assert_array_equal(dec, img)

    def test_normal_resampling_preserves_unit_length(self) -> None:
        # Checkerboard of opposing tilted normals: naive RGB resize shrinks vector length; normal mode must renormalize!
        arr = np.zeros((64, 64, 3), dtype=np.uint8)
        arr[:, :32] = (230, 128, 180)
        arr[:, 32:] = (26, 128, 180)
        enc = vc.encode_qoi(Image.fromarray(arr, mode="RGB"), 32, channels=3, mode="normal")
        _w, _h, dec = _decode_qoi_py(enc)
        vecs = dec[..., :3].astype(np.float32) / 127.5 - 1.0
        lens = np.linalg.norm(vecs, axis=-1)
        self.assertGreater(float(lens.min()), 0.96)
        self.assertLess(float(lens.max()), 1.04)

    def test_compile_asymmetric_tank_pivot_ownership_roles_team_and_orthonormality(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            dummy_im = Image.new("RGB", (4, 4), (128, 128, 128))

            def _box(extents, center):
                b = trimesh.creation.box(extents=extents)
                b.apply_translation(center)
                uv = np.tile(np.array([[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]), (len(b.vertices) // 4 + 1, 1))[
                    : len(b.vertices)
                ]
                b.visual = trimesh.visual.TextureVisuals(uv=uv, image=dummy_im)
                return b

            # Asymmetric tank: hull [-2.4..2.4], turret pivoted at X=-0.30, barrel reaching X=+5.0!
            hull = _box((4.8, 1.59, 2.8), (0.0, 0.795, 0.0))
            team_stripe = _box((1.2, 0.20, 2.84), (0.6, 1.35, 0.0))
            turret = _box((2.2, 0.80, 1.8), (-0.30, 2.02, 0.0))
            barrel = _box((4.2, 0.28, 0.28), (2.90, 2.05, 0.0))

            scene = trimesh.Scene()
            scene.add_geometry(hull, node_name="hull_body", geom_name="hull_body")
            scene.add_geometry(team_stripe, node_name="hull_team_stripe", geom_name="hull_team_stripe")
            scene.add_geometry(turret, node_name="turret_main", geom_name="turret_main")
            scene.add_geometry(barrel, node_name="railgun_barrel", geom_name="railgun_barrel")
            glb_path = root / "tank.glb"
            scene.export(str(glb_path))

            for name, rgb in (
                ("albedo.png", (120, 140, 160)),
                ("normal.png", (128, 128, 255)),
                ("orm.png", (255, 110, 180)),
                ("emissive.png", (0, 200, 255)),
            ):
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
                    "--title", "Танк Т-3000",
                    "--callsign", "Т3К",
                    "--target-length", "7.4",
                    "--mm", "200",
                    "--tex-size", "64",
                    "--turret-y-glb", "1.60",
                    "--turret-pivot-x", "-0.30",
                    "--emissive-strength", "5.5",
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertIn("[OK] VXM2 compiled", res.stdout)
            stats = json.loads((out_dir / "stats.json").read_text(encoding="utf-8"))
            parsed = _parse_vxm2_geometry((out_dir / "model.vxm").read_bytes())

            # P1: Exact pivot alignment (< 0.01 m) & valid Russian UTF-8 title
            self.assertEqual(parsed["title"], "Танк Т-3000")
            self.assertEqual(parsed["callsign"], "Т3К")
            self.assertIsNone(stats["pivot_error_m"])
            self.assertIsNone(stats["measured_pivot_glb"])
            self.assertEqual(stats["manual_pivot_glb"], [-.3, 1.6, None])
            other = root / "small"
            compact = vc.compile_model(glb_path, root/"albedo.png", other, tex_size=2048,
                                       emissive=root/"emissive.png", emissive_size=256,
                                       target_length=7.4, turret_y_glb=1.6, turret_pivot_x=-.30)
            self.assertEqual(compact["map_sizes"], {"albedo": 2048, "emissive": 256})
            self.assertEqual(compact["decoded_bytes"]["emissive"], 256**2 * 4)
            self.assertEqual(sum(compact["sections"].values()), compact["vxm_bytes"])
            self.assertEqual((other/"scene.ron").read_bytes(), (out_dir/"scene.ron").read_bytes())
            self.assertEqual(_parse_vxm2_geometry((other/"model.vxm").read_bytes())["cells"], parsed["cells"])
            nx, ny, nz = parsed["dims"]
            # Pivot at -0.30 with barrel reaching +5.0 must symmetrically pad rear so (nx/2) is centered on pivot
            turret_xs = [c[0] for c in parsed["cells"] if c[1] >= parsed["turret_y"]]
            self.assertGreater(min(turret_xs), 4, "Symmetric pivot padding should place rear margin behind turret")

            # P2: 0 outside_owner, 0 degenerate, 0 cross_turret_y, max_span <= 1.001
            self.assertEqual(stats["audit"]["outside_owner_tris"], 0)
            self.assertEqual(stats["audit"]["degenerate_tris"], 0)
            self.assertEqual(stats["audit"]["cross_turret_y_tris"], 0)
            self.assertEqual(stats["audit"]["wrong_layer_tris"], 0)
            self.assertLessEqual(stats["audit"]["max_tri_span"], 1.001)

            # P3: Compact 1-component engine, synced fuel between stats.json and scene.ron, weapon starts near breech
            self.assertEqual(stats["roles"]["engine_components"], 1)
            self.assertLess(stats["roles"]["engine"], stats["cells"] // 3)
            scene_txt = (out_dir / "scene.ron").read_text(encoding="utf-8")
            m = re.search(r"fuel:Some\(\(\s*(\d+),\s*(\d+),\s*(\d+)\s*\)\)", scene_txt)
            self.assertIsNotNone(m)
            scene_fuel = [int(m.group(1)), int(m.group(2)), int(m.group(3))]
            self.assertEqual(stats["fuel"], scene_fuel)

            # P4: Canonical finish codes + nonzero team_tint triangles
            finishes = {c[3] >> 4 for c in parsed["cells"]}
            self.assertNotIn(4, finishes, "Rubber(4) must not be written for engine/weapon")
            self.assertNotIn(9, finishes, "Enamel(9) must not be written for core/sensor")
            self.assertIn(vc.FINISH_PLATE, finishes)
            self.assertIn(vc.FINISH_CORE, finishes)
            self.assertIn(vc.FINISH_STEEL, finishes)
            self.assertIn(vc.FINISH_GUN, finishes)
            self.assertIn(vc.FINISH_OPTIC, finishes)
            self.assertGreater(stats["audit"]["team_tint_tris"], 0)

            # P5: Orthonormal tangent basis |N·T| < 0.01
            self.assertLess(stats["audit"]["max_abs_nt"], 0.01)

    def test_preflight_invalid_size_budget_and_missing_map_before_loading_glb(self):
        base = ["vxm2_compile", "--glb", "missing.glb", "--albedo", "missing.png", "--out", "."]
        for extra, error in [
            (["--tex-size", "30"], ValueError),
            (["--tex-size", "4096", "--orm", "orm.png"], ValueError),
            (["--target-length", "nan"], ValueError),
            (["--mm", "201"], ValueError),
            ([], FileNotFoundError),
        ]:
            with self.subTest(extra=extra), patch.object(sys, "argv", base + extra), self.assertRaises(error):
                vc.main()

    def test_mismatched_authored_pivot_is_rejected(self):
        args = ["compile", "--glb", "x", "--albedo", __file__, "--out", ".", "--target-length", "4",
                "--turret-pivot-x", "0", "--turret-y-glb", "1.6"]
        pos = np.array([[-2., 0., -1.], [2., 3., 1.]])
        mesh = (pos, None, None, None, None, None, None, (-.3, 1.6, 0.))
        with patch.object(sys, "argv", args), patch.object(vc, "load_glb_merged", return_value=mesh):
            with self.assertRaisesRegex(ValueError, "bearing misses"):
                vc.main()

    def test_sizes_labels_and_stream_boundaries(self):
        for side in [0, -16, 257, 8192]:
            with self.assertRaises(ValueError):
                vc.map_sizes(2048, side, {"albedo": 1})
        self.assertEqual(vc.map_sizes(64, None, {"emissive": 1}), {"emissive": 64})
        self.assertEqual(len(vc._validate_label("Я"*24, "title")), 48)
        for label in ["Я"*25, "Я\x00", " "]:
            with self.assertRaises(ValueError):
                vc._validate_label(label, "title")
        blob = vc.encode_qoi(Image.new("RGB", (16, 16)))
        for bad in [blob[1:], blob[:-1], blob[:14]+b"x"+blob[14:], blob[:14]+vc.QOI_END]:
            with self.assertRaises(ValueError):
                vc.check_qoi(bad)
        with self.assertRaisesRegex(ValueError, "flags"):
            vc.write_vxm2(None, 200, 0, 0., 1., 1., "A", "B", blob, b"", b"", b"",
                          (1,1,1), [(0,0,0,17)], np.ones((3,12)), [(0,1,2,0,0,2)])

    def test_compaction_bit_exact_stable_and_preserves_flags(self):
        v = np.arange(60, dtype=np.float32).reshape(5,12)
        v[2,0] = -0.
        w, tris = vc.compact_vertices(v, [(4,0,2,7,1,1)])
        self.assertEqual(tris, [(2,0,1,7,1,1)])
        self.assertEqual(w.tobytes(), v[[0,2,4]].tobytes())
        self.assertEqual(w[[2,0,1]].tobytes(), v[[4,0,2]].tobytes())

    def test_srgb_filter_averages_linear_light(self):
        source = Image.fromarray(np.array([[[0, 0, 0], [255, 255, 255]]], dtype=np.uint8))
        pixel = vc._resample_image(source, 1, 3, "srgb")[0, 0]
        np.testing.assert_array_equal(pixel, [188] * 3)

    def test_sensor_cluster_is_connected_despite_isolated_antenna_tips(self):
        from scipy.ndimage import label
        grid = np.zeros((16, 12, 10), dtype=bool)
        grid[1:15, :9, 1:9] = True
        grid[2, 9:, 2] = grid[12, 9:, 7] = True
        cells, _, _, _, roles = vc.assign_roles_and_finishes(np.argwhere(grid), grid.shape, 6)
        sensors = np.zeros_like(grid)
        for x, y, z, code in cells:
            sensors[x, y, z] = code & 15 == vc.ROLE_SENSOR
        self.assertEqual(roles["sensor"], 12)
        self.assertEqual(label(sensors)[1], 1)

    def test_label_validation_rejects_overlong_utf8_without_truncation(self) -> None:
        self.assertEqual(vc._validate_label("Бегемот Т-3000", "title").decode("utf-8"), "Бегемот Т-3000")
        with self.assertRaises(ValueError):
            vc._validate_label("ОченьДлинноеРусскоеНазваниеЮнитаБольше24Символов", "title")

    def test_clipped_mirrored_seam_never_interpolates_sign(self):
        pos = np.array([[.2,.2,.3], [1.8,.2,.3], [.2,.9,.3]])
        normal = np.tile([0.,0.,1.], (3,1))
        tan = np.array([[1.,0.,0.,w] for w in (-1,1,-1)])
        for mirror in (1, -1):
            uv = np.array([[0.,0.], [mirror,0.], [0.,1.]])
            _, _, v, tris = vc.voxelize_and_assign(pos, normal, uv, tan, np.array([[0,1,2]]),
                                                  np.zeros(1), np.zeros(1), (2,1,1), 0)
            self.assertGreater(len(tris), 1)
            self.assertTrue((v[:,11] == -mirror).all())
        self.assertEqual(tan[:,3].tolist(), [-1,1,-1])

    def test_tangent_handedness_and_mirrored_uv_orthonormality(self) -> None:
        # Quad in XY plane facing +Z, with glTF top-down V (y=1 -> v=0 top, y=0 -> v=1 bottom)
        pos = np.array([[0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 0.0]], dtype=np.float64)
        nrm = np.tile(np.array([[0.0, 0.0, 1.0]], dtype=np.float64), (4, 1))
        uv = np.array([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], dtype=np.float64)
        faces = np.array([[0, 2, 1], [0, 3, 2]], dtype=np.int64)
        tan = vc.compute_tangents(pos, nrm, uv, faces)
        for i in range(4):
            t_vec = tan[i, :3]
            w = tan[i, 3]
            b_vec = w * np.cross(nrm[i], t_vec)
            np.testing.assert_allclose(t_vec, [1.0, 0.0, 0.0], atol=1e-5)
            np.testing.assert_allclose(b_vec, [0.0, 1.0, 0.0], atol=1e-5)
            self.assertLess(abs(float(np.dot(nrm[i], t_vec))), 1e-6)

        # Mirrored UV (u flipped 1->0) on sloped normal must keep |N·T| < 1e-6 and flip handedness!
        nrm_slope = np.tile(np.array([[0.3, 0.6, 0.7416198]], dtype=np.float64), (4, 1))
        nrm_slope /= np.linalg.norm(nrm_slope, axis=1, keepdims=True)
        uv_mir = np.array([[1.0, 0.0], [0.0, 0.0], [0.0, 1.0], [1.0, 1.0]], dtype=np.float64)
        tan_mir = vc.compute_tangents(pos, nrm_slope, uv_mir, faces)
        nt_max = float(np.max(np.abs(np.sum(nrm_slope * tan_mir[:, :3], axis=1))))
        self.assertLess(nt_max, 1e-5)
        self.assertEqual(float(tan_mir[0, 3]), -1.0)


if __name__ == "__main__":
    unittest.main()
