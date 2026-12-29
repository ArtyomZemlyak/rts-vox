"""CPU-only format test with tiny synthetic decoded mips, no WPK assets."""
import base64
import importlib.util
import unittest

if __package__:
    from . import studio_editor as editor
else:
    import studio_editor as editor


@unittest.skipUnless(importlib.util.find_spec("numpy"), "Requires the asset-tools environment")
class StudioReliefTest(unittest.TestCase):
    def test_top_rgba_reused_and_lower_mips_keep_game_channel_order(self):
        import numpy as np

        class Props:
            @staticmethod
            def decode_level(blob, level):
                side = 32 >> level
                return np.broadcast_to(np.array(blob, dtype=np.uint8), (side, side, len(blob)))

        row = ((15, 77, 119, 255), (87, 225), (91, 49, 67, 255))
        finish = {"shore_bollard_q0": [.65, .82]}
        result = editor._relief(Props, row, 1, 16, finish)
        self.assertEqual(result["finish"], finish)
        top, small = map(base64.b64decode, result["maps"])
        self.assertEqual(top, bytes((87, 225, 91, 49, 67)) * 256)
        self.assertEqual(small, bytes((87, 225, 91, 49, 67, 15, 77, 119)) * 64)
        with self.assertRaises(ValueError):
            editor._relief(Props, row, 1, 8, finish)


if __name__ == "__main__":
    unittest.main()
