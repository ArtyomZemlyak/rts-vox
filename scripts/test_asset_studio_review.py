"""Small CPU fixtures for the physical reference and packed map readbacks."""

from hashlib import sha256
import json
from pathlib import Path
import struct
import tempfile
import unittest

if __package__:
    from . import asset_studio_model as models, asset_studio_survey as surveys
else:
    import asset_studio_model as models
    import asset_studio_survey as surveys


def write_json(path, obj):
    path.write_text(json.dumps(obj), encoding="utf-8")


def surface(tag=254, mm=100, cell=(1, 0, 0), portion=0):
    # A tetrahedron clipped to a single owner on a 2 x 2 x 1 grid.
    x, y, z = (n + 4 for n in cell)
    data = struct.pack("<4s3BBHHIBI", b"VXA1", 10, 10, 9, 1, 64, 1, x + 10*y + 100*z, 17, 1)
    data += struct.pack("<BH", 1, 4)
    for dx, dy, dz in ((0, 0, 0), (1, 0, 0), (0, 1, 0), (0, 0, 1)):
        data += struct.pack("<3H", (x+dx)*256, (y+dy)*256, (z+dz)*256)
    data += struct.pack("<H", 4)
    for face in ((0, 2, 1), (0, 1, 3), (0, 3, 2), (1, 2, 3)):
        data += struct.pack("<B3H", 3, *face)
    data += struct.pack("<HHH", 1, portion, 0) + b"\x01S\x01S"
    return struct.pack("<B3BHI", tag, 2, 2, 1, mm, len(data)) + data


