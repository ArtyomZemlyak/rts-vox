"""Focused tests for assembly proof validation in fleet_release."""

from __future__ import annotations

import contextlib
import hashlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS_DIR = Path(__file__).resolve().parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import assembly_capture
import fleet_release


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _write_json(path: Path, payload: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")


def _write_common_assets(
    proof: Path, cases: tuple[assembly_capture.Case, ...] = assembly_capture.CASES
) -> None:
    proof.mkdir(parents=True, exist_ok=True)
    (proof / "Parts.html").write_text("<html></html>\n", encoding="utf-8")
    (proof / "Refit.html").write_text("<html></html>\n", encoding="utf-8")
    video = proof / "video"
    video.mkdir(parents=True, exist_ok=True)
    (video / "reel.mp4").write_bytes(b"mp4")
    for case in cases:
        (video / f"{case.id}.mp4").write_bytes(b"mp4")


def _write_proof(
    proof: Path, binary_hash: str, catalog: str | None = None
) -> dict[str, object]:
    catalog_cases = (
        assembly_capture.CASES
        if catalog is None
        else assembly_capture.get_catalog(catalog)[0]
    )
    proof.mkdir(parents=True, exist_ok=True)
    traces = proof / "traces"
    traces.mkdir(parents=True, exist_ok=True)
    _write_common_assets(proof, catalog_cases)
    cases: list[dict[str, object]] = []
    for order, case in enumerate(catalog_cases):
        snap_name = assembly_capture.final_event_snap(case)
        variants_meta: dict[str, dict[str, object]] = {}
        for variant in assembly_capture.VARIANTS:
            tdir = traces / f"{case.kind}-{case.event}-{variant}"
            tdir.mkdir(parents=True, exist_ok=True)
            (tdir / snap_name).write_bytes(f"{case.id}-{variant}".encode())
            variants_meta[variant] = {
                "trace_dir": tdir.as_posix(),
                "frames_dir": (proof / "frames" / case.id / variant).as_posix(),
                "trace_valid": True,
                "frames_valid": True,
                "frame_count": case.steps + 1,
                "event_ticks": [0],
                "trace_hash": "a" * 64,
                "capture_hash": "b" * 64,
                "game_exe_hash": binary_hash,
                "data_hash": "c" * 64,
            }
        cases.append(
            {
                "id": case.id,
                "order": order,
                "kind": case.kind,
                "event": case.event,
                "zoom": case.zoom,
                "legacy": variants_meta["legacy"]["trace_dir"],
                "linked": variants_meta["linked"]["trace_dir"],
                "legacy_trace_dir": variants_meta["legacy"]["trace_dir"],
                "linked_trace_dir": variants_meta["linked"]["trace_dir"],
                "variants": variants_meta,
            }
        )
    manifest: dict[str, object] = {
        "schema_version": 1,
        "root": proof.as_posix(),
        "traces_root": traces.as_posix(),
        "cases": cases,
    }
    if catalog is not None:
        manifest["catalog"] = catalog
    _write_json(proof / "manifest.json", manifest)
    return manifest


class AssemblyReleaseTests(unittest.TestCase):
    def _can_symlink(self, root: Path) -> bool:
        probe = root / "_symlink_probe"
        probe.mkdir()
        target_file = probe / "target.bin"
        target_file.write_bytes(b"probe")
        target_dir = probe / "target_dir"
        target_dir.mkdir()
        try:
            (probe / "link.bin").symlink_to(target_file)
            (probe / "link_dir").symlink_to(target_dir, target_is_directory=True)
        except (OSError, NotImplementedError):
            return False
        return True

    def _assert_mocked_symlink_rejected(
        self, proof: Path, binary: Path, fake_link: Path
    ) -> None:
        orig_is_symlink = Path.is_symlink

        def fake_is_symlink(path: Path) -> bool:
            return path == fake_link or orig_is_symlink(path)

        fleet_release.load_assemblies(proof, binary)
        with (
            mock.patch.object(Path, "is_symlink", fake_is_symlink),
            self.assertRaises(ValueError),
        ):
            fleet_release.load_assemblies(proof, binary)

    def test_foundry_catalog_and_event_rules(self) -> None:
        assembly_capture.verify_catalog()
        self.assertEqual(len(assembly_capture.FOUNDRY_CASES), 11)
        self.assertEqual(len(assembly_capture.FOUNDRY_CASE_MAP), 11)
        self.assertEqual(
            assembly_capture.final_event_snap(assembly_capture.CASE_MAP["factory"]),
            "start-3.bin",
        )
        self.assertEqual(
            assembly_capture.final_event_snap(assembly_capture.FOUNDRY_CASE_MAP["factory"]),
            "start-5.bin",
        )
        self.assertEqual(
            assembly_capture.final_event_snap(assembly_capture.FOUNDRY_CASE_MAP["mill"]),
            "start-2.bin",
        )
        for cid, kind, event, power, steps in (
            ("wheels", "Meridian", "rear_port_wheel~rear_port_wheel", 185, 67),
            ("hinge", "Fumarole", "trailer~trailer", 8200, 84),
            ("spider", "Spider", "shin_2~shin_2", 24500, 85),
        ):
            case = assembly_capture.FOUNDRY_CASE_MAP[cid]
            self.assertEqual((case.kind, case.event, case.power, case.steps), (kind, event, power, steps))
            self.assertEqual(assembly_capture.final_event_snap(case), "start-1.bin")
        self.assertEqual(assembly_capture.CASE_MAP["wheels"].event, "aft.L.rim")
        self.assertEqual(assembly_capture.CASE_MAP["hinge"].event, "core")
        self.assertEqual(
            assembly_capture.final_event_snap(assembly_capture.FOUNDRY_CASE_MAP["tank"]),
            "start.bin",
        )
        self.assertTrue(assembly_capture.is_safe_event("port+crown@8~starboard+crown@16"))
        for bad in ("", "port+crown@", "port+crown@x", "port+crown@-1", "../x", "a/b", "a..b"):
            self.assertFalse(assembly_capture.is_safe_event(bad), bad)
        self.assertFalse(assembly_capture.parse_args(["--root", "D:/ABS"]).foundry)
        self.assertTrue(assembly_capture.parse_args(["--root", "D:/ABS", "--foundry"]).foundry)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            child = assembly_capture.safe_child(root, "traces", "Crawler-a+b@2-linked")
            self.assertEqual(child.name, "Crawler-a+b@2-linked")
            with self.assertRaises(ValueError):
                assembly_capture.safe_child(root, "traces", "..")
            with self.assertRaises(ValueError):
                assembly_capture.safe_child(root, "traces", "a..b@2")

    def test_foundry_build_manifest_and_load_assemblies_pass(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            binary = root / "RTS-VOX.exe"
            binary.write_bytes(b"foundry-game-exe")
            binary_hash = assembly_capture.sha256_file(binary)
            proof = root / "proof"
            _write_common_assets(proof, assembly_capture.FOUNDRY_CASES)
            png_bytes = assembly_capture.PNG_MAGIC + b"\x00" * 64
            for case in assembly_capture.FOUNDRY_CASES:
                event_count = case.event.count("~") + 1
                events_text = "".join(
                    f"{idx * 10},100,80,100,{case.power}\n" for idx in range(event_count)
                )
                steps_text = "step\n" + "".join(f"{step}\n" for step in range(case.steps + 1))
                data_hash = assembly_capture.case_data_hash(case)
                for variant in assembly_capture.VARIANTS:
                    tdir = proof / "traces" / f"{case.kind}-{case.event}-{variant}"
                    tdir.mkdir(parents=True, exist_ok=True)
                    (tdir / "events.csv").write_text(events_text, encoding="utf-8")
                    (tdir / "steps.csv").write_text(steps_text, encoding="utf-8")
                    for name in ("before.bin", "start.bin", "scene.ron", "cells.csv", "frames.csv"):
                        (tdir / name).write_bytes(b"data")
                    for idx in range(1, event_count):
                        (tdir / f"start-{idx}.bin").write_bytes(b"data")
                    fdir = proof / "frames" / case.id / variant
                    fdir.mkdir(parents=True, exist_ok=True)
                    for step in range(case.steps + 1):
                        (fdir / f"{step:04d}.png").write_bytes(png_bytes)
                    trace = assembly_capture.validate_trace(case, variant, proof)
                    _write_json(
                        proof / "staging" / case.id / f"{variant}.capture.json",
                        {
                            "case": case.id,
                            "variant": variant,
                            "frame_count": case.steps + 1,
                            "event_ticks": trace["event_ticks"],
                            "trace_hash": trace["trace_hash"],
                            "game_exe_hash": binary_hash,
                            "data_hash": data_hash,
                            "capture_hash": "d" * 64,
                        },
                    )

            with contextlib.redirect_stdout(io.StringIO()):
                manifest_path = assembly_capture.build_manifest(
                    proof,
                    {case.id for case in assembly_capture.FOUNDRY_CASES},
                    strict_game=True,
                    catalog=assembly_capture.FOUNDRY_CATALOG,
                )
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            self.assertEqual(manifest["catalog"], "foundry")

            loaded = fleet_release.load_assemblies(proof, binary)
            self.assertEqual(loaded["catalog"], "foundry")
            self.assertIsNone(loaded["fleet_ron"])
            self.assertEqual({cid for cid, *_ in loaded["cases"]}, fleet_release.FOUNDRY_CASE_IDS)
            by_id = {cid: (legacy, linked) for cid, _, legacy, linked in loaded["cases"]}
            self.assertEqual(by_id["factory"][0].name, "start-5.bin")
            self.assertEqual(by_id["factory"][1].name, "start-5.bin")
            self.assertEqual(by_id["mill"][0].name, "start-2.bin")
            self.assertEqual(by_id["mill"][1].name, "start-2.bin")
            for cid in ("wheels", "hinge", "spider"):
                self.assertEqual(by_id[cid][0].name, "start-1.bin")
                self.assertEqual(by_id[cid][1].name, "start-1.bin")
            self.assertEqual(by_id["blast"][0].name, "start.bin")

    def test_foundry_validation_rejects_mismatches(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            binary = root / "RTS-VOX.exe"
            binary.write_bytes(b"foundry-release")
            binary_hash = _sha256_bytes(b"foundry-release")
            proof = root / "proof"
            manifest = _write_proof(proof, binary_hash, catalog="foundry")

            loaded = fleet_release.load_assemblies(proof, binary)
            self.assertIsNone(loaded["fleet_ron"])
            self.assertEqual({cid for cid, *_ in loaded["cases"]}, fleet_release.FOUNDRY_CASE_IDS)

            with mock.patch.object(fleet_release, "ROOT", root):
                loaded_without_fleet_ron = fleet_release.load_assemblies(proof, binary)
            self.assertIsNone(loaded_without_fleet_ron["fleet_ron"])

            wrong_binary = root / "other.exe"
            wrong_binary.write_bytes(b"other-release")
            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof, wrong_binary)

            bad_catalog = dict(manifest, catalog="unknown")
            _write_json(proof / "manifest.json", bad_catalog)
            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof, binary)

            no_catalog = {k: v for k, v in manifest.items() if k != "catalog"}
            _write_json(proof / "manifest.json", no_catalog)
            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof, binary)

            _write_json(proof / "manifest.json", manifest)
            wheels_spec = assembly_capture.FOUNDRY_CASE_MAP["wheels"]
            wheels_linked = proof / "traces" / f"{wheels_spec.kind}-{wheels_spec.event}-linked"
            (wheels_linked / "start-1.bin").unlink()
            (wheels_linked / "start.bin").write_bytes(b"wrong-hit")
            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof, binary)
            (wheels_linked / "start-1.bin").write_bytes(b"wheels-linked")

            factory_spec = assembly_capture.FOUNDRY_CASE_MAP["factory"]
            factory_legacy = proof / "traces" / f"{factory_spec.kind}-{factory_spec.event}-legacy"
            (factory_legacy / "start-5.bin").unlink()
            (factory_legacy / "start-3.bin").write_bytes(b"wrong-hit")
            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof, binary)

    def test_valid_proof_and_recipes_pass(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            binary = root / "RTS-VOX.exe"
            binary.write_bytes(b"release-binary")
            proof = root / "proof"
            _write_proof(proof, _sha256_bytes(b"release-binary"))
            recipe = proof / "recipes" / "custom.json"
            _write_json(recipe, {"ok": True})

            loaded = fleet_release.load_assemblies(proof, binary)

            self.assertEqual(
                loaded["fleet_ron"], fleet_release.ROOT / "data/asset-studio/assemblies/fleet.ron"
            )
            self.assertEqual({cid for cid, *_ in loaded["cases"]}, fleet_release.CASE_IDS)
            self.assertEqual(loaded["recipes"], [recipe])
            with (
                mock.patch.object(fleet_release, "ROOT", root),
                self.assertRaises(ValueError),
            ):
                fleet_release.load_assemblies(proof, binary)
            by_id = {cid: (legacy, linked) for cid, _, legacy, linked in loaded["cases"]}
            self.assertEqual(by_id["factory"][0].name, "start-3.bin")
            self.assertEqual(by_id["factory"][1].name, "start-3.bin")
            self.assertEqual(by_id["tank"][0].name, "start.bin")
            self.assertEqual(by_id["tank"][1].name, "start.bin")

    def test_real_capture_build_manifest_passes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            binary = root / "RTS-VOX.exe"
            binary.write_bytes(b"captured-game-exe")
            binary_hash = assembly_capture.sha256_file(binary)
            proof = root / "proof"
            _write_common_assets(proof)
            png_bytes = assembly_capture.PNG_MAGIC + b"\x00" * 64
            for case in assembly_capture.CASES:
                event_count = case.event.count("~") + 1
                events_text = "".join(
                    f"{idx * 10},100,80,100,{case.power}\n" for idx in range(event_count)
                )
                steps_text = "step\n" + "".join(f"{step}\n" for step in range(case.steps + 1))
                data_hash = assembly_capture.case_data_hash(case)
                for variant in assembly_capture.VARIANTS:
                    tdir = proof / "traces" / f"{case.kind}-{case.event}-{variant}"
                    tdir.mkdir(parents=True, exist_ok=True)
                    (tdir / "events.csv").write_text(events_text, encoding="utf-8")
                    (tdir / "steps.csv").write_text(steps_text, encoding="utf-8")
                    for name in ("before.bin", "start.bin", "scene.ron", "cells.csv", "frames.csv"):
                        (tdir / name).write_bytes(b"data")
                    for idx in range(1, event_count):
                        (tdir / f"start-{idx}.bin").write_bytes(b"data")
                    fdir = proof / "frames" / case.id / variant
                    fdir.mkdir(parents=True, exist_ok=True)
                    for step in range(case.steps + 1):
                        (fdir / f"{step:04d}.png").write_bytes(png_bytes)
                    trace = assembly_capture.validate_trace(case, variant, proof)
                    _write_json(
                        proof / "staging" / case.id / f"{variant}.capture.json",
                        {
                            "case": case.id,
                            "variant": variant,
                            "frame_count": case.steps + 1,
                            "event_ticks": trace["event_ticks"],
                            "trace_hash": trace["trace_hash"],
                            "game_exe_hash": binary_hash,
                            "data_hash": data_hash,
                            "capture_hash": "d" * 64,
                        },
                    )
            with contextlib.redirect_stdout(io.StringIO()):
                assembly_capture.build_manifest(
                    proof, {case.id for case in assembly_capture.CASES}, strict_game=True
                )

            loaded = fleet_release.load_assemblies(proof, binary)
            self.assertEqual(len(loaded["cases"]), len(assembly_capture.CASES))

    def test_manifest_type_errors(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            binary = root / "RTS-VOX.exe"
            binary.write_bytes(b"bin")
            proof = root / "proof"
            manifest = _write_proof(proof, _sha256_bytes(b"bin"))

            _write_json(proof / "manifest.json", [])
            with self.assertRaises(TypeError):
                fleet_release.load_assemblies(proof, binary)

            bad_cases = dict(manifest)
            bad_cases["cases"] = {}
            _write_json(proof / "manifest.json", bad_cases)
            with self.assertRaises(TypeError):
                fleet_release.load_assemblies(proof, binary)

            bad_item = dict(manifest)
            bad_item["cases"] = ["not-an-object"]
            _write_json(proof / "manifest.json", bad_item)
            with self.assertRaises(TypeError):
                fleet_release.load_assemblies(proof, binary)

    def test_rejects_stale_receipts(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            binary = root / "RTS-VOX.exe"
            binary.write_bytes(b"bin")
            binary_hash = _sha256_bytes(b"bin")
            for key, bad_val in (("frames_valid", False), ("trace_valid", False), ("frames_valid", 1)):
                proof = root / f"proof-{key}-{bad_val}"
                manifest = _write_proof(proof, binary_hash)
                manifest["cases"][0]["variants"]["linked"][key] = bad_val
                _write_json(proof / "manifest.json", manifest)
                with self.assertRaises(ValueError):
                    fleet_release.load_assemblies(proof, binary)

    def test_rejects_unrelated_or_mixed_binary_hashes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            binary = root / "good.exe"
            other = root / "other.exe"
            binary.write_bytes(b"good-exe")
            other.write_bytes(b"other-exe")
            proof = root / "proof"
            manifest = _write_proof(proof, _sha256_bytes(b"good-exe"))

            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof, other)

            manifest["cases"][1]["variants"]["linked"]["game_exe_hash"] = _sha256_bytes(b"other-exe")
            _write_json(proof / "manifest.json", manifest)
            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof)

    def test_rejects_outside_swapped_and_empty_sample_paths(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            binary = root / "RTS-VOX.exe"
            binary.write_bytes(b"bin")
            binary_hash = _sha256_bytes(b"bin")

            proof_out = root / "proof-outside"
            manifest = _write_proof(proof_out, binary_hash)
            external = root / "outside" / "Tank-core-legacy"
            external.mkdir(parents=True)
            (external / "start.bin").write_bytes(b"external")
            manifest["cases"][0]["legacy"] = external.as_posix()
            _write_json(proof_out / "manifest.json", manifest)
            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof_out, binary)

            proof_swap = root / "proof-swap"
            manifest = _write_proof(proof_swap, binary_hash)
            linked_dir = manifest["cases"][0]["linked"]
            manifest["cases"][0]["legacy"] = linked_dir
            _write_json(proof_swap / "manifest.json", manifest)
            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof_swap, binary)

            proof_meta = root / "proof-meta-swap"
            manifest = _write_proof(proof_meta, binary_hash)
            manifest["cases"][0]["variants"]["legacy"]["trace_dir"] = manifest["cases"][0]["linked"]
            _write_json(proof_meta / "manifest.json", manifest)
            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof_meta, binary)

            proof_empty = root / "proof-empty"
            _write_proof(proof_empty, binary_hash)
            (proof_empty / "traces" / "Tank-core-legacy" / "start.bin").write_bytes(b"")
            with self.assertRaises(ValueError):
                fleet_release.load_assemblies(proof_empty, binary)

    def test_rejects_symlink_escapes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            binary = root / "RTS-VOX.exe"
            binary.write_bytes(b"bin")
            binary_hash = _sha256_bytes(b"bin")
            can_symlink = self._can_symlink(root)

            proof_file = root / "proof-file-link"
            _write_proof(proof_file, binary_hash)
            snap = proof_file / "traces" / "Tank-core-legacy" / "start.bin"
            if can_symlink:
                outside_snap = root / "outside.bin"
                outside_snap.write_bytes(b"escape")
                snap.unlink()
                snap.symlink_to(outside_snap)
                with self.assertRaises(ValueError):
                    fleet_release.load_assemblies(proof_file, binary)
            else:
                self._assert_mocked_symlink_rejected(proof_file, binary, snap)

            proof_dir = root / "proof-dir-link"
            _write_proof(proof_dir, binary_hash)
            legacy_dir = proof_dir / "traces" / "Tank-core-legacy"
            if can_symlink:
                linked_dir = proof_dir / "traces" / "Tank-core-linked"
                (legacy_dir / "start.bin").unlink()
                legacy_dir.rmdir()
                legacy_dir.symlink_to(linked_dir, target_is_directory=True)
                with self.assertRaises(ValueError):
                    fleet_release.load_assemblies(proof_dir, binary)
            else:
                self._assert_mocked_symlink_rejected(proof_dir, binary, legacy_dir)

    def test_build_rejects_mismatched_binary_before_creating_out(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            proof = root / "proof"
            other_bin = root / "other.exe"
            other_bin.write_bytes(b"other")
            _write_proof(proof, _sha256_bytes(b"good"))
            out = root / "dist"
            with self.assertRaises(ValueError):
                fleet_release.build(out, other_bin, assemblies=proof)
            self.assertFalse(out.exists())

    def test_readme_and_launcher_names_preserved(self) -> None:
        for token in ("00-Main", "02-Battle", "Import-GLB.cmd"):
            self.assertIn(token, fleet_release.README)
        for token in (
            "Parts.html",
            "Refit.html",
            "Explosions.mp4",
            "10-Battle-Legacy.cmd",
            "Parts/factory-legacy.cmd",
            "Parts/factory-linked.cmd",
        ):
            self.assertIn(token, fleet_release.ASSEMBLIES_DOC)
        for token in (
            "--features foundry",
            "data/asset-studio/foundry",
            "09-Battle-Legacy.cmd",
            "scripts",
        ):
            self.assertIn(token, fleet_release.FOUNDRY_README)
        for token in (
            "Parts.html",
            "Refit.html",
            "Explosions.mp4",
            "start-5.bin",
            "start-2.bin",
            "start-1.bin",
            "Crawler",
            "wheels",
            "hinge",
            "spider",
            "31",
        ):
            self.assertIn(token, fleet_release.FOUNDRY_PROOF_DOC)
        self.assertNotIn("start-3.bin", fleet_release.FOUNDRY_PROOF_DOC)
        self.assertNotIn(";", fleet_release.FOUNDRY_README)
        self.assertNotIn(";", fleet_release.FOUNDRY_PROOF_DOC)


if __name__ == "__main__":
    unittest.main()
