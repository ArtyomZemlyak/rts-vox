"""Stub-backed unit tests for scripts/foundry_fleet.py."""

from __future__ import annotations

import contextlib
import io
import json
import os
from pathlib import Path
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import unittest


_SCRIPTS_DIR = str(Path(__file__).resolve().parent)
if _SCRIPTS_DIR not in sys.path:
    sys.path.append(_SCRIPTS_DIR)

import foundry_fleet  # noqa: E402


_STUB_FORM_PY = '''"""Minimal foundry.form stub for fleet driver tests."""

class Frame:
    def __init__(self, kind, size, mm=200, split=0, base="chassis", index=0, attach=None):
        self.kind = kind
        self.size = tuple(size)
        self.mm = mm
        self.split = split
        self.base = base
        self.index = index
        self.names = [base]
        self.drive = []
        self.release = True
        self.links = []
        self.barrels = []
        self.attach = attach
        self.parts = {}

    def add_member(self, name, drive=False):
        if name not in self.names:
            self.names.append(name)
        if drive and name not in self.drive:
            self.drive.append(name)


class Model(Frame):
    def __init__(self, kind, size, mm=200, core=(1, 1, 1, 2), split=0, base="chassis", release=True):
        super().__init__(kind, size=size, mm=mm, split=split, base=base, index=0, attach=None)
        self.core = tuple(core)
        self.release = release
        self.fuel = None
        self.wheel_radius = 0
        self.rear_trailer = False
        self.legs = []
        self.frames = [self]
        self.validated = False

    def segment(self, name, size, at, pivot, parent=0, rot=(0, 0, 0), turret=False, carrier=None):
        idx = len(self.frames)
        attach = {
            "at": list(at),
            "pivot": list(pivot),
            "parent": parent,
            "rot": list(rot),
            "turret": bool(turret),
            "carrier": parent if carrier is None else carrier,
            "pads": 2,
            "faces": 4,
            "hold": None,
        }
        seg = Frame(self.kind, size=size, mm=self.mm, split=0, base=name, index=idx, attach=attach)
        self.frames.append(seg)
        return seg

    def validate(self):
        self.validated = True
'''

_STUB_SOURCE_PY = '''"""Minimal foundry.source stub encoding frame geometry as JSON bytes."""

import json


def export(model):
    payload = {
        "kind": model.kind,
        "mm": model.mm,
        "frames": [],
    }
    scale = model.mm / 1000.0
    for frame in model.frames:
        pieces = []
        for (member, mat, role), solids in sorted(frame.parts.items()):
            for solid in solids:
                faces_m = []
                for verts, normal in solid:
                    faces_m.append([
                        [[v[0] * scale, v[1] * scale, v[2] * scale] for v in verts],
                        list(normal),
                    ])
                pieces.append([member, mat, role, faces_m])
        payload["frames"].append(pieces)
    return b"GLB0" + json.dumps(payload, sort_keys=True).encode("utf-8")


def read(model, raw):
    if not raw.startswith(b"GLB0"):
        raise ValueError("malformed stub GLB header")
    data = json.loads(raw[4:].decode("utf-8"))
    out = []
    for pieces in data["frames"]:
        frame_out = []
        for member, mat, role, faces in pieces:
            frame_out.append((member, mat, role, faces))
        out.append(frame_out)
    return out
'''

_STUB_BAKE_PY = '''"""Minimal foundry.bake stub compiling valid body.json and VXM1 bytes."""

import json
import struct


def _fill_frame_cells(frame, core=None):
    nx, ny, nz = frame.size
    buf = bytearray(nx * ny * nz)
    owners = bytearray()
    if core is not None:
        cx, cy, cz, side = core
        for z in range(cz, cz + side):
            for y in range(cy, cy + side):
                for x in range(cx, cx + side):
                    buf[(z * ny + y) * nx + x] = (5 << 4) | 2
    if buf[0] == 0:
        buf[0] = (1 << 4) | 1
    for code in buf:
        if code != 0:
            owners.append(0)
    return buf.hex(), owners.hex()


def compile_model(model, raw, threshold=0.18):
    if not isinstance(raw, (bytes, bytearray)) or not raw.startswith(b"GLB0"):
        raise ValueError("invalid GLB payload")
    payload = json.loads(raw[4:].decode("utf-8"))
    frames_json = []
    total_live = 0
    for fi, frame in enumerate(model.frames):
        cells_hex, owners_hex = _fill_frame_cells(
            frame, core=model.core if fi == 0 else None
        )
        total_live += len(owners_hex) // 2
        frames_json.append(
            {
                "size": list(frame.size),
                "cells": cells_hex,
                "owners": owners_hex,
                "names": list(frame.names),
                "pins": [[[0, 0, 0], 1]],
                "retention": [],
                "drive": list(frame.drive),
                "release": bool(frame.release),
                "barrels": [
                    [list(lo), list(hi), axis] for lo, hi, axis in frame.barrels
                ],
                "attach": frame.attach,
            }
        )

    body = {
        "kind": model.kind,
        "mm": model.mm,
        "core": list(model.core),
        "split": model.split,
        "fuel": None if model.fuel is None else list(model.fuel),
        "wheel_radius": model.wheel_radius,
        "rear_trailer": bool(model.rear_trailer),
        "frames": frames_json,
        "legs": list(model.legs),
    }

    vxm = bytearray(b"VXM1")
    vxm.extend(struct.pack("<HBB", model.mm, model.split, len(model.frames)))
    for frame in model.frames:
        vxm.extend(bytes(frame.size))
        vxm.extend(b"\\x01\\x02\\x03\\x04")

    stats = {
        "live_cells": total_live,
        "threshold": threshold,
        "glb_kind": payload.get("kind"),
    }
    return body, bytes(vxm), stats
'''

