import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from train_walking_v5 import checkpoint_staging, read_eval_reply, watch_environment
import ml_lab_events as lab


class WalkingWorkerProtocolTests(unittest.TestCase):
    def test_course_rows_and_saved_attempt_agree_on_course_and_weights(self):
        with tempfile.TemporaryDirectory() as directory:
            run = Path(directory)
            (run / "attempt-00000001.rtsr").touch()
            worker = io.StringIO(
                "COURSE_TAPE\t7\n"
                "WATCH_SAMPLE\t1\t1\tЗавалы\t22.250\n"
                "COURSE\t6\t1\tХолмы\t0.000000\t10.000000\n"
                "COURSE\t7\t1\tЗавалы\t-0.500000\t22.250000\n"
                "-0.250000 16.125000\n"
            )
            points = [[], []]
            with patch.dict(os.environ, {"RTS_ML_RUN": str(run)}), redirect_stdout(io.StringIO()):
                self.assertEqual(read_eval_reply(
                    worker, run, "pycma_damaged", 4, ["1 1", "2 2"],
                    scored=True, split="HOLDOUT", course_scores=points,
                ), "-0.250000 16.125000")
                lab.course_progress(9, [2, 2], points[1], is_final=True)
            attempt, _, progress = [
                json.loads(line) for line in (run / "events.jsonl").read_text(encoding="utf-8").splitlines()
            ]
            self.assertEqual([row["score"] for row in points[0]], [0.0, -0.5])
            self.assertEqual(progress["step"], 9)
            self.assertTrue(progress["is_final"])
            self.assertEqual(progress["weights"], attempt["weights"])
            self.assertEqual(progress["courses"][1],
                             {"id": attempt["course"], "holdout": True, "label": "Завалы", "score": attempt["score"]})

    def test_checkpoint_replaces_only_after_worker_acknowledgment(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "run with spaces" / "checkpoint.ron"
            target.parent.mkdir()
            target.write_bytes(b"old")
            with checkpoint_staging(target) as partial:
                self.assertEqual(partial.suffix, ".partial")
                self.assertEqual(partial.parent, target.parent)
                partial.write_bytes(b"new")
                self.assertEqual(target.read_bytes(), b"old")
            self.assertEqual(target.read_bytes(), b"new")
            self.assertFalse(partial.exists())

            with self.assertRaises(RuntimeError):
                with checkpoint_staging(target) as partial:
                    partial.write_bytes(b"incomplete")
                    raise RuntimeError("worker failed")
            self.assertEqual(target.read_bytes(), b"new")
            self.assertFalse(partial.exists())

    def test_checkpoint_retries_a_transient_sharing_error(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "checkpoint.ron"
            replace = Path.replace
            calls = []

            def transient_error(partial, destination):
                calls.append(destination)
                if len(calls) == 1:
                    raise PermissionError("target busy")
                return replace(partial, destination)

            with patch.object(Path, "replace", transient_error), patch("train_walking_v5.time.sleep"):
                with checkpoint_staging(target) as partial:
                    partial.write_bytes(b"complete")
            self.assertEqual(calls, [target, target])
            self.assertEqual(target.read_bytes(), b"complete")

    def test_live_walk_keeps_the_qualified_path_and_seals_before_the_score(self):
        with tempfile.TemporaryDirectory() as directory:
            run = Path(directory)
            attempts = run / "attempts"
            attempts.mkdir()
            prefix = attempts / "attempt-00000001.live.rtsr"
            prefix.touch()
            (attempts / "attempt-00000001.rtsr").touch()
            worker = io.StringIO(
                "LIVE_WALK\t1\tcanyon\t8\t-\n"
                "LIVE_WALK\t1\tcanyon\t668\t2025131282906869618\n"
                "WATCH_SAMPLE\t1\t0\tcanyon\t413.822\n"
                "259.522176\n"
            )
            with patch.dict(os.environ, {"RTS_ML_RUN": str(run)}), redirect_stdout(io.StringIO()):
                self.assertEqual(read_eval_reply(worker, attempts, "pycma_intact", 1, scored=True, split="HOLDOUT"), "259.522176")
            events = [json.loads(line) for line in (run / "events.jsonl").read_text(encoding="utf-8").splitlines()]
            self.assertEqual([event["type"] for event in events], ["live_attempt", "live_attempt", "attempt", "artifact"])
            self.assertEqual([event["tape"] for event in events[:2]], ["attempts/attempt-00000001.live.rtsr"] * 2)
            self.assertEqual([event["end_hash"] for event in events[:2]], [None, 2025131282906869618])
            self.assertEqual([(event["stage"], event["step"], event["split"]) for event in events[:2]],
                             [("pycma_intact", 1, "HOLDOUT")] * 2)
            self.assertEqual(events[2]["split"], "HOLDOUT")
            self.assertTrue(all("зачётная попытка" in event["label"] for event in events[:3]))
            self.assertFalse(prefix.exists())

    def test_watch_samples_become_artifacts_without_consuming_the_score_reply(self):
        with tempfile.TemporaryDirectory() as directory:
            run = Path(directory)
            with patch.dict(os.environ, {"RTS_ML_RUN": str(run), "RTS_ML_ATTEMPT_DIR": ""}):
                env, attempts = watch_environment(run / "ignored", 10, run)
                self.assertEqual(env["RTS_ML_ATTEMPT_EVERY"], "10")
                self.assertEqual(Path(env["RTS_ML_ATTEMPT_DIR"]), run / "attempts")
                attempts.mkdir()
                for ordinal in (1, 10):
                    (attempts / f"attempt-{ordinal:08d}.rtsr").touch()
                worker = io.StringIO(
                    "WATCH_SAMPLE\t1\t0\tintact_course\t12.345\n"
                    "WATCH_SAMPLE\t10\t9\tintact_course\t-0.500\tleader\n"
                    "2.000000 3.000000\n"
                    "SCORES 2.0000:3.0000\n"
                )
                with redirect_stdout(io.StringIO()):
                    self.assertEqual(read_eval_reply(worker, attempts, "pycma_intact", 1), "2.000000 3.000000")
                    self.assertEqual(read_eval_reply(worker, attempts, "nav_cma", 1), "SCORES 2.0000:3.0000")
                events = [json.loads(line) for line in (run / "events.jsonl").read_text(encoding="utf-8").splitlines()]
                attempts = [event for event in events if event["type"] == "attempt"]
                artifacts = [event for event in events if event["type"] == "artifact"]
                self.assertEqual([event["path"] for event in artifacts], [
                    "attempts/attempt-00000001.rtsr", "attempts/attempt-00000010.rtsr",
                ])
                self.assertEqual([event["ordinal"] for event in attempts], [1, 10])
                self.assertEqual([event["score"] for event in attempts], [12.345, -0.5])
                self.assertTrue(all("контрольная трасса" in event["label"] for event in attempts))
                self.assertEqual([event["leader"] for event in attempts], [False, True])
                self.assertEqual(attempts[1]["candidate"], "g0001-0010")
                for event in artifacts:
                    self.assertEqual(event["kind"], "walking-attempt")
                    self.assertEqual((event["stage"], event["step"]), ("pycma_intact", 1))


if __name__ == "__main__":
    unittest.main()
