"""An inert shader or a moving camera must not pass the two-pool gate."""
import unittest
import numpy as np

if __package__:
    from . import water_contact as c
else:
    import water_contact as c


def pair():
    def row(i, old):
        active = int(c.FIRST <= i < c.END)
        return dict(max_delta=68*active, changed=360*active, lower_changed=220*active,
                    upper_changed=140*active*old, upper_max=35*active*old)
    return {k:[row(i,k=="ring") for i in range(c.N)] for k in c.METHODS}


class WaterContact(unittest.TestCase):
    def test_pair_uses_one_load_and_keeps_all_native_frames_in_order(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from unittest.mock import patch
        _, cell, pose = c.TESTS["split"]
        with TemporaryDirectory() as tmp:
            root = Path(tmp)/"split"
            def capture(scene, exe, out, look, route, size, **kwargs):
                self.assertEqual(kwargs["water_contact"], (*cell, "pair"))
                self.assertEqual(list(route.values()), [pose] * 144)
                out.mkdir()
                (out/"capture.log").write_bytes(b"native")
                for i,key in enumerate(route):
                    (out/f"{key}.png").write_bytes(bytes([i]))
            with patch.object(c.capture, "capture_scene", side_effect=capture) as run:
                log = c.capture_pair("scene","exe",root,cell,pose)
                run.assert_called_once()
                self.assertEqual(log, c.views.fingerprint(root/"capture.log"))
                for j,mode in enumerate(("ring","flux")):
                    for i in range(72):
                        self.assertEqual(c.frame(root,mode,i).read_bytes(), bytes([j*72+i]))
                with self.assertRaisesRegex(ValueError, "empty water pair"):
                    c.capture_pair("scene","exe",root,cell,pose)
                run.assert_called_once()

    def test_comparison_links_each_of_the_two_recordings_to_the_right_pool(self):
        import json
        import re
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from unittest.mock import patch
        def encode(_, video, files, rate, size):
            self.assertEqual(len(files), 72)
            self.assertEqual(rate, 20)
            self.assertEqual(size, (1280,720))
            video.write_bytes(b"synthetic movie")
        def take(_, __, root, contact, pose):
            root.mkdir()
            return "paired"
        with TemporaryDirectory() as tmp, patch.object(c, "capture_pair", side_effect=take), \
                patch.object(c, "analyze", return_value=pair()), \
                patch.object(c.film, "encode", side_effect=encode), patch.object(c.subprocess,"run"):
            home = Path(tmp)
            scene, exe = home/"test.ron", home/"engine"
            scene.write_bytes(b"scene")
            exe.write_bytes(b"engine")
            out = home/"study"
            c.render(scene, exe, out, None, list(c.TESTS))
            page = (out/"index.html").read_text(encoding="utf-8")
            payload = json.loads(re.search(r"const gallery = (\[.*\]);", page).group(1))
            self.assertEqual(len(payload), 2)
            for item in payload:
                self.assertEqual([link["path"] for link in item["contactVideos"]],
                                 [f"{item['id']}/{m}.mp4" for m in c.METHODS])
                self.assertTrue(all((out/link["path"]).is_file() for link in item["contactVideos"]))

    def test_strictly_greater_threshold_and_zero_for_upper_pool(self):
        image = np.zeros((720,4,3), "i2")
        changed = image.copy()
        changed[335,1,1] = 12
        changed[336,2,2] = 13
        changed[456,2,0] = 8
        self.assertEqual(c.metrics(image, changed, True),
                         dict(max_delta=13, changed=1, upper_max=12, upper_changed=0, lower_changed=1))

    def test_lower_response_and_control_leak_are_both_required(self):
        rows = pair()
        c.verify(rows,True)
        rows["ring"] = rows["flux"]
        with self.assertRaisesRegex(ValueError,"control"):
            c.verify(rows,True)
        rows = pair()
        for row in rows["flux"]:
            row["lower_changed"] = 0
        with self.assertRaisesRegex(ValueError,"missing"):
            c.verify(rows,True)

    def test_single_lsb_failure_wrong_frame_count_and_motion_outside_contact(self):
        for index in (0,c.FIRST-1,c.END,c.N-1):
            rows = pair()
            rows["ring"][index]["max_delta"] = 1
            with self.assertRaisesRegex(ValueError,"rest"):
                c.verify(rows, True)
        rows = pair()
        rows["flux"][c.FIRST]["upper_max"] = 1
        with self.assertRaisesRegex(ValueError,"disconnected"):
            c.verify(rows, True)
        rows = pair()
        rows["flux"].pop()
        with self.assertRaisesRegex(ValueError,"Incomplete"):
            c.verify(rows,False)


if __name__=="__main__":
    unittest.main()