_STUB_TANK_PY = '''"""Single-kind module: Tank."""

from foundry.form import Model


def build():
    m = Model("Tank", size=(10, 6, 6), mm=200, core=(1, 1, 1, 2), split=3)
    m.add_member("turret", drive=False)
    m.add_member("tracks", drive=True)
    m.fuel = (0, 0, 0)
    m.barrels.append(((6, 4, 2), (10, 5, 4), 0))
    # Root quad spanning [0..5, 0..4, 0..3] cells -> [0..1.0, 0..0.8, 0..0.6] m
    m.parts[("chassis", 1, 1)] = [
        [
            (((0, 0, 0), (5, 0, 0), (5, 4, 3), (0, 4, 3)), (0, 1, 0)),
        ]
    ]
    # Child frame attached at (10, 2, 3) with pivot (1, 1, 1) -> offset (1.8, 0.2, 0.4) m
    seg = m.segment("gun_pod", size=(4, 4, 4), at=(10, 2, 3), pivot=(1, 1, 1), parent=0)
    # Local triangle spanning [0..3, 0..2, 0..2] cells -> [0..0.6, 0..0.4, 0..0.4] m
    # World span: [1.8..2.4, 0.2..0.6, 0.4..0.8] m
    seg.parts[("gun_pod", 1, 4)] = [
        [
            (((0, 0, 0), (3, 0, 0), (3, 2, 2)), (0, 0, 1)),
        ]
    ]
    return m
'''

_STUB_LANCES_PY = '''"""Multi-kind module: LightningTank and EidolonTank."""

from foundry.form import Model


def build(kind):
    if kind not in ("LightningTank", "EidolonTank"):
        raise ValueError(f"unexpected kind {kind!r}")
    m = Model(kind, size=(8, 6, 6), mm=200, core=(1, 1, 1, 2), split=0)
    # Rotated child frame (+90 deg yaw: 16384 binary turns)
    seg = m.segment(
        "emitter",
        size=(4, 4, 4),
        at=(5, 0, 0),
        pivot=(0, 0, 0),
        parent=0,
        rot=(0, 16384, 0),
    )
    m.parts[("chassis", 1, 1)] = [
        [
            (((0, 0, 0), (4, 0, 0), (4, 3, 2)), (0, 1, 0)),
        ]
    ]
    # Local point (2, 1, 0) cells = (0.4, 0.2, 0.0) m -> rotated (0.0, 0.2, -0.4) + (1.0, 0.0, 0.0)
    seg.parts[("emitter", 1, 4)] = [
        [
            (((0, 0, 0), (2, 0, 0), (2, 1, 0)), (0, 0, 1)),
        ]
    ]
    return m
'''

_STUB_SPIDER_POISON_PY = '''"""Poison art module that must never be imported unless Spider is requested."""

raise RuntimeError("unrelated art module spider was imported")
'''

_STUB_STRIDER_FAIL_PY = '''"""Art module that fails at build time for error-path tests."""


def build():
    raise ValueError("synthetic strider build failure")
'''

_STUB_DRONE_PY = '''"""Single-kind multi-form module: SkobaDrone (open, compact, cargo)."""

from foundry.form import Model


def build(form=0):
    m = Model("SkobaDrone", size=(8, 6, 6), mm=200, core=(2, 2, 2, 2), split=0)
    if form == 0:
        m.add_member("arms")
        m.parts[("chassis", 1, 1)] = [
            [
                (((0, 0, 0), (8, 0, 0), (8, 4, 6), (0, 4, 6)), (0, 1, 0)),
            ]
        ]
    elif form == 1:
        m.add_member("arms_folded")
        m.parts[("chassis", 1, 1)] = [
            [
                (((1, 0, 1), (7, 0, 1), (7, 5, 5), (1, 5, 5)), (0, 1, 0)),
            ]
        ]
    elif form == 2:
        m.add_member("cargo_pod")
        m.parts[("chassis", 1, 1)] = [
            [
                (((0, 0, 0), (8, 0, 0), (8, 6, 6), (0, 6, 6)), (0, 1, 0)),
            ]
        ]
    else:
        raise ValueError(f"unexpected drone form {form!r}")
    return m
'''


def _write_stub_package(
    root: Path,
    *,
    tank_source: str = _STUB_TANK_PY,
    drone_source: str = _STUB_DRONE_PY,
) -> Path:
    pkg = root / "foundry"
    pkg.mkdir(parents=True, exist_ok=True)
    (pkg / "__init__.py").write_text("", encoding="utf-8")
    (pkg / "form.py").write_text(_STUB_FORM_PY, encoding="utf-8")
    (pkg / "source.py").write_text(_STUB_SOURCE_PY, encoding="utf-8")
    (pkg / "bake.py").write_text(_STUB_BAKE_PY, encoding="utf-8")
    (pkg / "tank.py").write_text(tank_source, encoding="utf-8")
    (pkg / "lances.py").write_text(_STUB_LANCES_PY, encoding="utf-8")
    (pkg / "drone.py").write_text(drone_source, encoding="utf-8")
    (pkg / "spider.py").write_text(_STUB_SPIDER_POISON_PY, encoding="utf-8")
    (pkg / "strider.py").write_text(_STUB_STRIDER_FAIL_PY, encoding="utf-8")
    return pkg


