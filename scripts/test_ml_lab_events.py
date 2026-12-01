import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import ml_lab_events as lab


class TrainingJournalTests(unittest.TestCase):
    def test_terminal_status_survives_a_trainer_killed_mid_record(self):
        with tempfile.TemporaryDirectory() as directory, patch.dict("os.environ", {"RTS_ML_RUN": directory}):
            path = Path(directory) / "events.jsonl"
            lab.stage("verify", "Проверка")
            with path.open("ab") as stream:
                stream.write(b'{"type":"metric","name":"\xd0')
            lab.terminal("cancelled", "Остановлено пользователем")
            first, partial, last = path.read_bytes().splitlines()
            self.assertEqual(json.loads(first)["type"], "stage")
            self.assertTrue(partial.endswith(b"\xd0"))
            self.assertEqual(json.loads(last)["status"], "cancelled")