class ModelReview(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.body = self.root / "Rig.json"
        self.parts = [dict(size=[2, 2, 1], mm=100, split=1, parent=0),
                      dict(size=[2, 2, 1], mm=200, split=0, parent=0)]
        write_json(self.body, self.parts)
        self.cells = bytes((0, 1, 1, 1, 3, 0, 0, 0))
        self.body.with_suffix(".bin").write_bytes(self.cells)
        self.points = self.root / "mounts.json"
        self.mounts = dict(nose=dict(segment=254, at_mm=[200, 50, 50]),
                           arm=dict(segment=0, at_mm=[200, 200, 200]))
        write_json(self.points, self.mounts)
        self.reference = self.root / "reference.json"
        self.vxf = self.root / "outer.vxf"

    def test_surface_lods_and_mounts_use_their_own_frame_pitch(self):
        self.vxf.write_bytes(b"VXF1\x02" + surface() + surface(0, 200, (0, 0, 0)))
        rig, packs = models.check(self.body, mounts=self.points, vxf=[self.vxf, self.vxf],
                                  save_reference=self.reference)
        self.assertEqual(len(packs), 2)
        self.assertEqual(packs[0]["layers"][1]["triangles"], 4)
        self.assertEqual(packs[0]["layers"][1]["solids_by_finish"], {1: 1})
        self.assertEqual(packs[0]["vxf_sha256"], sha256(self.vxf.read_bytes()).hexdigest())
        self.assertEqual(rig["mounts"]["nose"]["owner"], [1, 0, 0])
        self.assertEqual(rig["mounts"]["arm"]["owner"], [0, 0, 0])
        self.body.with_suffix(".bin").write_bytes(bytes((0, 9)) + self.cells[2:])
        models.check(self.body, mounts=self.points, reference=self.reference)
        with self.assertRaises(FileExistsError):
            models.check(self.body, save_reference=self.reference)
        self.mounts["nose"]["at_mm"][0] -= 1
        write_json(self.points, self.mounts)
        with self.assertRaisesRegex(ValueError, r"mounts.nose.at_mm\[0\]"):
            models.check(self.body, mounts=self.points, reference=self.reference)

    def test_reference_detects_shape_pitch_or_role_changes(self):
        self.body.with_suffix(".roles").write_bytes(self.cells)
        models.check(self.body, save_reference=self.reference)
        self.body.with_suffix(".roles").write_bytes(self.cells[::-1])
        with self.assertRaisesRegex(ValueError, "roles_sha256"):
            models.check(self.body, reference=self.reference)
        self.body.with_suffix(".bin").write_bytes(b"\x01" + self.cells[1:])
        with self.assertRaisesRegex(ValueError, "occupancy"):
            models.check(self.body, reference=self.reference)
        self.parts[0]["mm"] = 200
        write_json(self.body, self.parts)
        with self.assertRaisesRegex(ValueError, r"frames\[0\].mm"):
            models.check(self.body, reference=self.reference)

    def test_foundry_v3_compares_materials_and_both_geometry_streams(self):
        frame = dict(size=[2, 2, 2], cells="52" + "00"*7, owners="00", names=["main"],
                     pins=[], retention=[], drive=[], release=True, barrels=[], attach=None)
        write_json(self.body, dict(kind="Rig", mm=200, core=[0, 0, 0, 1], split=0, fuel=None,
                                   wheel_radius=0, rear_trailer=False, frames=[frame], legs=[]))
        # Texture payloads are opaque to the existing ownership reader.
        raw = struct.pack("<4sBBHBBfff", b"VXM2", 3, 1, 200, 0, 1, 1., 1., 1.)
        raw += b"\x01A\x01B" + struct.pack("<I1s", 1, b"x") * 5
        raw += struct.pack("<3BHIBI", 2, 2, 2, 1, 0, 0x52, 3)
        vertices = b"".join(struct.pack("<3f36x", *v)
                            for v in [(0, 0, 0), (1, 0, 0), (0, 1, 0)])
        raw += vertices + struct.pack("<IIIIHBB", 1, 0, 1, 2, 0, 0, 1)
        raw += struct.pack("<II", 3, 1) + vertices + struct.pack("<IIIBB", 0, 1, 2, 0, 1)
        shell = self.root / "model.vxm"
        shell.write_bytes(raw)
        _, packs = models.check(self.body, vxm=shell)
        self.assertEqual(packs[0]["intact_tris"], 1)
        shell.write_bytes(raw[:-1] + b"\0")
        with self.assertRaisesRegex(ValueError, "material groups"):
            models.check(self.body, vxm=shell)
        shell.write_bytes(raw.replace(b"\x52", b"\x62"))
        with self.assertRaisesRegex(ValueError, "physical mismatch"):
            models.check(self.body, vxm=shell)

    def test_wrong_side_of_joint_and_invalid_owner(self):
        for point in (dict(segment=254, at_mm=[150, 101, 50]),
                      dict(segment=255, at_mm=[100, 100, 50], owner=[1, 0, 0]),
                      dict(segment=0, at_mm=[201, 199, 100])):
            write_json(self.points, dict(bearing=point))
            with self.assertRaisesRegex(ValueError, "bearing"):
                models.check(self.body, mounts=self.points)

    def test_corrupt_layer_or_wrong_owner_never_creates_reference(self):
        for blob in (surface(cell=(0, 0, 0)), surface(255), surface(0, 200),
                     surface(mm=200), surface(portion=1), surface()[:-1], surface()+b"x"):
            self.vxf.write_bytes(b"VXF1\x01" + blob)
            with self.assertRaises(ValueError):
                models.check(self.body, vxf=[self.vxf], save_reference=self.reference)
            self.assertFalse(self.reference.exists())


class SurveyReview(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.scene = self.root / "map.ron"
        self.scene.write_bytes(b"()")
        self.base = self.build("base")

    def build(self, name, changed=(), physical="same", pitch=16, sun=0.42, count=23):
        folder = self.root / name
        folder.mkdir()
        tag = {23:b"RTSVGS09",24:b"RTSVGS10"}[count]
        pack = struct.pack("<8s6I2Q8f", tag, 128, 128, pitch, count,
                           0, 0, 42, 0, sun, *([0.] * 7))
        body = bytearray(8 * 8 * 4 * count)
        layout = [[f"field_{i}_{c}" for c in range(4)] for i in range(count)]
        layout[2] = ["grass", "bedrock", "moisture", "sky"]
        layout[22] = ["woodland", "seep", "shingle", "sage"]
        if count == 24:
            layout[23] = ["scarp", "fresh_break", "block_fan", "silt_fan"]
        for layer, channel in changed:
            body[(layer + 1) * 256 - 4 + channel] = 77
        pack += body
        (folder / "survey.bin").write_bytes(pack)
        source = self.scene.resolve()
        key = source.relative_to(surveys.ROOT) if source.is_relative_to(surveys.ROOT) else source
        sources = {key.as_posix(): sha256(source.read_bytes()).hexdigest()}
        manifest = folder / "manifest.json"
        write_json(manifest, dict(format=tag.decode("ascii"), inputs=sources, scene=self.scene.name,
                                 ground_key="000000000000002a", layer_layout=layout,
                                 size_dm=[128, 128], step_dm=16, editable=["grass", "bedrock"],
                                 sha256=sha256(pack).hexdigest()))
        write_json(folder / "build.json", dict(
            inputs=dict(schema="world-build/1", physical=physical, recipe="fixture", paint={}),
            sources=sources, outputs={"manifest.json": sha256(manifest.read_bytes()).hexdigest(),
                                      "survey.bin": sha256(pack).hexdigest()}))
        return folder

    def test_scree_is_included_in_the_same_channel_diff(self):
        old = self.build("original", count=24)
        new = self.build("scree", [(23,3)], count=24)
        diff = surveys.check(self.scene,new,compare=old)
        self.assertEqual(diff["changed_channels"],["silt_fan"])
        with self.assertRaisesRegex(ValueError,"silt_fan"):
            surveys.check(self.scene,new,compare=old,only=["grass"])

    def test_paint_compares_actual_channel_bytes_including_the_last_pixel(self):
        changed = self.build("edited", [(2, 1)])
        report = surveys.check(self.scene, changed, compare=self.base, only=["bedrock"])
        self.assertEqual(report["changed_channels"], ["bedrock"])
        self.assertFalse(report["physical_changed"])
        with self.assertRaisesRegex(ValueError, "no survey samples"):
            surveys.check(self.scene, changed, compare=changed, only=["bedrock"])
        extra = self.build("spill", [(2, 1), (22, 3)])
        with self.assertRaisesRegex(ValueError, "sage"):
            surveys.check(self.scene, extra, compare=self.base, only=["bedrock"])

    def test_paint_locks_sun_and_physical_digest(self):
        for change in (dict(physical="different"), dict(sun=.1)):
            edited = self.build(next(iter(change)), [(2, 0)], **change)
            with self.assertRaisesRegex(ValueError, "physical map, sun or apron"):
                surveys.check(self.scene, edited, compare=self.base, only=["grass"])

    def test_map_kit_checksum_and_header_mismatches(self):
        (self.base / "scene.ron").write_bytes(b"(other)")
        with self.assertRaisesRegex(ValueError, "same RON"):
            surveys.check(self.scene, self.base, kit=self.base)
        with self.assertRaisesRegex(ValueError, "header"):
            surveys.check(self.scene, self.build("pitch", pitch=8))
        data = self.base / "survey.bin"
        data.write_bytes(data.read_bytes()[:-1]+b"x")
        with self.assertRaisesRegex(ValueError, "checksum"):
            surveys.check(self.scene, self.base)
        self.scene.write_bytes(b"(edited)")
        with self.assertRaisesRegex(ValueError, "survey source"):
            surveys.check(self.scene, self.base)


if __name__ == "__main__":
    unittest.main()
