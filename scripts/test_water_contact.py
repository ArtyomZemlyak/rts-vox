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
