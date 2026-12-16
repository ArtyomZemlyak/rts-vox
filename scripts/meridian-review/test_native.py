"""Fast checks of release evidence with tiny, synthetic file fixtures."""

import json
import tempfile
import unittest
from pathlib import Path

from build import measured_runs, publish_surfaces, publish_switches, verify_inputs
from measure import CASES, impact, summary
from native import digest, model_digest, native_files, read


class Evidence(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        (self.root / "source").mkdir()
        examples, model = native_files(200)
        self.inputs = {
            "build": self.root / "RTS-VOX.exe",
            "model": self.root / model,
            "fixture": self.root / examples / "battle.bin",
        }
        for kind, file in self.inputs.items():
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(kind.encode())
        self.hashes = {k: digest(v) for k, v in self.inputs.items()}

    def pair(self, resolution="1920,1080"):
        return [
            dict(
                **self.hashes,
                case="battle",
                settings=list(CASES["battle"]),
                pair=1,
                resolution=resolution,
                view=view,
                ticks=[0, 260],
                hash="the-same-state",
                device="test",
                backend="test",
                frames={"p50": 6, "p95": 7, "p99": 8, "n": 300},
                fps=160,
                over_60hz=1,
                dropped=0,
            )
            for view in ["voxels", "mesh"]
        ]

    def write(self, rows, label="primary", create_summary=True):
        folder = self.root / label
        folder.mkdir(exist_ok=True)
        (folder / "runs.json").write_text(json.dumps(rows), encoding="utf-8")
        report = folder / "overview.json"
        if create_summary:
            report.write_text(json.dumps(summary(rows)), encoding="utf-8")
        return report

    def test_a_measured_projection_cannot_outlive_its_binding(self):
        evidence = self.root / "proof"
        evidence.mkdir()
        (evidence / "contacts.json").write_text("[]")
        (evidence / "depth.json").write_text(json.dumps({"iris-intact": {"model": "previous"}}))
        (evidence / "angles.json").write_text(
            json.dumps({"angles": [[1, 2]] * 12, "rayStepMm": 25})
        )
        asset = self.root / "data/asset-studio/iris/model.vxp"
        asset.parent.mkdir(exist_ok=True, parents=True)
        asset.write_bytes(b"fitted")
        with self.assertRaisesRegex(ValueError, "Stale geometry"):
            publish_surfaces(self.root, evidence, set())

    def test_all_group_scenes_load_the_identical_three_packs(self):
        _, expected = native_files(200, "showcase")
        self.assertEqual(len(expected.split(";")), 3)
        for key in ("cascade-remains", "cascade-start", "convoy", "column", "traffic"):
            self.assertEqual(native_files(200, key), ("examples", expected))

    def test_hot_switch_evidence_cannot_lag_behind_the_badge(self):
        swaps = {}
        for key in [
            "showcase",
            "rim",
            "iris-moving-remains",
            "fumarole-moving-remains",
            "column",
            "convoy",
            "cascade-remains",
        ]:
            folder, search = native_files(200, key)
            fixture = self.root / folder / (key + ".bin")
            fixture.write_text(key)
            for name in search.split(";"):
                path = self.root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                if not path.exists():
                    path.write_text(name)
            expected = {
                "scene": key,
                "build": self.hashes["build"],
                "model": model_digest(self.root, search),
                "fixture": digest(fixture),
            }
            swaps[key] = {
                "records": [{**expected, "mode": mode} for mode in ("live", "mesh", "voxels")],
                "frames": [
                    {
                        "frame": n,
                        "mode": "F3" if 10 <= n < 26 else "3D",
                        "contrast": 1000,
                        "label": 700 if n >= 10 else 0,
                    }
                    for n in range(7, 33)
                ],
            }
        source = self.root / "switches.json"
        source.write_text(json.dumps(swaps))
        files = set()
        publish_switches(self.root, source, files)
        self.assertIn(self.root / "source/switches.json", files)
        swaps["rim"]["frames"][3]["mode"] = "3D"
        source.write_text(json.dumps(swaps))
        with self.assertRaisesRegex(ValueError, "Delayed"):
            publish_switches(self.root, source, set())

    def test_event_uses_next_interval_and_rejects_batched_ticks(self):
        log = self.root / "timing.csv"
        text = (
            "tick,simulation_ticks,fragments_ms,observed_frame_ms\n"
            "31,0,0.0,\n32,1,1.8,5\n32,0,0.1,9\n"
            "33,1,2.4,5\n34,1,0.2,6\n34,0,0.1,7\n"
        )
        log.write_text(text, encoding="utf-8")
        events = impact(self.root, 31)
        self.assertEqual([x["next_interval_ms"] for x in events], [9, 6, 7])
        self.assertEqual([x["fragments_ms"] for x in events], [1.8, 2.4, 0.2])
        log.write_text(text.replace("32,1,1.8", "33,2,1.8"), encoding="utf-8")
        self.assertIsNone(impact(self.root, 31))

    def test_only_same_build_scene_and_model_may_be_packaged(self):
        rows = self.pair()
        verify_inputs(self.root, rows)
        for part in self.hashes:
            with self.subTest(part=part):
                stale = [dict(rows[0], **{part: "old"})]
                with self.assertRaisesRegex(ValueError, "Stale"):
                    verify_inputs(self.root, stale)
        with self.assertRaises(ValueError):
            verify_inputs(self.root, [dict(rows[0], settings=["../battle", 200])])

    def test_every_mixed_scene_pack_participates_in_the_validation_hash(self):
        base, search = native_files(200, "convoy")
        paths = [self.root / p for p in search.split(";")]
        self.assertEqual(len(set(paths)), 3)
        fixture = self.root / base / "convoy.bin"
        fixture.write_bytes(b"mixed")
        for path in paths:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(path.parent.name.encode())
        row = dict(
            self.pair()[0],
            case="convoy",
            settings=list(CASES["convoy"]),
            fixture=digest(fixture),
            model=model_digest(self.root, search),
        )
        verify_inputs(self.root, [row])
        for path in paths:
            with self.subTest(path=path):
                data = path.read_bytes()
                path.write_bytes(data + b"!")
                with self.assertRaisesRegex(ValueError, "Stale model"):
                    verify_inputs(self.root, [row])
                path.write_bytes(data)

    def test_two_resolutions_keep_separate_rows_and_all_samples(self):
        reports = [self.write(self.pair()), self.write(self.pair("3840,2160"), "secondary")]
        result = measured_runs(self.root, reports)
        self.assertEqual(len(result["rows"]), 4)
        self.assertIn("3840 × 2160", result["rows"][-1]["cells"][0])
        self.assertEqual(len(read(self.root / result["runs"])), 4)
        with self.assertRaisesRegex(ValueError, "resolution"):
            measured_runs(self.root, reports + reports[:1])

    def test_unpaired_and_repeated_runs_cannot_bias_the_result(self):
        rows = self.pair()
        for bad in [rows[:1], rows + rows, [rows[0], rows[0]]]:
            with self.assertRaisesRegex(ValueError, "pair"):
                measured_runs(self.root, [self.write(bad, create_summary=False)])

    def test_reject_stale_summary_and_mismatched_hash_at_the_same_tick(self):
        report = self.write(self.pair())
        overview = read(report)
        overview["rows"][0]["cells"][2] = "999"
        report.write_text(json.dumps(overview), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "timing data"):
            measured_runs(self.root, [report])
        other = [dict(row, hash="changed") for row in self.pair("3840,2160")]
        with self.assertRaisesRegex(ValueError, "simulation result"):
            measured_runs(self.root, [self.write(self.pair()), self.write(other, "secondary")])
        different = self.pair()
        different[1]["hash"] = "changed"
        with self.assertRaisesRegex(RuntimeError, "final states"):
            summary(different)


class Trajectories(unittest.TestCase):
    def setUp(self):
        self.body = {"cells": 3, "groups": [{"cells": 3}], "size": [3, 1, 1]}
        self.track = {
            "cells": 3,
            "remaining": 1,
            "ticks": 52,
            "peak": 8,
            "melted": [[19, 0, 2]],
            "pieces": [
                {
                    "id": 646,
                    "group": 0,
                    "keys": [0],
                    "path": [[18, 23217, 0, 0, 0], [19, 23225, 0, 0, 1]],
                }
            ],
        }

    def test_solid_liquid_and_attached_material_are_disjoint(self):
        from traces import check

        check(self.track, self.body)
        self.track["melted"][0][-1] = 0
        with self.assertRaisesRegex(ValueError, "repeated"):
            check(self.track, self.body)

    def test_jump_cannot_be_hidden_in_a_valid_total(self):
        from traces import check

        self.track["pieces"][0]["path"][1][1] = 24893
        self.track["peak"] = 1676
        with self.assertRaisesRegex(ValueError, "teleport"):
            check(self.track, self.body)

    def test_out_of_order_samples_are_rejected(self):
        from traces import check

        self.track["pieces"][0]["path"].reverse()
        with self.assertRaisesRegex(ValueError, "sample"):
            check(self.track, self.body)


if __name__ == "__main__":
    unittest.main()
