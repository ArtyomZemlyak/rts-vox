"""Camera and provenance checks for the portable viewer, no renderer needed."""
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from . import world_gallery as gallery
else:
    import world_gallery as gallery


class GalleryTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.pair = self.root/"left", self.root/"right"
        self.out = self.root/"view"
        self.pose = [5, 25, 45, 70, 5, 115, 0, 40]
        for i, folder in enumerate(self.pair):
            folder.mkdir()
            # png_size verifies the signature and the IHDR dimensions.
            img = folder/"front.png"
            img.write_bytes(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"+struct.pack(">II", 192, 108)+bytes([i]))
            row = dict(camera=self.pose, scene_sha256="1"*64, exe_sha256=str(i)*64,
                       survey_sha256="3"*64, look="golden", zone=1, dimensions="192,108",
                       aa="spatial", image_sha256=gallery.viewer.fingerprint(img))
            (folder/"front.view.json").write_text(json.dumps(row))

    def change(self, **fields):
        path = self.pair[1]/"front.view.json"
        path.write_text(json.dumps(dict(json.loads(path.read_bytes()), **fields)))

    @staticmethod
    def thumbnails(_, paths):
        for file in paths:
            file.with_suffix(".preview.jpg").write_bytes(b"jpeg:"+file.read_bytes()[-1:])

    def test_gallery_contains_only_its_own_images_and_both_build_stamps(self):
        self.change(survey_sha256="5"*64)
        for folder in self.pair:
            (folder/"front.preview.jpg").write_bytes(b"stale")
        with patch.object(gallery, "thumbnails", self.thumbnails):
            gallery.build([self.pair], self.out)
        manifest = json.loads((self.out/"manifest.json").read_bytes())
        a, b = [manifest["frames"][0][k] for k in ("before", "after")]
        self.assertNotEqual(a["exe"], b["exe"])
        self.assertNotEqual(a["survey"], b["survey"])
        self.assertNotEqual(a["image"], b["image"])
        self.assertFalse(list(self.out.glob("*.png")))
        page = (self.out/"index.html").read_text(encoding="utf-8")
        self.assertIn('"previewOnly": true', page)
        self.assertNotIn(str(self.root), page)
        for record in (a, b):
            self.assertEqual(record["image"], record["preview"])
            self.assertIn(record["image"], page)
            file = self.out/record["image"]
            self.assertTrue(file.read_bytes().startswith(b"jpeg:"))
            self.assertEqual(gallery.viewer.fingerprint(file), record["preview_sha256"])

    def test_partial_history_keeps_only_registered_camera_matches(self):
        older = self.root/"older"
        older.mkdir()
        for folder in self.pair:
            for suffix in (".png", ".view.json"):
                (folder/("rear"+suffix)).write_bytes((folder/("front"+suffix)).read_bytes())
        img = older/"front.png"
        img.write_bytes((self.pair[0]/"front.png").read_bytes()[:-1]+b"z")
        info = json.loads((self.pair[0]/"front.view.json").read_bytes())
        info.update(exe_sha256="7"*64, image_sha256=gallery.viewer.fingerprint(img))
        sidecar = older/"front.view.json"
        sidecar.write_text(json.dumps(info))
        with patch.object(gallery, "thumbnails", self.thumbnails):
            gallery.build([self.pair], self.out, history=[older], history_name="Early")
        front, rear = json.loads((self.out/"manifest.json").read_bytes())["frames"]
        self.assertNotIn("history", rear)
        self.assertEqual(front["history"]["stage"], "Early")
        self.assertEqual(front["history"]["exe"], "7"*64)
        archived = self.out/front["history"]["image"]
        self.assertEqual(archived.read_bytes(), b"jpeg:z")
        page = (self.out/"index.html").read_bytes()
        self.assertIn(archived.name.encode(), page)
        for key, value in (("camera", self.pose[:-1]+[45]), ("aa", "temporal"),
                           ("scene_sha256", "9"*64), ("image_sha256", "8"*64)):
            sidecar.write_text(json.dumps({**info, key: value}))
            with self.subTest(key=key), self.assertRaises(ValueError):
                gallery.build([self.pair], self.out, history=[older])
        self.assertEqual((self.out/"index.html").read_bytes(), page)

    def test_history_checks_its_own_layout_and_pairs(self):
        older = self.root/"older"
        older.mkdir()
        early, late = self.root/"early.ron", self.root/"late.ron"
        for path, digits, folders in ((early, "12", [older]), (late, "34", self.pair)):
            path.write_text(f'(units: [1], packed: "{digits}")')
            for folder in folders:
                if folder == older:
                    (folder/"front.png").write_bytes((self.pair[0]/"front.png").read_bytes())
                source = self.pair[0] if folder == older else folder
                row = json.loads((source/"front.view.json").read_bytes())
                row["scene_sha256"] = gallery.viewer.fingerprint(path)
                (folder/"front.view.json").write_text(json.dumps(row))
        with patch.object(gallery, "thumbnails", self.thumbnails):
            gallery.build([self.pair], self.out, history=[older], history_revision=[early, late])
        col = json.loads((self.out/"manifest.json").read_bytes())["frames"][0]
        self.assertEqual(col["history"]["source_hash"], gallery.viewer.fingerprint(early))
        self.assertEqual(col["after"]["source_hash"], gallery.viewer.fingerprint(late))
        for kw in (dict(history=[older]), dict(history_revision=[early, late]),
                   dict(history=[]), dict(history=[older], history_revision=[late, early])):
            with self.subTest(kw=kw), self.assertRaises(ValueError):
                gallery.build([self.pair], self.out, **kw)
        early.write_text('(units: [2], packed: "12")')
        with self.assertRaisesRegex(ValueError, "common layout"):
            gallery.build([self.pair], self.out, history=[older], history_revision=[early, late])

    def test_map_can_be_the_first_artifact_in_a_new_gallery(self):
        if __package__:
            from . import range_atlas as atlas
        else:
            import range_atlas as atlas
        nested = self.out/"session"
        self.assertFalse(nested.exists())
        maps = {"map-abc.jpg": b"mapped"}
        with patch.object(gallery, "thumbnails", self.thumbnails), \
                patch.object(atlas, "build", return_value=({"maps":[]},maps)):
            gallery.build([self.pair], nested, atlas_survey=self.root/"survey.bin")
        self.assertEqual((nested/"map-abc.jpg").read_bytes(), maps["map-abc.jpg"])
        self.assertTrue((nested/"index.html").is_file())

    def test_terrain_revision_must_prove_both_layouts_and_the_real_poses(self):
        maps = [self.root / (name+".ron") for name in ("before","after")]
        sample = '(units: [(1,2)], forest: [(habitat: "05")], packed: "1222")'
        for i, folder in enumerate(self.pair):
            maps[i].write_text(sample.replace("1222","1aa2" if i else "1222"))
            path = folder / "front.view.json"
            row = json.loads(path.read_bytes())
            row["scene_sha256"] = gallery.viewer.fingerprint(maps[i])
            path.write_text(json.dumps(row))
        with self.assertRaisesRegex(ValueError, "source_hash"):
            gallery.prepare(self.pair, None)
        stamps = gallery.terrain_stamps(maps)
        with patch.object(gallery, "thumbnails", self.thumbnails):
            gallery.build([self.pair], self.out, terrain_revision=maps)
        pair = json.loads((self.out/"manifest.json").read_bytes())["frames"][0]
        self.assertEqual(stamps, (pair["before"]["source_hash"],pair["after"]["source_hash"]))
        with self.assertRaisesRegex(ValueError, "Unverified"):
            gallery.prepare(self.pair,None,terrain=stamps[::-1])
        for bad in (sample.replace("1,2","1,3"), sample.replace("1222","12"),
                    sample.replace("05","0510"), sample.replace("packed","ids")):
            maps[1].write_text(bad)
            with self.assertRaises(ValueError):
                gallery.terrain_stamps(maps)
        self.change(camera=self.pose[:-1]+[50])
        with self.assertRaisesRegex(ValueError, "camera"):
            gallery.prepare(self.pair, None, terrain=stamps)

    def test_sunlight_route_keeps_gameplay_and_straddles_the_reflection(self):
        import math

        route = gallery.viewer.ROUTES["sunlight"]
        self.assertEqual(len(route), len(set(route)))
        self.assertLessEqual(set(gallery.viewer.LIGHT_VIEWS), set(route))
        self.assertTrue(set(gallery.viewer.LIGHT_VIEWS).isdisjoint(gallery.viewer.VIEWS))
        views = {k: gallery.viewer.STUDY_VIEWS[k][1] for k in route}
        for probe, control in (("homeclose", "playarmy"), ("homehigh", "playhome")):
            self.assertEqual(views[probe][:6], views[control][:6])
            self.assertGreater(views[probe][6], views[control][6])
        # Use the actual pair baked for this site. Generic world directions
        # can agree with a generated camera while missing this lake entirely.
        survey = Path(__file__).resolve().parents[1]/"data/asset-studio/world/range-ground.bin"
        with survey.open("rb") as f:
            header = f.read(64)
        self.assertEqual(header[:8], b"RTSVGS09")
        ge, ga, de, da = struct.unpack_from("<4f", header, 48)
        for key, target, elevation, azimuth in (
            ("suncatch", "suncatch", ge, ga), ("sunlater", "suncatch", de, da),
            ("sunleft", "suncatch", ge, ga - .22), ("sunright", "suncatch", ge, ga + .22),
            ("poolgold", "poolgold", ge, ga), ("pooldusk", "poolgold", de, da),
        ):
            eye = views[key]
            self.assertEqual(eye[3:6], views[target][3:6])
            self.assertGreater(eye[6], 0)
            x, y, z = (eye[i+3] - eye[i] for i in range(3))
            self.assertAlmostEqual(math.atan2(-y, math.hypot(x, z)), elevation, places=5)
            self.assertAlmostEqual(math.atan2(x, z), azimuth, places=5)

    def test_headland_route_keeps_the_playable_sector_and_reverse_views(self):
        names = gallery.viewer.ROUTES["headland"]
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(names[0], "p34")
        self.assertEqual(names[-3:], ("protect", "r23", "full"))
        for key in names:
            self.assertEqual(len(gallery.viewer.STUDY_VIEWS[key][1]), 8)
        self.assertEqual(gallery.viewer.STUDY_VIEWS["p34"], gallery.viewer.SECTOR_VIEWS["p34"])
        self.assertTrue(set(gallery.viewer.HEADLAND_VIEWS).isdisjoint(gallery.viewer.VIEWS))

    def test_headland_comparison_preserves_all_other_layout_bytes(self):
        if __package__:
            from . import proving_ground as pg
        else:
            import proving_ground as pg
        import re

        current = pg.MAP.read_bytes().replace(b"\r\n",b"\n")
        field = bytes.fromhex(re.search(rb'packed: "([a-f0-9]+)"',current)[1].decode())
        patch = pg.headland.read(field,pg.erosion_payload()[-pg.headland.RECORD:])
        marker = patch.ron().encode()+b", "
        # Reconstruct the old rectangle with the same multipliers at every
        # shared cell. This test needs no archived builds or Git checkout.
        x,z,u,v,_ = pg.NORTH_WOOD
        left,bottom,right,top,_ = pg.WEST_WOOD
        width = (u+27)//28 - x//28
        prefix = f'        (min: ({x},{z}), max: ({u},{v}), density: 70'.encode()
        forest = next(row for row in current.splitlines() if row.startswith(prefix))
        mask = forest.split(b'habitat: "')[1].split(b'"')[0]
        clipped = bytes(mask[(j-z//28)*width + i-x//28]
                        for j in range(bottom//28,(top+27)//28)
                        for i in range(left//28,(right+27)//28))
        old = forest.replace(mask,clipped).replace(prefix,
            f'        (min: ({left},{bottom}), max: ({right},{top}), density: 70'.encode())
        a,b = (self.root/name for name in ("before.ron","after.ron"))
        a.write_bytes(current.replace(marker,b"").replace(forest,old))
        b.write_bytes(current)
        stamps = gallery.terrain_stamps((a,b),headland=True)
        self.assertEqual(stamps,tuple(gallery.viewer.fingerprint(f) for f in (a,b)))
        for flag in ({}, dict(forest=True), dict(headland=True,forest=True)):
            with self.assertRaises(ValueError):
                gallery.terrain_stamps((a,b),**flag)
        for data in (
            current.replace(marker,marker+marker,1),
            current.replace(b"allied: true",b"allied: false",1),
            current.replace(b"width: ",b"width: 2",1),
            current.replace(mask,b"0"*len(mask),1),
            current.replace(mask,b"1"+mask[1:],1),
        ):
            self.assertNotEqual(data,current)
            b.write_bytes(data)
            with self.assertRaises(ValueError):
                gallery.terrain_stamps((a,b),headland=True)

    def test_forest_comparison_keeps_boundaries_roster_and_density_locked(self):
        maps = [self.root / (name+".ron") for name in ("before","after")]
        sample = ('(units: [(1,2)],\n    forest_regions: Some([\n'
                  '        (min: (56,28), max: (112,84), density: 73, fade_at_edge: false, '
                  'tree_height: Some((22, 48)), habitat: "05af"),\n    ]),\n    packed: "1222")')
        update = sample.replace("22, 48","27, 65").replace("05af","f0ea").replace(
            "    forest_regions:", "    scattered_forest: true,\n    forest_regions:")
        maps[0].write_text(sample)
        maps[1].write_text(update)
        with self.assertRaises(ValueError):
            gallery.terrain_stamps(maps)
        with self.assertRaises(ValueError):
            gallery.terrain_stamps(None, forest=True)
        a,b = gallery.terrain_stamps(maps,forest=True)
        self.assertNotEqual(a,b)
        for before,after in [("73","71"),("112","114"),("f0ea","f0e"),("1,2","2,1"),
                             ("27, 65","66, 65"),("27, 65","27, 71"),("true","false")]:
            maps[1].write_text(update.replace(before,after))
            with self.assertRaises(ValueError):
                gallery.terrain_stamps(maps,forest=True)

    def test_gameplay_and_cinematic_routes_keep_their_projections(self):
        play = gallery.viewer.PLAY_VIEWS
        self.assertEqual(len(play),17)
        for key,(_,pose) in play.items():
            self.assertEqual(gallery.viewer.STUDY_VIEWS[key][1],pose)
            self.assertGreater(pose[6],0)
        self.assertEqual(play["shooter"][1][6],590.256)
        self.assertTrue(all(pose[6]==0 for _,pose in gallery.viewer.RIDGE_VIEWS.values()))

    def test_road_cuts_keep_ground_targets_and_magnify_without_parallax(self):
        names = gallery.viewer.ROUTES["cuts"]
        views = gallery.viewer.STUDY_VIEWS
        self.assertEqual(len(names),len(set(names)))
        for key in names:
            self.assertGreater(views[key][1][6],0)
        for key in ("ford","rut","slip","gravel","reedflat"):
            self.assertIn("map"+key,names)
            self.assertEqual(views["map"+key][1][3:6],views[key][1][3:6])
        for key in ("rut","reedflat"):
            wide = views["map"+key][1]
            close = views["zoom"+key][1]
            self.assertEqual(wide[:6],close[:6])
            self.assertLess(close[6],wide[6])

    def test_projection_timing_source_and_size_are_not_interchangeable(self):
        base = json.loads((self.pair[0]/"front.view.json").read_bytes())
        for field, value in (("camera", self.pose[:-1]+[45]), ("aa", "temporal"),
                             ("zone", 2), ("scene_sha256", "0"*64), ("look", "dusk"),
                             ("dimensions", "384,216"), ("camera", [float("nan")]*8)):
            with self.subTest(field=field):
                self.change(**{**base, field:value})
                with self.assertRaises(ValueError):
                    gallery.prepare(self.pair, None)

    def test_replaced_images_and_incomplete_pairs_cannot_replace_the_page(self):
        self.out.mkdir()
        (self.out/"index.html").write_bytes(b"completed")
        (self.pair[0]/"front.png").write_bytes(b"uncommitted")
        with self.assertRaisesRegex(ValueError, "Changed image"):
            gallery.build([self.pair], self.out)
        self.assertEqual((self.out/"index.html").read_bytes(), b"completed")
        for keys in ([], ["missing"], ["front", "front"]):
            with self.assertRaises(ValueError):
                gallery.prepare(self.pair, keys)
        with self.assertRaises(ValueError):
            gallery.build([self.pair], self.pair[0])

    def test_only_the_same_save_and_beacon_mode_can_be_compared(self):
        for folder in self.pair:
            sidecar = folder/"front.view.json"
            row = json.loads(sidecar.read_bytes())
            sidecar.unlink()
            meta = dict(snapshot="b"*64, exe="c"*64, zone=None, size="192,108",
                        views={"front": self.pose}, look="golden", geo_tier=2, hud=True,
                        aa="spatial", sha256={"front":row["image_sha256"]})
            (folder/"meta.json").write_text(json.dumps(meta))
        with patch.object(gallery, "thumbnails", self.thumbnails):
            gallery.build([self.pair], self.out)
        self.assertIn("Депо и магистраль", (self.out/"index.html").read_text(encoding="utf-8"))
        for changes in (dict(snapshot="d"*64), dict(geo_tier=1), dict(hud=False),
                        dict(scene="a"*64), dict(views={"../front":self.pose},
                                                   sha256={"../front":"a"*64})):
            (self.pair[1]/"meta.json").write_text(json.dumps(dict(meta, **changes)))
            with self.assertRaises(ValueError):
                gallery.prepare(self.pair, None)


if __name__ == "__main__":
    unittest.main()
