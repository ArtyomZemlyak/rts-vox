"""Unit tests for shared INT8 SCReLU QAT parity (#9) and clean-clone v5 input validation (#14)."""

from __future__ import annotations

from pathlib import Path
import random
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import quant_screlu
import train_walking_v5


class QuantScreluParityTests(unittest.TestCase):
    def test_review_717_item_9_boundary_channels_match_rust_zero_truncation(self):
        # Case A from Review 717 #9: input=1, w1=63, b1=0, w2=127, b2=0
        # Fractional /64 gives z=0.984375 -> h=0.00757 -> acc2=0.96 -> out > 0.
        # Exact Rust INT8 shift: (63 >> 6) == 0 -> h == 0 -> out == 0!
        h_a, out_a = quant_screlu.eval_quant_screlu_int8_with_hidden(
            1, 1, 1, [63], [0], [127], [0], [1]
        )
        self.assertEqual(h_a, [0])
        self.assertEqual(out_a, [0])

        # Case B from Review 717 #9: input=1, w1=0, b1=11, w2=127, b2=0
        # acc1 = 11 << 6 = 704 -> z = 11 -> (11 * 11) = 121 -> 121 >> 7 == 0 -> out == 0
        # (whereas fractional /128 gave h=0.9453 -> acc2=120.05 -> out=+1.876!).
        h_b, out_b = quant_screlu.eval_quant_screlu_int8_with_hidden(
            1, 1, 1, [0], [11], [127], [0], [1]
        )
        self.assertEqual(h_b, [0])
        self.assertEqual(out_b, [0])

        # Threshold crossing: b1=12 -> z=12 -> (144 >> 7) == 1 -> (127 >> 6) == 1.
        h_c, out_c = quant_screlu.eval_quant_screlu_int8_with_hidden(
            1, 1, 1, [0], [12], [127], [0], [1]
        )
        self.assertEqual(h_c, [1])
        self.assertEqual(out_c, [1])

    def test_random_and_boundary_vectors_and_pytorch_ste_parity_when_available(self):
        rng = random.Random(20261124)
        for in_dim, hid_dim, out_dim in ((32, 20, 4), (24, 20, 4), (16, 16, 1)):
            w1 = [rng.randint(-127, 127) for _ in range(hid_dim * in_dim)]
            b1 = [rng.randint(-128, 128) for _ in range(hid_dim)]
            w2 = [rng.randint(-127, 127) for _ in range(out_dim * hid_dim)]
            b2 = [rng.randint(-128, 128) for _ in range(out_dim)]

            vectors = [
                [0] * in_dim,
                [127] * in_dim,
                [-127] * in_dim,
                [127 if i % 2 == 0 else -127 for i in range(in_dim)],
                [rng.uniform(-140.0, 140.0) for _ in range(in_dim)],
            ]
            py_results = [
                quant_screlu.eval_quant_screlu_int8_with_hidden(
                    in_dim, hid_dim, out_dim, w1, b1, w2, b2, vec
                )
                for vec in vectors
            ]
            for h_vec, o_vec in py_results:
                self.assertTrue(all(0 <= hv <= 126 for hv in h_vec))
                self.assertTrue(all(-127 <= ov <= 127 for ov in o_vec))

            if hasattr(quant_screlu, "QuantSCReLU"):
                import torch

                model = quant_screlu.QuantSCReLU(in_dim, hid_dim, out_dim)
                with torch.no_grad():
                    model.w1.copy_(torch.tensor(w1, dtype=torch.float32).reshape(hid_dim, in_dim))
                    model.b1.copy_(torch.tensor(b1, dtype=torch.float32))
                    model.w2.copy_(torch.tensor(w2, dtype=torch.float32).reshape(out_dim, hid_dim))
                    model.b2.copy_(torch.tensor(b2, dtype=torch.float32))
                x_t = torch.tensor(vectors, dtype=torch.float32)
                h_t, o_t = model.forward_with_hidden(x_t)
                for row_idx, (want_h, want_o) in enumerate(py_results):
                    got_h = [int(v) for v in h_t[row_idx].detach().tolist()]
                    got_o = [int(v) for v in o_t[row_idx].detach().tolist()]
                    self.assertEqual(got_h, want_h)
                    self.assertEqual(got_o, want_o)

    def test_clean_clone_tracked_walking_ml_ron_parses_and_missing_input_fails_immediately(self):
        repo = Path(__file__).resolve().parent.parent
        tracked_ron = repo / "data" / "walking-ml.ron"
        self.assertTrue(tracked_ron.is_file(), "data/walking-ml.ron must exist in tracked Git tree")
        base_path, mot_w2, mot_b2, _ = train_walking_v5.validate_inputs_before_training(
            repo, Path("data/walking-ml.ron"), require_worker=False
        )
        self.assertEqual(base_path, tracked_ron)
        self.assertEqual(len(mot_w2), train_walking_v5.MOT_OUT * train_walking_v5.MOT_HID)
        self.assertEqual(len(mot_b2), train_walking_v5.MOT_OUT)

        with tempfile.TemporaryDirectory() as tmp:
            missing = Path(tmp) / "does-not-exist.ron"
            with self.assertRaises(FileNotFoundError):
                train_walking_v5.validate_inputs_before_training(repo, missing, require_worker=False)
            with self.assertRaises(SystemExit):
                train_walking_v5.main(["--base-ron", str(missing)])


if __name__ == "__main__":
    unittest.main()
