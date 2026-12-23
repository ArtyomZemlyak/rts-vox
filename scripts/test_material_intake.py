"""Analytic slopes, precision, file identity and layer isolation."""
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import numpy as np
from PIL import Image

if __package__:
    from . import material_intake as mi, material_lab as lab
else:
    import material_intake as mi
    import material_lab as lab


def analytic():
    y, x = np.indices((128,128), dtype="f")*np.pi/16
    height = .5+.2*np.sin(x)+.15*np.cos(y)
    normals = mi.codec.unit(np.stack([-.4*np.cos(x), -.3*np.sin(y), np.ones_like(y)], -1))
    return height, normals*.5+.5


class Intake(unittest.TestCase):
    def test_uploaded_material_statistics_preserve_orientation_and_channels(self):
        height, gl = analytic()
        base = np.full((128, 128, 4), 170, dtype=np.uint8)
        base[..., 3] = np.rint(height*255)
        xy = np.rint(gl[..., :2]*255).astype(np.uint8)
        props = base[..., :3].copy()
        props[..., 1] = 220
        stats = lab.measure((base, xy, props))
        self.assertGreater(min(stats["normal_height_xy"]), .99)
        self.assertGreater(stats["tilt_degrees"][1], 10)
        self.assertAlmostEqual(stats["mean_y"], ((170/255+.055)/1.055)**2.4, places=5)
        self.assertAlmostEqual(stats["ao"][0], 220/255, places=5)
        self.assertAlmostEqual(stats["roughness"][2], 170/255, places=5)
        xy[..., 1] = 255-xy[..., 1]
        self.assertLess(lab.measure((base, xy, props))["normal_height_xy"][1], -.99)

    def test_registered_source_and_matching_export_required_for_grain(self):
        import json
        with TemporaryDirectory() as work:
            folder = Path(work)/"maps"
            folder.mkdir()
            entries = {"height": {"sha256": "a"}}
            with self.assertRaisesRegex(ValueError, "registered original"):
                mi.registered_guide(folder, entries, None)
            meta = {"image_sha256": "src"}
            with self.assertRaisesRegex(ValueError, "job result"):
                mi.registered_guide(folder, entries, meta)
            for original, channel in [("wrong", "a"), ("src", "edited")]:
                (folder.parent/"result.json").write_text(json.dumps(
                    dict(input_sha256=original, maps={"height":{"sha256":channel}})))
                with self.assertRaisesRegex(ValueError, "do not match"):
                    mi.registered_guide(folder, entries, meta)

    def test_detail_keeps_registered_slopes_normals_and_physical_channels(self):
        h, gl = analytic()
        rgb = np.repeat(h[..., None], 3, axis=2)
        ao = .7 + .25*h
        rough = .9-.3*h
        original = (rgb, gl, h, rough, ao)
        _, x = np.indices(h.shape, dtype="f")
        sharp = gl.copy()
        sharp[..., 0] += .035*np.sin(x*np.pi/2)
        sharp = .5+.5*mi.codec.unit(sharp*2-1)
        out, data = mi.blend_detail(original, (rgb, sharp, h, rough, ao), 4.)
        self.assertGreater(data["grain_corr"], .99)
        self.assertGreater(data["slope_corr"], .9)
        self.assertGreater(np.abs(out[1]-gl).mean(), .002)
        np.testing.assert_allclose(np.linalg.norm(2*out[1]-1, axis=2), 1., atol=1e-6)
        np.testing.assert_array_equal(out[3], rough)
        np.testing.assert_array_equal(out[4], ao)
        with self.assertRaisesRegex(ValueError, "Unregistered"):
            mi.blend_detail(original, (1-rgb, sharp, h, rough, ao), 4.)

    def test_find_both_conventions(self):
        height, gl = analytic()
        for name in ("opengl", "directx"):
            n = gl.copy()
            if name == "directx":
                n[..., 1] = 1.-n[..., 1]
            axes = mi.agreement(n, height)
            self.assertGreater(axes["x"], .99)
            self.assertGreater(abs(axes["y"]), .99)
            self.assertEqual(mi.choose(axes, "auto"), name)
            self.assertEqual(mi.choose(axes, name), name)
            with self.assertRaisesRegex(ValueError, "conflicts"):
                mi.choose(axes, "directx" if name == "opengl" else "opengl")
            with self.assertRaisesRegex(ValueError, "polarity"):
                mi.choose(mi.agreement(n, 1.-height), "auto")

    def test_uncertain_or_broken(self):
        h, n = analytic()
        with self.assertRaisesRegex(ValueError, "Weak"):
            mi.choose(mi.agreement(n, np.ones_like(h)), "auto")
        for bad in (n*0, n*.01+.495, 1.-n):
            with self.assertRaisesRegex(ValueError, "Invalid"):
                mi.agreement(bad, h)

    def test_scalar_precision_and_unsupported_channels(self):
        a = np.arange(64**2, dtype="uint16").reshape(64,64)+150
        def encode(values):
            raw = BytesIO()
            Image.fromarray(values).save(raw, format="PNG")
            return raw.getvalue()
        recovered, bits = mi.plane(encode(a), "height")
        self.assertEqual(bits, 16)
        np.testing.assert_array_equal(np.rint(recovered*65535).astype("uint16"), a)
        with self.assertRaisesRegex(ValueError, "RGB"):
            mi.plane(encode(a), "normal")
        rgb = np.zeros((64,64,3), dtype="u1")
        rgb[..., 0] = 33
        with self.assertRaisesRegex(ValueError, "grayscale"):
            mi.plane(encode(rgb), "roughness")
        with self.assertRaisesRegex(ValueError, "Unsupported"):
            mi.plane(encode(np.zeros((64,64,4), dtype="u1")), "basecolor")

    def test_reject_incomplete_multiple_and_misaligned_runs(self):
        with TemporaryDirectory() as t:
            root = Path(t)
            with self.assertRaises(ValueError):
                mi.sources(root)
            for k in mi.MAPS:
                size = 80 if k == "roughness" else 64
                Image.new("RGB" if k in mi.MAPS[:2] else "L", (size, size)).save(
                    root/f"tatami_{k}_00001_.png")
            with self.assertRaisesRegex(ValueError, "dimensions"):
                mi.read(root)
            (root/"basecolor.png").touch()
            with self.assertRaisesRegex(ValueError, "Expected one"):
                mi.sources(root)

    def test_no_accidental_material_install(self):
        with TemporaryDirectory() as t:
            source = Path(t)
            for target, width in [(source,4), (mi.earth.DEST,4),
                                  (mi.earth.SOURCES,4), (source/"x",6),
                                  (source/"x",float("nan"))]:
                with self.assertRaises(ValueError):
                    mi.build(source, target, layer="ochre-soil", width_m=width, source="fixture")

    def test_only_one_layer_changes_in_every_mip(self):
        for fmt in (141, 145, 146):
            slabs = [bytes([3])*max(4,8>>i)**2 for i in range(4)]
            base = mi.codec.ktx((fmt, 8, 3), [x*3 for x in slabs])
            repl = [bytes([12])*len(x) for x in slabs]
            result = mi.replace(base, repl, 1, fmt, 8, 3)
            self.assertEqual(mi.levels(result, fmt, 8, 3),
                             [a+b+a for a,b in zip(slabs, repl)])
            for broken in (base+b"!",base[:91],base[:-1]+bytes([base[-1]^1])):
                with self.assertRaises(ValueError):
                    mi.levels(broken,fmt,8,3)
            with self.assertRaises(ValueError):
                mi.replace(base,repl[:-1],1,fmt,8,3)


if __name__ == "__main__":
    unittest.main()