@contextlib.contextmanager
def _use_stub_foundry(root: Path):
    saved_path = list(sys.path)
    saved_modules = {
        name: mod
        for name, mod in list(sys.modules.items())
        if name == "foundry" or name.startswith("foundry.")
    }
    for name in list(saved_modules):
        sys.modules.pop(name, None)
    sys.path.insert(0, str(root))
    try:
        yield
    finally:
        for name in [
            n
            for n in list(sys.modules)
            if n == "foundry" or n.startswith("foundry.")
        ]:
            sys.modules.pop(name, None)
        sys.modules.update(saved_modules)
        sys.path[:] = saved_path


class FoundryFleetTests(unittest.TestCase):
    def test_registry_exact_and_case_sensitive(self) -> None:
        self.assertEqual(len(foundry_fleet.REGISTRY), 22)
        self.assertEqual(len(foundry_fleet.CANONICAL_KINDS), 35)
        self.assertEqual(
            len(set(foundry_fleet.CANONICAL_KINDS)),
            len(foundry_fleet.CANONICAL_KINDS),
        )
        self.assertEqual(foundry_fleet.resolve_kinds(None), list(foundry_fleet.CANONICAL_KINDS))
        self.assertEqual(
            foundry_fleet.resolve_kinds(["Spider", "Tank", "Spider"]),
            ["Spider", "Tank"],
        )
        with self.assertRaises(ValueError):
            foundry_fleet.resolve_kinds(["tank"])
        with self.assertRaises(ValueError):
            foundry_fleet.resolve_kinds(["NonExistentUnit"])

    def test_compile_subset_lazy_import_envelope_and_canonical_catalog(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_stub_package(root)
            out_dir = root / "out"

            with _use_stub_foundry(root):
                # Build in reverse order to confirm catalog.in uses canonical order.
                result = foundry_fleet.run_fleet(
                    ["LightningTank", "Tank"],
                    out_dir=out_dir,
                    threshold=0.2,
                    jobs=1,
                )
                self.assertNotIn("foundry.spider", sys.modules)

            self.assertEqual(result.exit_code, 0)
            self.assertEqual(result.catalog_kinds, ("Tank", "LightningTank"))
            catalog = (out_dir / "catalog.in").read_text(encoding="utf-8")
            self.assertEqual(catalog, "foundry_models!(Tank, LightningTank)\n")

            tank_stats = json.loads((out_dir / "Tank" / "stats.json").read_text(encoding="utf-8"))
            self.assertEqual(tank_stats["kind"], "Tank")
            self.assertEqual(tank_stats["mm"], 200)
            self.assertEqual(tank_stats["envelope_m"]["min"], [0.0, 0.0, 0.0])
            self.assertEqual(tank_stats["envelope_m"]["max"], [2.4, 0.8, 0.8])
            self.assertEqual(tank_stats["envelope_m"]["size"], [2.4, 0.8, 0.8])
            self.assertEqual(tank_stats["geometry"], {"frames": 2, "solids": 2, "triangles": 3})
            self.assertEqual(
                tank_stats["semantic_members"]["all"],
                ["chassis", "turret", "tracks", "gun_pod"],
            )
            self.assertEqual(tank_stats["compile"]["threshold"], 0.2)

            lance_stats = json.loads(
                (out_dir / "LightningTank" / "stats.json").read_text(encoding="utf-8")
            )
            self.assertEqual(lance_stats["envelope_m"]["min"], [0.0, 0.0, -0.4])
            self.assertEqual(lance_stats["envelope_m"]["max"], [1.0, 0.6, 0.4])

    def test_verify_deterministic_and_detects_drift(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_stub_package(root)
            out_dir = root / "out"

            with _use_stub_foundry(root):
                build_res = foundry_fleet.run_fleet(["Tank"], out_dir=out_dir)
                self.assertEqual(build_res.exit_code, 0)

                verify_ok = foundry_fleet.run_fleet(["Tank"], out_dir=out_dir, verify=True)
                self.assertEqual(verify_ok.exit_code, 0)
                self.assertEqual(verify_ok.outcomes[0].action, "verified")

                # Mutate model.vxm and confirm verify catches mismatch without rewriting.
                vxm_path = out_dir / "Tank" / "model.vxm"
                original_vxm = vxm_path.read_bytes()
                tampered_vxm = original_vxm[:-1] + bytes([original_vxm[-1] ^ 0xFF])
                vxm_path.write_bytes(tampered_vxm)

                verify_bad = foundry_fleet.run_fleet(["Tank"], out_dir=out_dir, verify=True)
                self.assertEqual(verify_bad.exit_code, 1)
                self.assertFalse(verify_bad.outcomes[0].ok)
                self.assertIn("model.vxm", verify_bad.outcomes[0].error or "")
                self.assertEqual(vxm_path.read_bytes(), tampered_vxm)

                # Restore vxm and tamper catalog.in.
                vxm_path.write_bytes(original_vxm)
                (out_dir / "catalog.in").write_text("foundry_models!()\n", encoding="utf-8")
                verify_cat_bad = foundry_fleet.run_fleet(["Tank"], out_dir=out_dir, verify=True)
                self.assertEqual(verify_cat_bad.exit_code, 1)
                self.assertIsNotNone(verify_cat_bad.catalog_error)

    def test_failure_preserves_previous_dir_and_keep_going(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_stub_package(root)
            out_dir = root / "out"

            with _use_stub_foundry(root):
                ok_res = foundry_fleet.run_fleet(["Tank"], out_dir=out_dir)
                self.assertEqual(ok_res.exit_code, 0)

            marker = out_dir / "Tank" / "keep.txt"
            marker.write_text("do-not-delete", encoding="utf-8")
            prev_body = (out_dir / "Tank" / "body.json").read_bytes()

            # Replace tank module with failing implementation and ensure dir is intact.
            _write_stub_package(
                root,
                tank_source='def build():\n    raise RuntimeError("tank broken")\n',
            )
            with _use_stub_foundry(root):
                fail_res = foundry_fleet.run_fleet(["Tank"], out_dir=out_dir)
            self.assertEqual(fail_res.exit_code, 1)
            self.assertTrue(marker.is_file())
            self.assertEqual((out_dir / "Tank" / "body.json").read_bytes(), prev_body)
            self.assertEqual(
                (out_dir / "catalog.in").read_text(encoding="utf-8"),
                "foundry_models!(Tank)\n",
            )

            # Test fail-fast vs --keep-going across Strider (fails) + LightningTank (succeeds).
            _write_stub_package(root)
            out_fast = root / "out_fast"
            with _use_stub_foundry(root):
                fast_res = foundry_fleet.run_fleet(
                    ["Strider", "LightningTank"], out_dir=out_fast, keep_going=False
                )
            self.assertEqual(fast_res.exit_code, 1)
            self.assertEqual([o.kind for o in fast_res.outcomes], ["Strider"])
            self.assertFalse((out_fast / "LightningTank").exists())

            out_keep = root / "out_keep"
            with _use_stub_foundry(root):
                keep_res = foundry_fleet.run_fleet(
                    ["Strider", "LightningTank"], out_dir=out_keep, keep_going=True
                )
            self.assertEqual(keep_res.exit_code, 1)
            self.assertEqual([o.kind for o in keep_res.outcomes], ["Strider", "LightningTank"])
            self.assertFalse(keep_res.outcomes[0].ok)
            self.assertIn("synthetic strider build failure", keep_res.outcomes[0].error or "")
            self.assertTrue(keep_res.outcomes[1].ok)
            self.assertEqual(
                (out_keep / "catalog.in").read_text(encoding="utf-8"),
                "foundry_models!(LightningTank)\n",
            )

    def test_from_glb_read_only_and_same_path(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_stub_package(root)
            out_dir = root / "out"
            mesh_dir = root / "meshes"
            mesh_dir.mkdir()

            with _use_stub_foundry(root):
                model = foundry_fleet.load_model("Tank")
                import foundry.source as stub_source

                raw_glb = stub_source.export(model)

            user_glb = mesh_dir / "Tank.glb"
            user_glb.write_bytes(raw_glb)
            os.chmod(user_glb, stat.S_IREAD)
            try:
                # Overwrite source.export to fail if called during --from-glb.
                (root / "foundry" / "source.py").write_text(
                    _STUB_SOURCE_PY
                    + '\ndef export(model):\n    raise AssertionError("export must not be called")\n',
                    encoding="utf-8",
                )
                with _use_stub_foundry(root):
                    res = foundry_fleet.run_fleet(
                        ["Tank"], out_dir=out_dir, from_glb=mesh_dir
                    )
                self.assertEqual(res.exit_code, 0)
                stats = json.loads((out_dir / "Tank" / "stats.json").read_text(encoding="utf-8"))
                self.assertEqual(stats["source"], "from_glb")
                self.assertEqual((out_dir / "Tank" / "model.glb").read_bytes(), raw_glb)

                # Also test in-place read-only GLB inside out_dir/Tank/model.glb.
                dst_glb = out_dir / "Tank" / "model.glb"
                os.chmod(dst_glb, stat.S_IREAD)
                try:
                    with _use_stub_foundry(root):
                        res_same = foundry_fleet.run_fleet(
                            ["Tank"], out_dir=out_dir, from_glb=out_dir
                        )
                    self.assertEqual(res_same.exit_code, 0)
                finally:
                    os.chmod(dst_glb, stat.S_IWRITE | stat.S_IREAD)
            finally:
                os.chmod(user_glb, stat.S_IWRITE | stat.S_IREAD)

    def test_external_packs_are_verified_and_cannot_be_pruned(self):
        result = foundry_fleet.run_fleet(None, registry_only=True, verify=True)
        self.assertEqual(result.catalog_kinds, foundry_fleet.CANONICAL_KINDS)
        self.assertEqual(result.exit_code, 0)
        with tempfile.TemporaryDirectory() as tmp:
            catalog = Path(tmp) / "catalog.in"
            original = foundry_fleet.render_catalog(foundry_fleet.CANONICAL_KINDS)
            catalog.write_text(original)
            for registry in (True, False):
                failed = foundry_fleet.run_fleet(["NimbusT4"], out_dir=Path(tmp), registry_only=registry)
                self.assertEqual(failed.exit_code, 1)
                self.assertEqual(catalog.read_text(), original)

    def test_registry_only_validates_without_recompiling(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_stub_package(root)
            out_dir = root / "out"

            with _use_stub_foundry(root):
                build_res = foundry_fleet.run_fleet(["Tank", "EidolonTank"], out_dir=out_dir)
                self.assertEqual(build_res.exit_code, 0)

            (out_dir / "catalog.in").unlink()

            # Replace tank.py with a poison module to prove --registry-only never imports art.
            _write_stub_package(
                root,
                tank_source='raise RuntimeError("tank should not be imported in registry-only")\n',
            )
            with _use_stub_foundry(root):
                reg_res = foundry_fleet.run_fleet(
                    None, out_dir=out_dir, registry_only=True
                )
            self.assertEqual(reg_res.exit_code, 0)
            self.assertEqual(reg_res.catalog_kinds, ("Tank", "EidolonTank"))
            self.assertEqual(
                (out_dir / "catalog.in").read_text(encoding="utf-8"),
                "foundry_models!(Tank, EidolonTank)\n",
            )

            # Corrupt EidolonTank's body.json and confirm --registry-only rejects it.
            (out_dir / "EidolonTank" / "body.json").write_text("{}", encoding="utf-8")
            with _use_stub_foundry(root):
                bad_reg = foundry_fleet.run_fleet(
                    None, out_dir=out_dir, registry_only=True
                )
            self.assertEqual(bad_reg.exit_code, 1)
            self.assertEqual(bad_reg.catalog_kinds, ("Tank",))
            self.assertEqual(
                (out_dir / "catalog.in").read_text(encoding="utf-8"),
                "foundry_models!(Tank)\n",
            )

            # Verify-only check on catalog now passes for the valid subset? No, corrupted dir still fails exit code.
            with _use_stub_foundry(root):
                verify_reg = foundry_fleet.run_fleet(
                    ["Tank"], out_dir=out_dir, registry_only=True, verify=True
                )
            self.assertEqual(verify_reg.exit_code, 0)

    def test_cli_jobs_bounds_and_multiprocess_execution(self) -> None:
        parser = foundry_fleet.build_parser()
        self.assertEqual(parser.parse_args(["--jobs", "9"]).jobs, foundry_fleet.MAX_JOBS)
        with contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit):
                parser.parse_args(["--jobs", "0"])

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_stub_package(root)
            out_dir = root / "out"
            driver_code = (
                "import sys; "
                f"sys.path.insert(0, {str(root)!r}); "
                f"sys.path.append({_SCRIPTS_DIR!r}); "
                "import foundry_fleet; "
                f"raise SystemExit(foundry_fleet.main(['Tank', 'LightningTank', 'EidolonTank', "
                f"'--out', {str(out_dir)!r}, '--jobs', '2']))"
            )
            proc = subprocess.run(
                [sys.executable, "-c", driver_code],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=proc.stderr + proc.stdout)
            self.assertEqual(
                (out_dir / "catalog.in").read_text(encoding="utf-8"),
                "foundry_models!(Tank, LightningTank, EidolonTank)\n",
            )

    def test_body_and_vxm_validation_rejects_malformed_data(self) -> None:
        cells = bytearray(4 * 4 * 4)
        cells[(1 * 4 + 1) * 4 + 1] = (5 << 4) | 2
        valid_body = {
            "kind": "Tank",
            "mm": 200,
            "core": [1, 1, 1, 1],
            "split": 2,
            "fuel": [0, 0, 0],
            "wheel_radius": 0,
            "rear_trailer": False,
            "frames": [
                {
                    "size": [4, 4, 4],
                    "cells": cells.hex(),
                    "owners": "00",
                    "names": ["chassis"],
                    "pins": [[[1, 1, 1], 1]],
                    "retention": [],
                    "drive": [],
                    "release": True,
                    "barrels": [[[0, 1, 1], [4, 2, 2], 0]],
                    "attach": None,
                }
            ],
            "legs": [],
        }
        foundry_fleet.validate_body_json(valid_body, expected_kind="Tank")

        valid_vxm = b"VXM1" + struct.pack("<HBB", 200, 2, 1) + bytes([4, 4, 4]) + b"\x01\x02"
        foundry_fleet.validate_vxm_bytes(valid_vxm, valid_body)

        bad_magic = b"VXA1" + valid_vxm[4:]
        with self.assertRaises(ValueError):
            foundry_fleet.validate_vxm_bytes(bad_magic, valid_body)

        bad_core_cells = bytearray(4 * 4 * 4)
        bad_core_cells[(1 * 4 + 1) * 4 + 1] = (1 << 4) | 1
        bad_body = json.loads(json.dumps(valid_body))
        bad_body["frames"][0]["cells"] = bad_core_cells.hex()
        with self.assertRaises(ValueError):
            foundry_fleet.validate_body_json(bad_body, expected_kind="Tank")

        bad_leg_body = json.loads(json.dumps(valid_body))
        bad_leg_body["legs"] = [
            {
                "hip": [0, 0, 0],
                "knee": [1, 0, 0],
                "ankle": [2, 0, 0],
                "thigh": 1,
                "shin": 1,
                "foot": None,
                "support": 1,
                "knee_ball": None,
                "ankle_ball": None,
                "phase": 100,
            }
        ]
        with self.assertRaises(ValueError):
            foundry_fleet.validate_body_json(bad_leg_body, expected_kind="Tank")

    def test_drone_multi_form_compile_verify_and_from_glb(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_stub_package(root)
            out_dir = root / "out"

            with _use_stub_foundry(root):
                self.assertEqual(foundry_fleet.load_model("SkobaDrone").kind, "SkobaDrone")
                self.assertEqual(
                    foundry_fleet.load_model("SkobaDrone", form=1).names,
                    ["chassis", "arms_folded"],
                )
                with self.assertRaises(ValueError):
                    foundry_fleet.load_model("SkobaDrone", form=3)
                with self.assertRaises(ValueError):
                    foundry_fleet.load_model("Tank", form=0)

                result = foundry_fleet.run_fleet(
                    ["SkobaDrone"], out_dir=out_dir, threshold=0.2, jobs=1
                )
                self.assertNotIn("foundry.spider", sys.modules)

            self.assertEqual(result.exit_code, 0)
            self.assertEqual(result.catalog_kinds, ("SkobaDrone",))
            self.assertEqual(
                (out_dir / "catalog.in").read_text(encoding="utf-8"),
                "foundry_models!(SkobaDrone)\n",
            )
            self.assertEqual(result.outcomes[0].envelope_size_m, (1.6, 0.8, 1.2))
            self.assertEqual(result.outcomes[0].solids, 3)
            self.assertEqual(result.outcomes[0].triangles, 6)

            expected_envelopes = {
                None: [1.6, 0.8, 1.2],
                "compact": [1.2, 1.0, 0.8],
                "cargo": [1.6, 1.2, 1.2],
            }
            glb_blobs: list[bytes] = []
            for subdir, exp_size in expected_envelopes.items():
                form_dir = (
                    out_dir / "SkobaDrone"
                    if subdir is None
                    else out_dir / "SkobaDrone" / subdir
                )
                for filename in foundry_fleet.ARTIFACT_FILENAMES:
                    self.assertTrue((form_dir / filename).is_file())
                body = json.loads((form_dir / "body.json").read_text(encoding="utf-8"))
                self.assertEqual(body["kind"], "SkobaDrone")
                self.assertEqual(body["mm"], 200)
                self.assertEqual(body["core"], [2, 2, 2, 2])
                self.assertEqual(len(body["frames"]), 1)
                self.assertEqual(body["frames"][0]["size"], [8, 6, 6])
                stats = json.loads((form_dir / "stats.json").read_text(encoding="utf-8"))
                self.assertEqual(stats["kind"], "SkobaDrone")
                self.assertEqual(stats["envelope_m"]["size"], exp_size)
                glb_blobs.append((form_dir / "model.glb").read_bytes())

            self.assertEqual(len(set(glb_blobs)), 3)

            with _use_stub_foundry(root):
                verify_ok = foundry_fleet.run_fleet(
                    ["SkobaDrone"], out_dir=out_dir, threshold=0.2, verify=True
                )
            self.assertEqual(verify_ok.exit_code, 0)
            self.assertEqual(verify_ok.outcomes[0].action, "verified")

            compact_vxm = out_dir / "SkobaDrone" / "compact" / "model.vxm"
            original_vxm = compact_vxm.read_bytes()
            tampered_vxm = original_vxm[:-1] + bytes([original_vxm[-1] ^ 0xFF])
            compact_vxm.write_bytes(tampered_vxm)
            with _use_stub_foundry(root):
                verify_bad = foundry_fleet.run_fleet(
                    ["SkobaDrone"], out_dir=out_dir, threshold=0.2, verify=True
                )
            self.assertEqual(verify_bad.exit_code, 1)
            self.assertFalse(verify_bad.outcomes[0].ok)
            self.assertIn("compact/model.vxm", verify_bad.outcomes[0].error or "")
            self.assertEqual(compact_vxm.read_bytes(), tampered_vxm)
            compact_vxm.write_bytes(original_vxm)

            # In-place read-only --from-glb across all 3 forms without calling export.
            (root / "foundry" / "source.py").write_text(
                _STUB_SOURCE_PY
                + '\ndef export(model):\n    raise AssertionError("export must not be called")\n',
                encoding="utf-8",
            )
            glb_paths = [
                out_dir / "SkobaDrone" / "model.glb",
                out_dir / "SkobaDrone" / "compact" / "model.glb",
                out_dir / "SkobaDrone" / "cargo" / "model.glb",
            ]
            for glb_path in glb_paths:
                os.chmod(glb_path, stat.S_IREAD)
            try:
                with _use_stub_foundry(root):
                    res_glb = foundry_fleet.run_fleet(
                        ["SkobaDrone"], out_dir=out_dir, from_glb=out_dir
                    )
                self.assertEqual(res_glb.exit_code, 0)
                for glb_path, expected_blob in zip(glb_paths, glb_blobs):
                    self.assertEqual(glb_path.read_bytes(), expected_blob)
                    stats = json.loads(
                        (glb_path.parent / "stats.json").read_text(encoding="utf-8")
                    )
                    self.assertEqual(stats["source"], "from_glb")
            finally:
                for glb_path in glb_paths:
                    os.chmod(glb_path, stat.S_IWRITE | stat.S_IREAD)

    def test_drone_invalid_form_set_rejected_without_creating_or_cataloging(self) -> None:
        invalid_cases = [
            (
                "mm_mismatch",
                "mm",
                """from foundry.form import Model
def build(form=0):
    mm = 250 if form == 1 else 200
    m = Model("SkobaDrone", size=(8, 6, 6), mm=mm, core=(2, 2, 2, 2), split=0)
    m.parts[("chassis", 1, 1)] = [[(((0, 0, 0), (4, 0, 0), (4, 3, 3)), (0, 1, 0))]]
    return m
""",
            ),
            (
                "size_mismatch",
                "size",
                """from foundry.form import Model
def build(form=0):
    size = (8, 6, 5) if form == 1 else (8, 6, 6)
    m = Model("SkobaDrone", size=size, mm=200, core=(2, 2, 2, 2), split=0)
    m.parts[("chassis", 1, 1)] = [[(((0, 0, 0), (4, 0, 0), (4, 3, 3)), (0, 1, 0))]]
    return m
""",
            ),
            (
                "core_mismatch",
                "core",
                """from foundry.form import Model
def build(form=0):
    core = (1, 2, 2, 2) if form == 2 else (2, 2, 2, 2)
    m = Model("SkobaDrone", size=(8, 6, 6), mm=200, core=core, split=0)
    m.parts[("chassis", 1, 1)] = [[(((0, 0, 0), (4, 0, 0), (4, 3, 3)), (0, 1, 0))]]
    return m
""",
            ),
            (
                "base_segment",
                "segments",
                """from foundry.form import Model
def build(form=0):
    m = Model("SkobaDrone", size=(8, 6, 6), mm=200, core=(2, 2, 2, 2), split=0)
    m.parts[("chassis", 1, 1)] = [[(((0, 0, 0), (4, 0, 0), (4, 3, 3)), (0, 1, 0))]]
    if form == 0:
        seg = m.segment("pod", size=(2, 2, 2), at=(4, 2, 2), pivot=(0, 0, 0))
        seg.parts[("pod", 1, 4)] = [[(((0, 0, 0), (2, 0, 0), (2, 2, 1)), (0, 1, 0))]]
    return m
""",
            ),
            (
                "extra_segment",
                "segments",
                """from foundry.form import Model
def build(form=0):
    m = Model("SkobaDrone", size=(8, 6, 6), mm=200, core=(2, 2, 2, 2), split=0)
    m.parts[("chassis", 1, 1)] = [[(((0, 0, 0), (4, 0, 0), (4, 3, 3)), (0, 1, 0))]]
    if form == 2:
        seg = m.segment("pod", size=(2, 2, 2), at=(4, 2, 2), pivot=(0, 0, 0))
        seg.parts[("pod", 1, 4)] = [[(((0, 0, 0), (2, 0, 0), (2, 2, 1)), (0, 1, 0))]]
    return m
""",
            ),
            (
                "cargo_build_error",
                "cargo pose failed",
                """from foundry.form import Model
def build(form=0):
    if form == 2:
        raise RuntimeError("cargo pose failed")
    m = Model("SkobaDrone", size=(8, 6, 6), mm=200, core=(2, 2, 2, 2), split=0)
    m.parts[("chassis", 1, 1)] = [[(((0, 0, 0), (4, 0, 0), (4, 3, 3)), (0, 1, 0))]]
    return m
""",
            ),
        ]

        for case_name, expected_msg, bad_drone_src in invalid_cases:
            with self.subTest(case=case_name):
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    _write_stub_package(root, drone_source=bad_drone_src)
                    out_dir = root / "out"

                    with _use_stub_foundry(root):
                        self.assertEqual(
                            foundry_fleet.run_fleet(["Tank"], out_dir=out_dir).exit_code,
                            0,
                        )
                        fail_res = foundry_fleet.run_fleet(
                            ["SkobaDrone"], out_dir=out_dir
                        )

                    self.assertEqual(fail_res.exit_code, 1)
                    self.assertFalse(fail_res.outcomes[0].ok)
                    self.assertIn(expected_msg, fail_res.outcomes[0].error or "")
                    self.assertFalse((out_dir / "SkobaDrone").exists())
                    self.assertEqual(fail_res.catalog_kinds, ("Tank",))
                    self.assertEqual(
                        (out_dir / "catalog.in").read_text(encoding="utf-8"),
                        "foundry_models!(Tank)\n",
                    )

        # Invalid rebuild must preserve existing valid SkobaDrone directories.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_stub_package(root)
            out_dir = root / "out"
            with _use_stub_foundry(root):
                self.assertEqual(
                    foundry_fleet.run_fleet(["SkobaDrone"], out_dir=out_dir).exit_code,
                    0,
                )

            form_dirs = [
                out_dir / "SkobaDrone",
                out_dir / "SkobaDrone" / "compact",
                out_dir / "SkobaDrone" / "cargo",
            ]
            saved_bodies = [
                (d / "body.json").read_bytes() for d in form_dirs
            ]
            for d in form_dirs:
                (d / "keep.txt").write_text("keep", encoding="utf-8")

            _write_stub_package(root, drone_source=invalid_cases[2][2])
            with _use_stub_foundry(root):
                rebuild_fail = foundry_fleet.run_fleet(["SkobaDrone"], out_dir=out_dir)
            self.assertEqual(rebuild_fail.exit_code, 1)
            for d, prev_body in zip(form_dirs, saved_bodies):
                self.assertTrue((d / "keep.txt").is_file())
                self.assertEqual((d / "body.json").read_bytes(), prev_body)
            self.assertEqual(
                (out_dir / "catalog.in").read_text(encoding="utf-8"),
                "foundry_models!(SkobaDrone)\n",
            )

    def test_drone_registry_only_validates_all_forms_and_invariants(self) -> None:
        def write_individually_valid_form(
            root: Path, target_dir: Path, *, mm: int, size: tuple[int, int, int], core: tuple[int, int, int, int], add_segment: bool = False
        ) -> None:
            with _use_stub_foundry(root):
                from foundry.form import Model
                import foundry.bake as stub_bake
                import foundry.source as stub_source

                m = Model("SkobaDrone", size=size, mm=mm, core=core, split=0)
                m.parts[("chassis", 1, 1)] = [
                    [(((0, 0, 0), (4, 0, 0), (4, 3, 3)), (0, 1, 0))]
                ]
                if add_segment:
                    seg = m.segment("pod", size=(2, 2, 2), at=(4, 2, 2), pivot=(0, 0, 0))
                    seg.parts[("pod", 1, 4)] = [
                        [(((0, 0, 0), (2, 0, 0), (2, 2, 1)), (0, 1, 0))]
                    ]
                raw_glb = stub_source.export(m)
                body_dict, vxm_raw, compile_stats = stub_bake.compile_model(
                    m, raw_glb, threshold=foundry_fleet.DEFAULT_THRESHOLD
                )
                body_bytes = foundry_fleet.serialize_body_json(body_dict)
                vxm_bytes = bytes(vxm_raw)
                stats_dict = foundry_fleet.build_stats(
                    m,
                    body_dict,
                    raw_glb,
                    body_bytes,
                    vxm_bytes,
                    compile_stats,
                    threshold=foundry_fleet.DEFAULT_THRESHOLD,
                    source_mode="authored",
                )
                stats_bytes = foundry_fleet.serialize_stats_json(stats_dict)
            target_dir.mkdir(parents=True, exist_ok=True)
            (target_dir / "model.glb").write_bytes(raw_glb)
            (target_dir / "body.json").write_bytes(body_bytes)
            (target_dir / "model.vxm").write_bytes(vxm_bytes)
            (target_dir / "stats.json").write_bytes(stats_bytes)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_stub_package(root)
            out_dir = root / "out"

            with _use_stub_foundry(root):
                self.assertEqual(
                    foundry_fleet.run_fleet(["Tank", "SkobaDrone"], out_dir=out_dir).exit_code,
                    0,
                )

            (out_dir / "catalog.in").unlink()
            poison = 'raise RuntimeError("drone should not be imported in registry-only")\n'
            _write_stub_package(root, drone_source=poison)

            with _use_stub_foundry(root):
                reg_ok = foundry_fleet.run_fleet(None, out_dir=out_dir, registry_only=True)
                verify_ok = foundry_fleet.run_fleet(
                    ["SkobaDrone"], out_dir=out_dir, registry_only=True, verify=True
                )
            self.assertEqual(reg_ok.exit_code, 0)
            self.assertEqual(reg_ok.catalog_kinds, ("Tank", "SkobaDrone"))
            self.assertEqual(verify_ok.exit_code, 0)

            # Missing artifact in cargo/ rejects the entire SkobaDrone set.
            cargo_vxm = out_dir / "SkobaDrone" / "cargo" / "model.vxm"
            saved_cargo_vxm = cargo_vxm.read_bytes()
            cargo_vxm.unlink()
            with _use_stub_foundry(root):
                missing_res = foundry_fleet.run_fleet(
                    None, out_dir=out_dir, registry_only=True
                )
            self.assertEqual(missing_res.exit_code, 1)
            self.assertEqual(missing_res.catalog_kinds, ("Tank",))
            self.assertEqual(
                (out_dir / "catalog.in").read_text(encoding="utf-8"),
                "foundry_models!(Tank)\n",
            )
            cargo_vxm.write_bytes(saved_cargo_vxm)

            # Missing compact/ directory rejects SkobaDrone.
            compact_dir = out_dir / "SkobaDrone" / "compact"
            saved_compact = {
                name: (compact_dir / name).read_bytes()
                for name in foundry_fleet.ARTIFACT_FILENAMES
            }
            shutil.rmtree(compact_dir)
            with _use_stub_foundry(root):
                no_compact = foundry_fleet.run_fleet(
                    None, out_dir=out_dir, registry_only=True
                )
            self.assertEqual(no_compact.exit_code, 1)
            self.assertEqual(no_compact.catalog_kinds, ("Tank",))
            compact_dir.mkdir()
            for name, blob in saved_compact.items():
                (compact_dir / name).write_bytes(blob)

            # Cross-form mismatches with individually valid artifacts on disk.
            disk_mismatch_cases = [
                ("mm", compact_dir, {"mm": 250, "size": (8, 6, 6), "core": (2, 2, 2, 2)}),
                ("size", compact_dir, {"mm": 200, "size": (8, 6, 5), "core": (2, 2, 2, 2)}),
                (
                    "core",
                    out_dir / "SkobaDrone" / "cargo",
                    {"mm": 200, "size": (8, 6, 6), "core": (1, 2, 2, 2)},
                ),
                (
                    "segments",
                    out_dir / "SkobaDrone" / "cargo",
                    {
                        "mm": 200,
                        "size": (8, 6, 6),
                        "core": (2, 2, 2, 2),
                        "add_segment": True,
                    },
                ),
            ]
            for expected_msg, target_dir, kwargs in disk_mismatch_cases:
                with self.subTest(disk_mismatch=expected_msg):
                    backup = {
                        name: (target_dir / name).read_bytes()
                        for name in foundry_fleet.ARTIFACT_FILENAMES
                    }
                    try:
                        write_individually_valid_form(root, target_dir, **kwargs)
                        with _use_stub_foundry(root):
                            bad_reg = foundry_fleet.run_fleet(
                                ["SkobaDrone"], out_dir=out_dir, registry_only=True
                            )
                        self.assertEqual(bad_reg.exit_code, 1)
                        self.assertFalse(bad_reg.outcomes[0].ok)
                        self.assertIn(expected_msg, bad_reg.outcomes[0].error or "")
                        self.assertEqual(bad_reg.catalog_kinds, ("Tank",))
                        self.assertEqual(
                            (out_dir / "catalog.in").read_text(encoding="utf-8"),
                            "foundry_models!(Tank)\n",
                        )
                    finally:
                        for name, blob in backup.items():
                            (target_dir / name).write_bytes(blob)


if __name__ == "__main__":
    unittest.main()
