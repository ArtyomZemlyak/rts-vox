"""Portable survey fixtures without NumPy, rendering or a landscape sampler."""
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

if __package__:
    from . import asset_studio_survey as survey
else:
    import asset_studio_survey as survey


def digest(data):
    return sha256(data).hexdigest()


class PortableSurvey(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        builder = patch.object(survey, "ROOT", self.root / "builder")
        builder.start()
        self.addCleanup(builder.stop)
        self.stage = self.root / "build area"
        self.folder = self.stage / "surface"
        self.folder.mkdir(parents=True)
        self.scene = self.stage / "scene.ron"
        self.scene.write_bytes(b"(roster: [], ground_level: 19)")
        self.mask = self.stage / "paint" / "grass.png"
        self.mask.parent.mkdir()
        self.mask.write_bytes(b"exact bytes of a checked mask")
        self.binary = self.folder / "survey.bin"
        self.binary.write_bytes(survey.HEADER.pack(
            b"RTSVGS10", 128, 128, 16, 24, 0, 0, 51, 0, *([.25]*8)) + bytes(24*8*8*4))
        self.sources = {
            self.scene.as_posix(): digest(self.scene.read_bytes()),
            self.mask.as_posix(): digest(self.mask.read_bytes()),
            "data/range-editor.ron": digest(b"unrelated"),
            "scripts/world_build.py": digest(b"builder"),
        }
        self.manifest = self.folder / "manifest.json"
        self.build = self.folder / "build.json"
        self.meta = dict(inputs=self.sources, scene="scene.ron", format="RTSVGS10",
                         size_dm=[128, 128], step_dm=16, ground_key="0000000000000033",
                         layer_layout=[["a", "b", "c", "d"]]*24, editable=["grass"],
                         sha256=digest(self.binary.read_bytes()))
        self.record = dict(inputs=dict(schema="world-build/1", physical="physical",
                                       paint={"grass": digest(self.mask.read_bytes())}, recipe="test"),
                           sources=self.sources, outputs={"survey.bin": self.meta["sha256"]})
        self.save()

    def save(self):
        self.manifest.write_text(json.dumps(self.meta), encoding="utf-8")
        self.record["outputs"]["manifest.json"] = digest(self.manifest.read_bytes())
        self.build.write_text(json.dumps(self.record), encoding="utf-8")

    def seal(self):
        survey.seal_source(self.folder, self.scene)
        self.meta = json.loads(self.manifest.read_bytes())
        self.record = json.loads(self.build.read_bytes())

    def move(self):
        target = self.root / "Другая машина" / "Published map"
        target.parent.mkdir()
        self.stage.rename(target)
        return target / "surface", target / "scene.ron"

    def test_relocation_and_repeat_seal_preserve_payload_and_external_provenance(self):
        payload = self.binary.read_bytes()
        self.seal()
        self.assertNotIn(str(self.stage.as_posix()), json.dumps(self.record))
        self.assertIn("@package/paint/grass.png", self.meta["inputs"])
        self.assertEqual(self.meta["inputs"]["scripts/world_build.py"], digest(b"builder"))
        self.assertEqual(self.record["sources"], self.meta["inputs"])
        self.assertEqual(self.meta["source_binding"], self.record["source_binding"])
        before = self.build.read_bytes(), self.manifest.read_bytes()
        folder, scene = self.move()
        with patch.object(survey, "ROOT", self.root / "new repository"):
            result = survey.check(scene, folder)
            self.assertEqual(result["survey_sha256"], digest(payload))
            self.assertEqual(result["paint"], ["grass"])
            self.assertEqual(survey.read_build(folder)[0], self.meta)
            survey.seal_source(folder, scene)
        self.assertEqual(before, ((folder / "build.json").read_bytes(), (folder / "manifest.json").read_bytes()))
        self.assertEqual((folder / "survey.bin").read_bytes(), payload)

    def test_original_relative_keys_and_unpainted_scene(self):
        relative = {p.relative_to(self.root).as_posix(): v for k, v in self.sources.items()
                    if (p := Path(k)).is_absolute() and p.suffix == ".ron"}
        self.meta["inputs"] = self.record["sources"] = relative
        self.record["inputs"]["paint"] = {}
        self.mask.unlink()
        self.save()
        with patch.object(survey, "ROOT", self.root):
            self.seal()
        folder, scene = self.move()
        self.assertEqual(survey.check(scene, folder)["paint"], [])

    def test_unsealed_copy_requires_original_path_even_if_hash_matches(self):
        survey.check(self.scene, self.folder)
        folder, scene = self.move()
        with self.assertRaisesRegex(ValueError, "survey source"):
            survey.read_build(folder, scene)
        with self.assertRaisesRegex(ValueError, "survey source"):
            survey.seal_source(folder, scene)

    def test_sibling_relationship_mandatory_even_with_same_name_and_digest(self):
        self.seal()
        outside = self.root / self.scene.name
        outside.write_bytes(self.scene.read_bytes())
        with self.assertRaisesRegex(ValueError, "survey source"):
            survey.read_build(self.folder, outside)
        self.scene.write_bytes(b"altered in place")
        with self.assertRaisesRegex(ValueError, "survey source"):
            survey.read_build(self.folder)
        with self.assertRaisesRegex(ValueError, "survey source"):
            survey.check(self.scene, self.folder)

    def test_changed_pack_or_mask_cannot_be_blessed(self):
        original = self.binary.read_bytes()
        self.binary.write_bytes(original[:-1]+b"!")
        with self.assertRaisesRegex(ValueError, "checksum"):
            self.seal()
        self.binary.write_bytes(original)
        self.seal()
        self.mask.write_bytes(b"replacement")
        with self.assertRaisesRegex(ValueError, "paint"):
            survey.read_build(self.folder)
        with self.assertRaisesRegex(ValueError, "paint"):
            self.seal()

    def test_no_ambiguous_duplicate_or_unmarked_sources(self):
        self.seal()
        self.meta["inputs"]["staging/scene.ron"] = digest(self.scene.read_bytes())
        self.record["sources"] = self.meta["inputs"]
        self.save()
        with self.assertRaisesRegex(ValueError, "portable survey source"):
            survey.read_build(self.folder)
        del self.meta["inputs"]["staging/scene.ron"]
        del self.record["source_binding"]
        self.save()
        with self.assertRaisesRegex(ValueError, "portable survey source"):
            survey.read_build(self.folder, self.scene)
        del self.meta["source_binding"]
        self.save()
        with self.assertRaisesRegex(ValueError, "portable survey source"):
            survey.read_build(self.folder)
        self.build.write_bytes(b'{"sources":{},'+self.build.read_bytes()[1:])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            survey.read_build(self.folder)

    def test_metadata_never_selects_an_external_path(self):
        self.seal()
        for name in ("../scene.ron", r"..\scene.ron", "C:/x/scene.ron", "scene.ron:extra.ron"):
            with self.subTest(name=name):
                self.meta["scene"] = name
                self.save()
                with self.assertRaisesRegex(ValueError, "source name"):
                    survey.read_build(self.folder)
        self.meta["scene"] = "scene.ron"
        self.record["inputs"]["paint"] = {"../../elsewhere": digest(b"")}
        self.save()
        with self.assertRaisesRegex(ValueError, "paint channel"):
            survey.read_build(self.folder)

    def test_partial_metadata_publish_fails_closed(self):
        old = self.build.read_bytes()
        self.seal()
        self.build.write_bytes(old)
        with self.assertRaisesRegex(ValueError, "inconsistent"):
            survey.read_build(self.folder, self.scene)


if __name__ == "__main__":
    unittest.main()
