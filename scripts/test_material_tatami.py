"""Fixture-only Tatami recipe checks, independent of Torch and GPU."""

from collections import Counter
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from PIL import Image

if __package__:
    from . import material_tatami as t
else:
    import material_tatami as t


class Jobs(unittest.TestCase):
    def test_allocator_limit_is_separate_from_offload(self):
        gib = 2**30
        self.assertEqual(t.gpu_budget(31*gib,32*gib,7,17),17*gib)
        self.assertEqual(t.gpu_budget(11*gib,32*gib,7,17),4*gib)
        with self.assertRaises(MemoryError):
            t.gpu_budget(7*gib,32*gib,7,17)
        for args in [(31*gib,32*gib,0,0), (1,1,-1,1), (32*gib,31*gib,1,1),
                     (31*gib,32*gib,7,float("nan"))]:
            with self.assertRaises(ValueError):
                t.gpu_budget(*args)

    def test_graph(self):
        nodes = t.graph("source.jpg", 1024, 1024)
        counts = Counter(n["class_type"] for n in nodes.values())
        self.assertEqual(len(nodes), 47)
        self.assertEqual(counts["ImageScale"], 0)
        self.assertEqual(counts["VAEEncode"], 3)
        self.assertEqual(counts["MarigoldV2PostProcess"], 3)
        self.assertEqual(counts["SaveImageAdvanced"], 5)
        files = set()
        links = 0
        for key, n in nodes.items():
            for field, value in n["inputs"].items():
                if isinstance(value, list):
                    self.assertEqual(value[1], 0)
                    self.assertLess(int(value[0]), int(key))
                    self.assertIn(value[0], nodes)
                    links += 1
                elif field.endswith("_name") and value.endswith(".safetensors"):
                    files.add(value)
        self.assertEqual(links, 69)
        locked = t.manifest()["files"]
        self.assertEqual(files, {Path(k).name for k in locked})
        self.assertEqual(sum(f["size"] for f in locked.values()), 29_786_859_674)

    def test_bake_paths(self):
        nodes = t.graph("source.png", 1254, 1024)
        kinds = lambda name: [n["inputs"] for n in nodes.values() if n["class_type"] == name]
        select = lambda link: nodes[link[0]]["inputs"]
        scale, = kinds("ImageScale")
        self.assertEqual((scale["height"], scale["width"], scale["crop"]), (1024, 1024, "disabled"))
        seen = set()
        for save in kinds("SaveImageAdvanced"):
            key = save["filename_prefix"].removeprefix("tatami_")
            cond, codec, post = t.CHANNELS[key]
            self.assertEqual(save["format.bit_depth"], "16-bit" if key == "height" else "8-bit")
            self.assertEqual(save["format.channels"], "auto" if key in ("basecolor", "normal")
                             else "grayscale (1 channel)")
            decoded = select(save["images"])
            if post:
                self.assertEqual(decoded["prediction"], post)
                decoded = select(decoded["image"])
            sampler = select(decoded["samples"])
            guider = select(sampler["guider"])
            self.assertEqual(select(guider["model"])["lora_name"], f"comfy_tatami_{key}.safetensors")
            self.assertEqual(select(guider["conditioning"])["conditioning_name"],
                             f"marigold_v2_{cond}_conditioning.safetensors")
            self.assertEqual(select(select(decoded["vae"])["vae"])["vae_name"],
                             f"marigold_v2_{codec}_vae.safetensors")
            self.assertEqual(select(sampler["latent_image"])["vae"], decoded["vae"])
            seen.add(key)
        self.assertEqual(seen, set(t.CHANNELS))

    def test_plan_is_reproducible_and_never_replaces(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            src = root/"test.png"
            Image.new("RGB", (77, 77), (89, 113, 15)).save(src)
            job, prompt = t.prepare(src, root/"job", 1024)
            self.assertEqual(t.prepare(src, root/"repeat", 1024), (job, prompt))
            self.assertEqual(job["input_sha256"], t.digest(src))
            self.assertEqual(job["graph_sha256"], t.digest(root/"job/api.json"))
            self.assertEqual(json.loads((root/"job/api.json").read_bytes()), prompt)
            self.assertEqual((root/"job/input/source.png").read_bytes(), src.read_bytes())
            with self.assertRaises(FileExistsError):
                t.prepare(src, root/"job", 512)
            Image.new("RGBA", (66, 66)).save(src)
            with self.assertRaises(ValueError):
                t.prepare(src, root/"alpha", 512)
            self.assertFalse((root/"alpha").exists())

    def test_reject_modified_weights(self):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            f = folder/"w.bin"
            f.write_bytes(b"fixture")
            expected = {f.name: dict(size=7, sha256=t.digest(f))}
            t.validate_models(folder, expected)
            f.write_bytes(b"fixturE")
            with self.assertRaises(ValueError):
                t.validate_models(folder, expected)

    def test_height_bit_depth_is_checked(self):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            for key in t.CHANNELS:
                mode = "RGB" if key in ("basecolor", "normal") else "L"
                Image.new(mode, (128, 128)).save(folder/f"tatami_{key}_00001_.png")
            with self.assertRaisesRegex(ValueError, "height"):
                t.inspect_maps(folder, 128)
            Image.new("I;16", (128, 128)).save(folder/"tatami_height_00001_.png")
            self.assertEqual(len(t.inspect_maps(folder, 128)), 5)


if __name__ == "__main__":
    unittest.main()
