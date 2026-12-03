import csv
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import ml_lab_followup_score as followup


class FollowupScorerTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.reference = self.root / "archive.tsv"
        self.rows = [
            {"arena": "Ridge", "side": "Allied", "first_tick": "20", "first_action": "[3,0,0]",
             "tick": "80", "action": "[1,0,5]", "win": "0", "score": "16.000000"},
            {"arena": "Ridge", "side": "Allied", "first_tick": "20", "first_action": "[3,0,0]",
             "tick": "80", "action": "[3,0,0]", "win": "-1", "score": "4.000000"},
        ]
        with self.reference.open("w", encoding="utf-8", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=self.rows[0], delimiter="\t")
            writer.writeheader()
            writer.writerows(self.rows)
        for name in ("model.ron", "worker"):
            (self.root / name).write_bytes(b"fixture")
        self.args = SimpleNamespace(
            worker=self.root / "worker", model=self.root / "model.ron",
            family="ridge", seed=17, deployment="approach", delay=40,
            first_orders="3,0,0:3,0,0", second_orders="1,0,5:",
            checkpoints="", self_play=False, mixed_armies=False, threads=2,
            reference_tsv=self.reference, reference_sha256=followup.digest(self.reference),
        )

    def worker(self, command, _workspace, env):
        self.assertIn("--label-contact-orders=1,0,5:", command)
        self.assertEqual(env["RAYON_NUM_THREADS"], "2")
        table = Path(command[3])
        with table.open("w", encoding="utf-8", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=self.rows[0], delimiter="\t")
            writer.writeheader()
            writer.writerows(self.rows)
        option = next(arg for arg in command if arg.startswith("--followup-replay-dir="))
        tapes = Path(option.split("=", 1)[1])
        tapes.mkdir()
        for key, start in (("1-0-5", 81), ("3-0-0", 80)):
            (tapes / f"Allied-{key}.rtsr").write_bytes(
                struct.pack("<8sIIIQQ", b"RTSLAB01", 1, start, 110, 17, 18)
            )

    def score(self):
        with patch.object(followup.Path, "cwd", return_value=self.root), \
                patch.object(followup, "run_checked", side_effect=self.worker):
            return followup.score(self.args)

    def test_publishes_only_selected_side_with_continuation_and_archive_digest(self):
        receipt = self.score()
        self.assertTrue(receipt["reference_verified"])
        self.assertEqual(receipt["metric"], 0.5)
        path = self.root / "replays" / "manifests" / f'{receipt["artifact_manifest_id"]}.json'
        self.assertEqual(followup.digest(path), receipt["artifact_manifest_sha256"])
        entries = json.loads(path.read_bytes())["artifacts"]
        self.assertEqual([entry["scope"]["action"] for entry in entries], [[1, 0, 5], [3, 0, 0]])
        self.assertEqual([entry["scope"]["start_tick"] for entry in entries], [81, 80])
        self.assertTrue((self.root / "followup-replay.tsv").is_file())

    def test_archive_mismatch_blocks_publication(self):
        self.rows[0]["win"] = "1"
        with self.assertRaisesRegex(ValueError, "отличается от архивной"):
            self.score()
        self.assertFalse((self.root / "looplab-artifacts.json").exists())
