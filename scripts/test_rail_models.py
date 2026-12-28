"""Lightweight checks on the embedded VXF and its Studio source, no game needed."""

from collections import Counter
import json
import struct
import unittest
from types import SimpleNamespace

from meridian import CORE, DISPLAY, ENERGY, PLATE
from rail_models import PACKAGE, digest, rail


class RailModels(unittest.TestCase):
    def test_registered_source_and_equipment_match(self):
        reports = json.loads((PACKAGE / "report.json").read_bytes())
        self.assertEqual(set(reports), set(rail.BUILD))
        for kind, report in reports.items():
            with self.subTest(kind=kind):
                glb, vxf = (PACKAGE / f"{kind}.{suffix}" for suffix in ("glb", "vxf"))
                self.assertEqual(digest(glb), report["glb_sha256"])
                self.assertEqual(digest(vxf), report["vxf_sha256"])
                self.assertEqual(report["designed"], report["solids"])
                self.assertEqual(report["out_of_bounds"], 0)
                self.assertLessEqual(report["max_cell_offset_sq"], 5)
                [frame] = json.loads((PACKAGE / f"{kind}.rig.json").read_bytes())["frames"]
                with vxf.open("rb") as stream:
                    magic, n, tag, x, y, z, mm, size = struct.unpack("<4s5BHI", stream.read(15))
                self.assertEqual((magic, n, tag), (b"VXF1", 1, 254))
                self.assertEqual([x, y, z], frame["size"])
                self.assertEqual(mm, frame["mm"])
                self.assertEqual(size + 15, vxf.stat().st_size)

                with glb.open("rb") as stream:
                    magic, version, length, meta, _ = struct.unpack("<4sIIII", stream.read(20))
                    doc = json.loads(stream.read(meta))
                self.assertEqual((magic, version, length), (b"glTF", 2, glb.stat().st_size))
                registration = doc["asset"]["extras"]["registration"]
                self.assertEqual(registration["kind"], kind)
                self.assertEqual(registration["frames"]["Hull"], doc["nodes"][0]["matrix"])
                count = Counter()
                for part in doc["meshes"][0]["primitives"]:
                    material = doc["materials"][part["material"]]
                    finish = material["extras"]["finish"]
                    self.assertEqual(any(material["emissiveFactor"]), finish in (CORE, DISPLAY, ENERGY))
                    if part["extras"]["role"] == 1:
                        count[str(finish)] += len(part["extras"]["ends"])
                self.assertEqual(count, report["solids_by_finish"])
                self.assertGreater(count[str(PLATE)], 0)

    def test_ore_space_and_rail_contacts_stay_open(self):
        for kind in rail.BUILD:
            model = rail.sculpt(kind, SimpleNamespace(mm=100, segment=None))
            for parts in model.parts.values():
                for solid in parts:
                    coords = list(zip(*(p for face, _ in solid for p in face)))
                    self.assertGreater(min(coords[1]), 0, "shell below wheel contact")
                    if kind == "RailWagon":
                        outside = any(max(axis) <= lo or min(axis) >= hi
                                      for axis, (lo, hi) in zip(coords, [(14, 106), (16, 30), (7, 29)]))
                        self.assertTrue(outside, "hopper hardware intrudes into the ore fill")


if __name__ == "__main__":
    unittest.main()
