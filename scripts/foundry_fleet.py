"""Deterministic CLI and import driver for compiling original foundry units.

Owns the canonical unit registry, lazy selective art imports, read-only mesh
ingestion, schema and VXM1 validation, per-file atomic updates without
directory deletion, bounded multi-process compilation, and catalog generation.
"""

from __future__ import annotations

import argparse
from concurrent.futures import FIRST_COMPLETED, Future, ProcessPoolExecutor, wait
from dataclasses import dataclass
import hashlib
import importlib
import json
import math
import os
from pathlib import Path
import struct
import sys
import tempfile
import traceback
from typing import Any, Iterator, Sequence


_SCRIPTS_DIR = str(Path(__file__).resolve().parent)
if _SCRIPTS_DIR not in sys.path:
    sys.path.append(_SCRIPTS_DIR)

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT_DIR = REPO_ROOT / "data" / "asset-studio" / "foundry"
DEFAULT_THRESHOLD = 0.18
MIN_JOBS = 1
MAX_JOBS = 3
CATALOG_FILENAME = "catalog.in"
ARTIFACT_FILENAMES = ("model.glb", "body.json", "model.vxm", "stats.json")

REGISTRY: dict[str, list[str]] = {
    "tank": ["Tank"],
    "lances": ["LightningTank", "EidolonTank"],
    "howitzers": ["Artillery", "ArtilleryT2"],
    "strider": ["Strider"],
    "spider": ["Spider"],
    "walker": ["Walker04"],
    "commander": ["Commander"],
    "razlom": ["RazlomT3"],
    "arcs": ["PryahaT4", "KupelT4"],
    "crawler": ["Crawler"],
    "drone": ["SkobaDrone"],
    "turrets": ["TurretT1", "TurretT2"],
    "bastions": ["ArtilleryTurretT2", "ArtilleryTurretT3"],
    "docks": ["KilFactoryT1", "KilFactoryT2", "KilFactoryT3", "KilFactoryT4"],
    "current": ["PowerPlantT1", "PowerPlantT2"],
    "fusion": ["PowerPlantT3"],
    "base": ["Base"],
    "depot": ["GrebenStorage"],
    "silo": ["NuclearSilo"],
    "meridian_rover": ["Meridian"],
    "fumarole": ["Fumarole"],
    "iris": ["Iris"],
}

EXTERNAL_VXM2_KINDS = ("EclipseT1", "AegisVortexT1", "BehemothT3", "NimbusT4")
REMASTERED = ("EidolonTank", "Tank", "Base", "Artillery", "TurretT1", "TurretT2",
              "PowerPlantT1", "KilFactoryT1", "LightningTank")


def _published_vxm2(root: Path, kind: str) -> bool:
    # Keep the original module registry/order and legacy builds in scratch directories.
    if kind in EXTERNAL_VXM2_KINDS or (kind in REMASTERED and root.resolve() == DEFAULT_OUT_DIR.resolve()):
        return True
    path = root / kind / "model.vxm"
    if path.is_file():
        with path.open("rb") as stream:
            return stream.read(4) == b"VXM2"
    return False


CANONICAL_KINDS: tuple[str, ...] = tuple(
    kind for kinds in REGISTRY.values() for kind in kinds
) + EXTERNAL_VXM2_KINDS
KIND_TO_MODULE: dict[str, str] = {
    kind: module_name
    for module_name, kinds in REGISTRY.items()
    for kind in kinds
}
KIND_RANK: dict[str, int] = {
    kind: index for index, kind in enumerate(CANONICAL_KINDS)
}
KIND_FORMS: dict[str, tuple[tuple[int, str | None], ...]] = {
    "SkobaDrone": (
        (0, None),
        (1, "compact"),
        (2, "cargo"),
    ),
}

_BODY_KEYS = frozenset(
    {
        "kind",
        "mm",
        "core",
        "split",
        "fuel",
        "wheel_radius",
        "rear_trailer",
        "frames",
        "legs",
    }
)
_FRAME_KEYS = frozenset(
    {
        "size",
        "cells",
        "owners",
        "names",
        "pins",
        "retention",
        "drive",
        "release",
        "barrels",
        "attach",
    }
)
_ATTACH_KEYS = frozenset(
    {
        "at",
        "pivot",
        "parent",
        "rot",
        "turret",
        "carrier",
        "pads",
        "faces",
        "hold",
    }
)
_LEG_KEYS = frozenset(
    {
        "hip",
        "knee",
        "ankle",
        "thigh",
        "shin",
        "foot",
        "support",
        "knee_ball",
        "ankle_ball",
        "phase",
    }
)

Vec3 = tuple[float, float, float]
Mat3 = tuple[Vec3, Vec3, Vec3]
_IDENTITY_MAT3: Mat3 = (
    (1.0, 0.0, 0.0),
    (0.0, 1.0, 0.0),
    (0.0, 0.0, 1.0),
)


@dataclass(frozen=True)
class KindOutcome:
    """Compact per-kind execution summary safe for inter-process transport."""

    kind: str
    ok: bool
    action: str
    error: str | None = None
    traceback_text: str | None = None
    envelope_size_m: tuple[float, float, float] | None = None
    solids: int = 0
    triangles: int = 0
    bytes_total: int = 0


@dataclass(frozen=True)
class FleetResult:
    """Structured result for programmatic callers and CLI reporting."""

    outcomes: tuple[KindOutcome, ...]
    catalog_kinds: tuple[str, ...]
    catalog_path: Path
    catalog_error: str | None
    registry_errors: tuple[tuple[str, str], ...]
    exit_code: int


@dataclass(frozen=True)
class _CompiledForm:
    """In-memory compiled artifacts for one form of a kind."""

    form: int | None
    subdir: str | None
    target_dir: Path
    src_glb: Path | None
    body: dict[str, Any]
    stats: dict[str, Any]
    artifacts: dict[str, bytes]


def _forms_for_kind(kind: str) -> tuple[tuple[int | None, str | None], ...]:
    forms = KIND_FORMS.get(kind)
    if forms is not None:
        return forms
    return ((None, None),)


def _form_dir(out_dir: Path, kind: str, subdir: str | None) -> Path:
    base_dir = out_dir / kind
    return base_dir if subdir is None else base_dir / subdir


def _form_label(kind: str, subdir: str | None) -> str:
    return kind if subdir is None else f"{kind}/{subdir}"


def _ensure_scripts_on_path() -> None:
    if _SCRIPTS_DIR not in sys.path:
        sys.path.append(_SCRIPTS_DIR)


def _is_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def _check_u8(value: Any, label: str) -> int:
    _require(_is_int(value) and 0 <= value <= 255, f"{label} must be u8, got {value!r}")
    return value


def _check_u16(value: Any, label: str) -> int:
    _require(
        _is_int(value) and 0 <= value <= 65535,
        f"{label} must be u16, got {value!r}",
    )
    return value


def _check_i16(value: Any, label: str) -> int:
    _require(
        _is_int(value) and -32768 <= value <= 32767,
        f"{label} must be i16, got {value!r}",
    )
    return value


def _check_i32(value: Any, label: str) -> int:
    _require(
        _is_int(value) and -2147483648 <= value <= 2147483647,
        f"{label} must be i32, got {value!r}",
    )
    return value


def _check_vec(value: Any, length: int, checker: Any, label: str) -> list[int]:
    _require(
        isinstance(value, (list, tuple)) and len(value) == length,
        f"{label} must be a {length}-element sequence",
    )
    return [checker(item, f"{label}[{idx}]") for idx, item in enumerate(value)]


def _clean_float(value: float) -> float:
    _require(math.isfinite(value), f"non-finite float: {value!r}")
    rounded = round(float(value), 6)
    return 0.0 if rounded == 0.0 else rounded


def _sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _same_file(first: Path, second: Path) -> bool:
    try:
        if first.resolve() == second.resolve():
            return True
    except OSError:
        pass
    try:
        if first.exists() and second.exists():
            return os.path.samefile(first, second)
    except OSError:
        pass
    return False


def _write_file_atomic(target: Path, data: bytes) -> bool:
    """Replace a single file atomically without deleting its directory."""
    if target.is_file():
        try:
            if target.read_bytes() == data:
                return False
        except OSError:
            pass
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="wb",
            dir=target.parent,
            prefix=f".{target.name}.",
            suffix=".tmp",
            delete=False,
        ) as handle:
            tmp_path = Path(handle.name)
            handle.write(data)
            handle.flush()
        os.replace(tmp_path, target)
        tmp_path = None
        return True
    finally:
        if tmp_path is not None and tmp_path.exists():
            try:
                tmp_path.unlink()
            except OSError:
                pass


def _json_normalize(value: Any) -> Any:
    if value is None or isinstance(value, (bool, int, str)):
        return value
    if isinstance(value, float):
        _require(math.isfinite(value), f"non-finite float in metadata: {value!r}")
        return 0.0 if value == 0.0 else value
    if isinstance(value, Path):
        return value.as_posix()
    if isinstance(value, dict):
        return {
            str(k): _json_normalize(v)
            for k, v in sorted(value.items(), key=lambda pair: str(pair[0]))
        }
    if isinstance(value, (list, tuple)):
        return [_json_normalize(item) for item in value]
    if isinstance(value, (set, frozenset)):
        items = [_json_normalize(item) for item in value]
        return sorted(items, key=lambda item: json.dumps(item, sort_keys=True))
    raise TypeError(f"unsupported metadata value type: {type(value).__name__}")


def resolve_kinds(kinds: Sequence[str] | None = None) -> list[str]:
    """Validate case-sensitive kind names and deduplicate preserving order."""
    if not kinds:
        return list(CANONICAL_KINDS)
    unknown = [kind for kind in kinds if kind not in KIND_RANK]
    if unknown:
        joined = ", ".join(repr(item) for item in unknown)
        raise ValueError(f"unknown case-sensitive kind(s): {joined}")
    seen: set[str] = set()
    ordered: list[str] = []
    for kind in kinds:
        if kind not in seen:
            seen.add(kind)
            ordered.append(kind)
    return ordered


def resolve_glb_source(
    from_glb: Path,
    kind: str,
    *,
    single_kind: bool = False,
    subdir: str | None = None,
) -> Path:
    """Locate a read-only user-supplied GLB file for a kind or form."""
    if subdir is None:
        if single_kind and from_glb.is_file():
            return from_glb
        nested = from_glb / kind / "model.glb"
        if nested.is_file():
            return nested
        flat = from_glb / f"{kind}.glb"
        if flat.is_file():
            return flat
        raise FileNotFoundError(
            f"GLB for {kind!r} not found at {nested} or {flat}"
        )

    nested = from_glb / kind / subdir / "model.glb"
    if nested.is_file():
        return nested
    scoped = from_glb / kind / f"{subdir}.glb"
    if scoped.is_file():
        return scoped
    flat = from_glb / f"{kind}_{subdir}.glb"
    if flat.is_file():
        return flat
    raise FileNotFoundError(
        f"GLB for {kind!r} ({subdir}) not found at {nested}, {scoped}, or {flat}"
    )


def load_model(kind: str, *, form: int | None = None) -> Any:
    """Lazily import only the module owning kind, build, and validate it."""
    module_name = KIND_TO_MODULE.get(kind)
    if module_name is None:
        raise ValueError(f"unknown kind: {kind!r}")
    if form is not None:
        allowed_forms = {form_id for form_id, _ in KIND_FORMS.get(kind, ())}
        if not _is_int(form) or form not in allowed_forms:
            raise ValueError(f"unsupported form {form!r} for kind {kind!r}")
    _ensure_scripts_on_path()
    form_mod = importlib.import_module("foundry.form")
    art_mod = importlib.import_module(f"foundry.{module_name}")
    build_fn = getattr(art_mod, "build", None)
    if not callable(build_fn):
        raise ValueError(f"foundry.{module_name} does not expose callable build")
    if len(REGISTRY[module_name]) == 1:
        model = build_fn() if form is None else build_fn(form=form)
    else:
        model = build_fn(kind) if form is None else build_fn(kind, form=form)

    model_cls = getattr(form_mod, "Model", None)
    if isinstance(model_cls, type) and not isinstance(model, model_cls):
        raise TypeError(
            f"foundry.{module_name}.build returned {type(model).__name__}, expected Model"
        )
    validate_fn = getattr(model, "validate", None)
    if not callable(validate_fn):
        raise ValueError(f"model for {kind!r} missing validate() method")
    validate_fn()
    _validate_model_interface(model, kind)
    return model


def _validate_model_interface(model: Any, expected_kind: str) -> None:
    _require(
        getattr(model, "kind", None) == expected_kind,
        f"model.kind {getattr(model, 'kind', None)!r} != {expected_kind!r}",
    )
    frames = getattr(model, "frames", None)
    _require(
        isinstance(frames, (list, tuple)) and len(frames) >= 1,
        "model.frames must be a non-empty sequence",
    )
    _require(frames[0] is model, "model.frames[0] must be root model")
    mm = _check_u16(getattr(model, "mm", None), "model.mm")
    _require(mm > 0, "model.mm must be positive")
    for idx, frame in enumerate(frames):
        _require(
            getattr(frame, "index", None) == idx,
            f"frame[{idx}].index must be {idx}, got {getattr(frame, 'index', None)!r}",
        )
        _require(
            getattr(frame, "mm", None) == mm,
            f"frame[{idx}].mm must match root mm {mm}",
        )
        size = getattr(frame, "size", None)
        dims = _check_vec(size, 3, _check_u8, f"frame[{idx}].size")
        for axis, dim in enumerate(dims):
            _require(
                1 <= dim < 255,
                f"frame[{idx}].size[{axis}] must be in 1..254, got {dim}",
            )
        split = _check_u8(getattr(frame, "split", None), f"frame[{idx}].split")
        if idx > 0:
            _require(split == 0, f"segment frame[{idx}].split must be 0")


def validate_body_json(body: Any, expected_kind: str | None = None) -> None:
    """Strictly validate portable body.json schema and physical invariants."""
    _require(isinstance(body, dict), "body.json root must be an object")
    keys = set(body.keys())
    missing = sorted(_BODY_KEYS - keys)
    extra = sorted(keys - _BODY_KEYS)
    _require(
        not missing and not extra,
        f"body.json keys mismatch (missing={missing}, extra={extra})",
    )

    kind = body["kind"]
    _require(isinstance(kind, str) and bool(kind), "body.kind must be non-empty str")
    if expected_kind is not None:
        _require(
            kind == expected_kind,
            f"body.kind {kind!r} does not match expected {expected_kind!r}",
        )

    mm = _check_u16(body["mm"], "body.mm")
    _require(mm > 0, "body.mm must be positive")
    _check_u8(body["wheel_radius"], "body.wheel_radius")
    _require(
        isinstance(body["rear_trailer"], bool),
        "body.rear_trailer must be bool",
    )

    frames = body["frames"]
    _require(
        isinstance(frames, list) and 1 <= len(frames) <= 255,
        "body.frames must contain 1..255 frames",
    )
    frame_count = len(frames)

    frame_sizes: list[tuple[int, int, int]] = []
    parents: list[int | None] = []
    root_cells = b""

    for fi, frame in enumerate(frames):
        prefix = f"frames[{fi}]"
        _require(isinstance(frame, dict), f"{prefix} must be an object")
        f_keys = set(frame.keys())
        f_missing = sorted(_FRAME_KEYS - f_keys)
        f_extra = sorted(f_keys - _FRAME_KEYS)
        _require(
            not f_missing and not f_extra,
            f"{prefix} keys mismatch (missing={f_missing}, extra={f_extra})",
        )

        dims = _check_vec(frame["size"], 3, _check_u8, f"{prefix}.size")
        for axis, dim in enumerate(dims):
            _require(
                1 <= dim < 255,
                f"{prefix}.size[{axis}] must be in 1..254, got {dim}",
            )
        nx, ny, nz = dims
        frame_sizes.append((nx, ny, nz))

        names = frame["names"]
        _require(
            isinstance(names, list) and 1 <= len(names) <= 256,
            f"{prefix}.names must contain 1..256 member names",
        )
        name_set: set[str] = set()
        for ni, name in enumerate(names):
            _require(
                isinstance(name, str) and bool(name),
                f"{prefix}.names[{ni}] must be non-empty str",
            )
            _require(name not in name_set, f"{prefix}.names contains duplicate {name!r}")
            name_set.add(name)

        cells_hex = frame["cells"]
        expected_cells = nx * ny * nz
        _require(
            isinstance(cells_hex, str) and len(cells_hex) == expected_cells * 2,
            f"{prefix}.cells hex length must be {expected_cells * 2}",
        )
        try:
            cell_bytes = bytes.fromhex(cells_hex)
        except ValueError as exc:
            raise ValueError(f"{prefix}.cells invalid hex") from exc
        if fi == 0:
            root_cells = cell_bytes

        for code in set(cell_bytes):
            if code == 0:
                continue
            role = code & 0x0F
            mat = (code >> 4) & 0x0F
            _require(
                1 <= role <= 5 and 1 <= mat <= 14,
                f"{prefix}.cells contains invalid code 0x{code:02x} (mat={mat}, role={role})",
            )

        live_count = len(cell_bytes) - cell_bytes.count(0)
        _require(live_count > 0, f"{prefix} must contain at least one live cell")

        owners_hex = frame["owners"]
        _require(
            isinstance(owners_hex, str) and len(owners_hex) == live_count * 2,
            f"{prefix}.owners hex length must be {live_count * 2}",
        )
        try:
            owner_bytes = bytes.fromhex(owners_hex)
        except ValueError as exc:
            raise ValueError(f"{prefix}.owners invalid hex") from exc
        _require(
            max(owner_bytes) < len(names),
            f"{prefix}.owners index {max(owner_bytes)} >= len(names) {len(names)}",
        )

        pins = frame["pins"]
        _require(isinstance(pins, list), f"{prefix}.pins must be list")
        for pi, pin in enumerate(pins):
            _require(
                isinstance(pin, list) and len(pin) == 2,
                f"{prefix}.pins[{pi}] must be [[x, y, z], axis]",
            )
            coord = _check_vec(pin[0], 3, _check_u8, f"{prefix}.pins[{pi}][0]")
            axis = pin[1]
            _require(
                _is_int(axis) and axis in (0, 1, 2),
                f"{prefix}.pins[{pi}][1] axis must be 0, 1, or 2",
            )
            for ax in range(3):
                _require(
                    0 <= coord[ax] < dims[ax],
                    f"{prefix}.pins[{pi}] coordinate out of bounds",
                )

        retention = frame["retention"]
        _require(isinstance(retention, list), f"{prefix}.retention must be list")
        for ri, entry in enumerate(retention):
            _require(
                isinstance(entry, list) and len(entry) == 3,
                f"{prefix}.retention[{ri}] must be [parent, child, min_hold]",
            )
            parent_name, child_name, min_hold = entry
            _require(
                isinstance(parent_name, str) and parent_name in name_set,
                f"{prefix}.retention[{ri}] unknown parent {parent_name!r}",
            )
            _require(
                isinstance(child_name, str) and child_name in name_set,
                f"{prefix}.retention[{ri}] unknown child {child_name!r}",
            )
            _require(
                parent_name != child_name,
                f"{prefix}.retention[{ri}] self-retention on {parent_name!r}",
            )
            _check_u16(min_hold, f"{prefix}.retention[{ri}][2]")

        drive = frame["drive"]
        _require(isinstance(drive, list), f"{prefix}.drive must be list")
        for di, member in enumerate(drive):
            _require(
                isinstance(member, str) and member in name_set,
                f"{prefix}.drive[{di}] unknown member {member!r}",
            )

        _require(isinstance(frame["release"], bool), f"{prefix}.release must be bool")

        barrels = frame["barrels"]
        _require(isinstance(barrels, list), f"{prefix}.barrels must be list")
        for bi, barrel in enumerate(barrels):
            _require(
                isinstance(barrel, list) and len(barrel) == 3,
                f"{prefix}.barrels[{bi}] must be [lo, hi, axis]",
            )
            lo = _check_vec(barrel[0], 3, _check_u8, f"{prefix}.barrels[{bi}][0]")
            hi = _check_vec(barrel[1], 3, _check_u8, f"{prefix}.barrels[{bi}][1]")
            axis = barrel[2]
            _require(
                _is_int(axis) and axis in (0, 1, 2),
                f"{prefix}.barrels[{bi}][2] axis must be 0, 1, or 2",
            )
            for ax in range(3):
                _require(
                    0 <= lo[ax] < hi[ax] <= dims[ax],
                    f"{prefix}.barrels[{bi}] invalid bounds on axis {ax}",
                )

        attach = frame["attach"]
        if fi == 0:
            _require(attach is None, "frames[0].attach must be null")
            parents.append(None)
        else:
            _require(isinstance(attach, dict), f"{prefix}.attach must be object")
            a_keys = set(attach.keys())
            a_missing = sorted(_ATTACH_KEYS - a_keys)
            a_extra = sorted(a_keys - _ATTACH_KEYS)
            _require(
                not a_missing and not a_extra,
                f"{prefix}.attach keys mismatch (missing={a_missing}, extra={a_extra})",
            )
            _check_vec(attach["at"], 3, _check_i16, f"{prefix}.attach.at")
            pivot = _check_vec(attach["pivot"], 3, _check_u8, f"{prefix}.attach.pivot")
            for ax in range(3):
                _require(
                    0 <= pivot[ax] <= dims[ax],
                    f"{prefix}.attach.pivot[{ax}] out of frame bounds",
                )
            parent_id = _check_u8(attach["parent"], f"{prefix}.attach.parent")
            _require(
                0 <= parent_id < frame_count and parent_id != fi,
                f"{prefix}.attach.parent {parent_id} out of range",
            )
            _check_vec(attach["rot"], 3, _check_i32, f"{prefix}.attach.rot")
            _require(
                isinstance(attach["turret"], bool),
                f"{prefix}.attach.turret must be bool",
            )
            carrier_id = _check_u8(attach["carrier"], f"{prefix}.attach.carrier")
            _require(
                0 <= carrier_id < frame_count and carrier_id != fi,
                f"{prefix}.attach.carrier {carrier_id} out of range",
            )
            _check_u8(attach["pads"], f"{prefix}.attach.pads")
            _check_u8(attach["faces"], f"{prefix}.attach.faces")
            if attach["hold"] is not None:
                _check_u16(attach["hold"], f"{prefix}.attach.hold")
            parents.append(parent_id)

    for fi in range(1, frame_count):
        visited: set[int] = {fi}
        cur = parents[fi]
        while cur is not None and cur != 0:
            _require(
                cur not in visited,
                f"cycle detected in frames attach.parent chain at frame {cur}",
            )
            visited.add(cur)
            cur = parents[cur]
        _require(cur == 0, f"frame {fi} does not attach transitively to root frame 0")

    root_nx, root_ny, root_nz = frame_sizes[0]
    core = _check_vec(body["core"], 4, _check_u8, "body.core")
    cx, cy, cz, side = core
    _require(side > 0, "body.core side must be positive")
    _require(
        cx + side <= root_nx and cy + side <= root_ny and cz + side <= root_nz,
        f"body.core {core} exceeds root size {frame_sizes[0]}",
    )
    for z in range(cz, cz + side):
        z_off = z * root_ny
        for y in range(cy, cy + side):
            row_off = (z_off + y) * root_nx
            for x in range(cx, cx + side):
                code = root_cells[row_off + x]
                _require(
                    (code & 0x0F) == 2,
                    f"body.core cell ({x}, {y}, {z}) does not have role 2 CORE",
                )

    split = _check_u8(body["split"], "body.split")
    if split != 0:
        _require(
            0 < split < root_ny,
            f"body.split {split} must be strictly within 1..{root_ny - 1}",
        )

    fuel = body["fuel"]
    if fuel is not None:
        fx, fy, fz = _check_vec(fuel, 3, _check_u8, "body.fuel")
        _require(
            0 <= fx < root_nx and 0 <= fy < root_ny and 0 <= fz < root_nz,
            f"body.fuel {[fx, fy, fz]} out of root bounds {frame_sizes[0]}",
        )

    legs = body["legs"]
    _require(isinstance(legs, list), "body.legs must be list")
    for li, leg in enumerate(legs):
        lprefix = f"body.legs[{li}]"
        _require(isinstance(leg, dict), f"{lprefix} must be object")
        l_keys = set(leg.keys())
        l_missing = sorted(_LEG_KEYS - l_keys)
        l_extra = sorted(l_keys - _LEG_KEYS)
        _require(
            not l_missing and not l_extra,
            f"{lprefix} keys mismatch (missing={l_missing}, extra={l_extra})",
        )
        _check_vec(leg["hip"], 3, _check_i16, f"{lprefix}.hip")
        _check_vec(leg["knee"], 3, _check_i16, f"{lprefix}.knee")
        _check_vec(leg["ankle"], 3, _check_i16, f"{lprefix}.ankle")
        for req_field in ("thigh", "shin"):
            fid = _check_u8(leg[req_field], f"{lprefix}.{req_field}")
            _require(
                1 <= fid < frame_count,
                f"{lprefix}.{req_field} frame id {fid} out of 1..{frame_count - 1}",
            )
        for opt_field in ("foot", "knee_ball", "ankle_ball"):
            val = leg[opt_field]
            if val is not None:
                fid = _check_u8(val, f"{lprefix}.{opt_field}")
                _require(
                    1 <= fid < frame_count,
                    f"{lprefix}.{opt_field} frame id {fid} out of 1..{frame_count - 1}",
                )
        _check_u8(leg["support"], f"{lprefix}.support")
        phase = _check_u8(leg["phase"], f"{lprefix}.phase")
        _require(0 <= phase <= 99, f"{lprefix}.phase {phase} must be in 0..99")


def validate_vxm_bytes(vxm: bytes, body: dict[str, Any]) -> None:
    """Validate VXM1 header magic, pitch, split, frame count, and root dims."""
    _require(isinstance(vxm, (bytes, bytearray)), "model.vxm must be bytes")
    _require(len(vxm) >= 8, "model.vxm truncated before 8-byte header")
    _require(vxm[:4] == b"VXM1", f"model.vxm bad magic {vxm[:4]!r}")
    mm, split, frame_count = struct.unpack_from("<HBB", vxm, 4)
    _require(
        mm == body["mm"],
        f"model.vxm mm {mm} != body.json mm {body['mm']}",
    )
    _require(
        split == body["split"],
        f"model.vxm split {split} != body.json split {body['split']}",
    )
    expected_frames = len(body["frames"])
    _require(
        frame_count == expected_frames,
        f"model.vxm frame count {frame_count} != body.json frames {expected_frames}",
    )
    _require(
        len(vxm) > 8 + 3 * frame_count,
        "model.vxm payload too short for frame headers",
    )
    root_dims = tuple(body["frames"][0]["size"])
    vxm_root_dims = (vxm[8], vxm[9], vxm[10])
    _require(
        vxm_root_dims == root_dims,
        f"model.vxm root dims {vxm_root_dims} != body.json root size {root_dims}",
    )


def _canonicalize_body_dict(body: dict[str, Any]) -> dict[str, Any]:
    frames_out: list[dict[str, Any]] = []
    for frame in body["frames"]:
        attach = frame["attach"]
        if attach is None:
            attach_out = None
        else:
            attach_out = {
                "at": list(attach["at"]),
                "pivot": list(attach["pivot"]),
                "parent": attach["parent"],
                "rot": list(attach["rot"]),
                "turret": attach["turret"],
                "carrier": attach["carrier"],
                "pads": attach["pads"],
                "faces": attach["faces"],
                "hold": attach["hold"],
            }
        frames_out.append(
            {
                "size": list(frame["size"]),
                "cells": frame["cells"].lower(),
                "owners": frame["owners"].lower(),
                "names": list(frame["names"]),
                "pins": [[list(pin[0]), pin[1]] for pin in frame["pins"]],
                "retention": [list(entry) for entry in frame["retention"]],
                "drive": list(frame["drive"]),
                "release": frame["release"],
                "barrels": [
                    [list(barrel[0]), list(barrel[1]), barrel[2]]
                    for barrel in frame["barrels"]
                ],
                "attach": attach_out,
            }
        )
    legs_out: list[dict[str, Any]] = []
    for leg in body["legs"]:
        legs_out.append(
            {
                "hip": list(leg["hip"]),
                "knee": list(leg["knee"]),
                "ankle": list(leg["ankle"]),
                "thigh": leg["thigh"],
                "shin": leg["shin"],
                "foot": leg["foot"],
                "support": leg["support"],
                "knee_ball": leg["knee_ball"],
                "ankle_ball": leg["ankle_ball"],
                "phase": leg["phase"],
            }
        )
    return {
        "kind": body["kind"],
        "mm": body["mm"],
        "core": list(body["core"]),
        "split": body["split"],
        "fuel": None if body["fuel"] is None else list(body["fuel"]),
        "wheel_radius": body["wheel_radius"],
        "rear_trailer": body["rear_trailer"],
        "frames": frames_out,
        "legs": legs_out,
    }


def serialize_body_json(body: dict[str, Any]) -> bytes:
    canonical = _canonicalize_body_dict(body)
    text = json.dumps(canonical, separators=(",", ":"), ensure_ascii=True) + "\n"
    return text.encode("utf-8")


def serialize_stats_json(stats: dict[str, Any]) -> bytes:
    normalized = _json_normalize(stats)
    text = json.dumps(normalized, indent=2, sort_keys=True, ensure_ascii=True) + "\n"
    return text.encode("utf-8")


def _mat3_mul(a: Mat3, b: Mat3) -> Mat3:
    return (
        (
            a[0][0] * b[0][0] + a[0][1] * b[1][0] + a[0][2] * b[2][0],
            a[0][0] * b[0][1] + a[0][1] * b[1][1] + a[0][2] * b[2][1],
            a[0][0] * b[0][2] + a[0][1] * b[1][2] + a[0][2] * b[2][2],
        ),
        (
            a[1][0] * b[0][0] + a[1][1] * b[1][0] + a[1][2] * b[2][0],
            a[1][0] * b[0][1] + a[1][1] * b[1][1] + a[1][2] * b[2][1],
            a[1][0] * b[0][2] + a[1][1] * b[1][2] + a[1][2] * b[2][2],
        ),
        (
            a[2][0] * b[0][0] + a[2][1] * b[1][0] + a[2][2] * b[2][0],
            a[2][0] * b[0][1] + a[2][1] * b[1][1] + a[2][2] * b[2][1],
            a[2][0] * b[0][2] + a[2][1] * b[1][2] + a[2][2] * b[2][2],
        ),
    )


def _mat3_vec(m: Mat3, v: Vec3) -> Vec3:
    return (
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    )


def _rotation_matrix(rot: Sequence[int]) -> Mat3:
    roll_i, yaw_i, pitch_i = rot
    if roll_i == 0 and yaw_i == 0 and pitch_i == 0:
        return _IDENTITY_MAT3
    turn = 2.0 * math.pi / 65536.0
    rx = roll_i * turn
    ry = yaw_i * turn
    rz = pitch_i * turn

    cx, sx = math.cos(rx), math.sin(rx)
    cy, sy = math.cos(ry), math.sin(ry)
    cz, sz = math.cos(rz), math.sin(rz)

    mat_x: Mat3 = (
        (1.0, 0.0, 0.0),
        (0.0, cx, -sx),
        (0.0, sx, cx),
    )
    mat_y: Mat3 = (
        (cy, 0.0, sy),
        (0.0, 1.0, 0.0),
        (-sy, 0.0, cy),
    )
    mat_z: Mat3 = (
        (cz, -sz, 0.0),
        (sz, cz, 0.0),
        (0.0, 0.0, 1.0),
    )
    return _mat3_mul(_mat3_mul(mat_y, mat_z), mat_x)


def compute_frame_transforms(body: dict[str, Any]) -> list[tuple[Mat3, Vec3]]:
    """Compute root-space (rotation, translation_m) per frame in bind pose."""
    scale = body["mm"] / 1000.0
    frames = body["frames"]
    memo: dict[int, tuple[Mat3, Vec3]] = {0: (_IDENTITY_MAT3, (0.0, 0.0, 0.0))}

    def resolve(index: int, trail: set[int]) -> tuple[Mat3, Vec3]:
        if index in memo:
            return memo[index]
        _require(index not in trail, f"attach cycle at frame {index}")
        attach = frames[index]["attach"]
        _require(attach is not None, f"frame {index} missing attach")
        trail.add(index)
        parent_r, parent_t = resolve(attach["parent"], trail)
        trail.remove(index)

        local_r = _rotation_matrix(attach["rot"])
        at_m: Vec3 = (
            attach["at"][0] * scale,
            attach["at"][1] * scale,
            attach["at"][2] * scale,
        )
        pivot_m: Vec3 = (
            attach["pivot"][0] * scale,
            attach["pivot"][1] * scale,
            attach["pivot"][2] * scale,
        )
        rot_pivot = _mat3_vec(local_r, pivot_m)
        local_t: Vec3 = (
            at_m[0] - rot_pivot[0],
            at_m[1] - rot_pivot[1],
            at_m[2] - rot_pivot[2],
        )
        world_r = _mat3_mul(parent_r, local_r)
        shifted = _mat3_vec(parent_r, local_t)
        world_t: Vec3 = (
            parent_t[0] + shifted[0],
            parent_t[1] + shifted[1],
            parent_t[2] + shifted[2],
        )
        memo[index] = (world_r, world_t)
        return world_r, world_t

    return [resolve(idx, set()) for idx in range(len(frames))]


def _is_point3(value: Any) -> bool:
    return (
        isinstance(value, (tuple, list))
        and len(value) == 3
        and isinstance(value[0], (int, float))
        and not isinstance(value[0], bool)
        and isinstance(value[1], (int, float))
        and not isinstance(value[1], bool)
        and isinstance(value[2], (int, float))
        and not isinstance(value[2], bool)
    )


def _iter_face_vertices(faces: Any) -> Iterator[Sequence[Sequence[float]]]:
    if not isinstance(faces, (list, tuple)):
        return
    for face in faces:
        if not isinstance(face, (list, tuple)) or not face:
            continue
        if (
            len(face) == 2
            and isinstance(face[0], (list, tuple))
            and len(face[0]) >= 3
            and _is_point3(face[0][0])
            and _is_point3(face[1])
        ):
            yield face[0]
        elif len(face) >= 3 and _is_point3(face[0]):
            yield face


def _transform_point(rot: Mat3, trans: Vec3, point: Sequence[float]) -> Vec3:
    rotated = _mat3_vec(rot, (float(point[0]), float(point[1]), float(point[2])))
    return (
        rotated[0] + trans[0],
        rotated[1] + trans[1],
        rotated[2] + trans[2],
    )


def compute_envelope(
    model: Any, body: dict[str, Any], raw_glb: bytes
) -> tuple[dict[str, list[float]], dict[str, int]]:
    """Compute unioned root-space meter bounds and solid/triangle counts."""
    transforms = compute_frame_transforms(body)
    scale = body["mm"] / 1000.0
    frame_count = len(body["frames"])

    min_x = math.inf
    min_y = math.inf
    min_z = math.inf
    max_x = -math.inf
    max_y = -math.inf
    max_z = -math.inf
    solids = 0
    triangles = 0

    def include_point(pt: Vec3) -> None:
        nonlocal min_x, min_y, min_z, max_x, max_y, max_z
        if pt[0] < min_x:
            min_x = pt[0]
        if pt[1] < min_y:
            min_y = pt[1]
        if pt[2] < min_z:
            min_z = pt[2]
        if pt[0] > max_x:
            max_x = pt[0]
        if pt[1] > max_y:
            max_y = pt[1]
        if pt[2] > max_z:
            max_z = pt[2]

    source_pieces: Any = None
    try:
        source_mod = importlib.import_module("foundry.source")
        read_fn = getattr(source_mod, "read", None)
        if callable(read_fn):
            source_pieces = read_fn(model, raw_glb)
    except Exception:
        source_pieces = None

    if isinstance(source_pieces, (list, tuple)) and len(source_pieces) == frame_count:
        for fi, pieces in enumerate(source_pieces):
            rot, trans = transforms[fi]
            if not isinstance(pieces, (list, tuple)):
                continue
            for piece in pieces:
                if not isinstance(piece, (list, tuple)) or len(piece) < 4:
                    continue
                faces = piece[3]
                solids += 1
                for verts in _iter_face_vertices(faces):
                    triangles += max(len(verts) - 2, 0)
                    for vert in verts:
                        include_point(_transform_point(rot, trans, vert))

    if min_x == math.inf:
        model_frames = getattr(model, "frames", ())
        if len(model_frames) == frame_count:
            for fi, m_frame in enumerate(model_frames):
                rot, trans = transforms[fi]
                parts = getattr(m_frame, "parts", None)
                if not isinstance(parts, dict):
                    continue
                for solid_list in parts.values():
                    for solid in solid_list:
                        solids += 1
                        for verts in _iter_face_vertices(solid):
                            triangles += max(len(verts) - 2, 0)
                            for vert in verts:
                                scaled = (
                                    vert[0] * scale,
                                    vert[1] * scale,
                                    vert[2] * scale,
                                )
                                include_point(_transform_point(rot, trans, scaled))

    if min_x == math.inf:
        for fi, frame in enumerate(body["frames"]):
            rot, trans = transforms[fi]
            nx, ny, nz = frame["size"]
            cell_bytes = bytes.fromhex(frame["cells"])
            lx0, ly0, lz0 = nx, ny, nz
            lx1, ly1, lz1 = -1, -1, -1
            idx = 0
            for z in range(nz):
                for y in range(ny):
                    for x in range(nx):
                        if cell_bytes[idx] != 0:
                            if x < lx0:
                                lx0 = x
                            if x > lx1:
                                lx1 = x
                            if y < ly0:
                                ly0 = y
                            if y > ly1:
                                ly1 = y
                            if z < lz0:
                                lz0 = z
                            if z > lz1:
                                lz1 = z
                        idx += 1
            if lx1 >= lx0:
                xs = (lx0 * scale, (lx1 + 1) * scale)
                ys = (ly0 * scale, (ly1 + 1) * scale)
                zs = (lz0 * scale, (lz1 + 1) * scale)
                for cx in xs:
                    for cy in ys:
                        for cz in zs:
                            include_point(_transform_point(rot, trans, (cx, cy, cz)))

    _require(min_x != math.inf, "failed to determine model envelope")
    envelope = {
        "min": [_clean_float(min_x), _clean_float(min_y), _clean_float(min_z)],
        "max": [_clean_float(max_x), _clean_float(max_y), _clean_float(max_z)],
        "size": [
            _clean_float(max_x - min_x),
            _clean_float(max_y - min_y),
            _clean_float(max_z - min_z),
        ],
    }
    geometry = {
        "frames": frame_count,
        "solids": solids,
        "triangles": triangles,
    }
    return envelope, geometry


def build_stats(
    model: Any,
    body: dict[str, Any],
    raw_glb: bytes,
    body_bytes: bytes,
    vxm_bytes: bytes,
    compile_stats: Any,
    *,
    threshold: float,
    source_mode: str,
) -> dict[str, Any]:
    """Assemble deterministic stats.json metadata for a compiled kind."""
    envelope_m, geometry = compute_envelope(model, body, raw_glb)
    seen_members: set[str] = set()
    all_members: list[str] = []
    by_frame: list[dict[str, Any]] = []
    for fi, frame in enumerate(body["frames"]):
        names = list(frame["names"])
        for name in names:
            if name not in seen_members:
                seen_members.add(name)
                all_members.append(name)
        by_frame.append(
            {
                "frame": fi,
                "base": names[0],
                "names": names,
                "drive": list(frame["drive"]),
                "size": list(frame["size"]),
            }
        )

    compile_section: Any = {} if compile_stats is None else _json_normalize(compile_stats)
    return {
        "kind": body["kind"],
        "mm": body["mm"],
        "threshold": _clean_float(threshold),
        "source": source_mode,
        "envelope_m": envelope_m,
        "geometry": geometry,
        "semantic_members": {
            "all": all_members,
            "by_frame": by_frame,
        },
        "files": {
            "model.glb": {"bytes": len(raw_glb), "sha256": _sha256_hex(raw_glb)},
            "body.json": {"bytes": len(body_bytes), "sha256": _sha256_hex(body_bytes)},
            "model.vxm": {"bytes": len(vxm_bytes), "sha256": _sha256_hex(vxm_bytes)},
        },
        "compile": compile_section,
    }


def validate_form_set(
    kind: str, form_bodies: Sequence[tuple[str | None, dict[str, Any]]]
) -> None:
    """Validate cross-form invariants for a multi-form kind."""
    expected_subdirs = [subdir for _, subdir in _forms_for_kind(kind)]
    actual_subdirs = [subdir for subdir, _ in form_bodies]
    _require(
        actual_subdirs == expected_subdirs,
        f"{kind} form set mismatch (expected {expected_subdirs!r}, got {actual_subdirs!r})",
    )

    base_subdir, base_body = form_bodies[0]
    base_label = _form_label(kind, base_subdir)
    base_frames = base_body["frames"]
    _require(
        len(base_frames) == 1,
        f"{base_label} must have no segments (expected 1 frame, got {len(base_frames)})",
    )
    base_mm = base_body["mm"]
    base_size = list(base_frames[0]["size"])
    base_core = list(base_body["core"])

    for subdir, body in form_bodies[1:]:
        label = _form_label(kind, subdir)
        frames = body["frames"]
        _require(
            len(frames) == 1,
            f"{label} must have no segments (expected 1 frame, got {len(frames)})",
        )
        _require(
            body["mm"] == base_mm,
            f"{label} mm {body['mm']} != {base_label} mm {base_mm}",
        )
        size = list(frames[0]["size"])
        _require(
            size == base_size,
            f"{label} size {size} != {base_label} size {base_size}",
        )
        core = list(body["core"])
        _require(
            core == base_core,
            f"{label} core {core} != {base_label} core {base_core}",
        )


def _validate_existing_form(
    form_dir: Path, kind: str, *, label: str
) -> tuple[dict[str, Any], dict[str, Any]]:
    if not form_dir.is_dir():
        raise FileNotFoundError(f"missing directory {form_dir}")

    files: dict[str, bytes] = {}
    for filename in ARTIFACT_FILENAMES:
        path = form_dir / filename
        if not path.is_file():
            raise FileNotFoundError(f"missing artifact {path}")
        raw = path.read_bytes()
        _require(len(raw) > 0, f"empty artifact {path}")
        files[filename] = raw

    try:
        body = json.loads(files["body.json"].decode("utf-8"))
    except Exception as exc:
        raise ValueError(f"invalid JSON in {form_dir / 'body.json'}") from exc
    try:
        validate_body_json(body, expected_kind=kind)
        validate_vxm_bytes(files["model.vxm"], body)
    except ValueError as exc:
        if label != kind:
            raise ValueError(f"{label}: {exc}") from exc
        raise

    try:
        stats = json.loads(files["stats.json"].decode("utf-8"))
    except Exception as exc:
        raise ValueError(f"invalid JSON in {form_dir / 'stats.json'}") from exc
    _require(isinstance(stats, dict), f"{label} stats.json root must be an object")
    _require(
        stats.get("kind") == kind,
        f"{label} stats.json kind {stats.get('kind')!r} != {kind!r}",
    )
    _require(
        stats.get("mm") == body["mm"],
        f"{label} stats.json mm {stats.get('mm')!r} != body.json mm {body['mm']}",
    )
    for required_key in ("envelope_m", "geometry", "semantic_members", "files", "compile"):
        _require(required_key in stats, f"{label} stats.json missing key {required_key!r}")

    recorded_files = stats["files"]
    _require(isinstance(recorded_files, dict), f"{label} stats.json files must be an object")
    for artifact in ("model.glb", "body.json", "model.vxm"):
        entry = recorded_files.get(artifact)
        _require(isinstance(entry, dict), f"{label} stats.json files[{artifact!r}] missing")
        actual = files[artifact]
        _require(
            entry.get("bytes") == len(actual),
            f"{label} {artifact} byte size mismatch (stats={entry.get('bytes')}, disk={len(actual)})",
        )
        actual_sha = _sha256_hex(actual)
        _require(
            entry.get("sha256") == actual_sha,
            f"{label} {artifact} sha256 mismatch (stats={entry.get('sha256')}, disk={actual_sha})",
        )
    return body, stats


def _validate_intact_hero(data: bytes, stats: dict[str, Any]) -> None:
    """Keep catalog verification independent of the NumPy/Pillow asset toolchain."""
    nv, nt = stats["intact_verts"], stats["intact_tris"]
    start = len(data)-8-48*nv-14*nt
    _require(start >= 22 and 3 <= nv <= 500_000 and 0 < nt <= 500_000
             and struct.unpack_from("<II", data, start) == (nv, nt), "Invalid intact frame")
    triangles = start+8+48*nv
    view = memoryview(data)
    split = stats["turret_y"]
    heights = [y for (y,) in struct.iter_unpack("<4xf40x", view[start+8:triangles])]
    groups = set()
    for a, b, c, layer, flags in struct.iter_unpack("<3IBB", view[triangles:]):
        _require(max(a, b, c) < nv and a != b and b != c and c != a and flags <= 3,
                 "Invalid intact indices or material flags")
        y = heights[a], heights[b], heights[c]
        _require((layer == 0 and (not split or min(y) < split and max(y) <= split))
                 or (layer == 1 and split and min(y) >= split), "Invalid intact turret split")
        groups.add(flags)
    sliced_flags = data[start-16*stats["sliced_tris"]+15:start:16]
    _require(groups == set(sliced_flags), "Intact and sliced material groups disagree")


def validate_existing_kind(out_dir: Path, kind: str) -> dict[str, Any]:
    """Validate an already-compiled kind directory and required forms without recompiling."""
    if _published_vxm2(out_dir, kind):
        from vxm2_to_foundry import read_cells, visual_stats

        folder = out_dir / kind
        body = json.loads((folder / "body.json").read_text("utf8"))
        validate_body_json(body, expected_kind=kind)
        data = (folder / "model.vxm").read_bytes()
        stats = visual_stats(folder, data, require_binding=True)
        cells = read_cells(data, stats)
        if data[4] == 3:
            _validate_intact_hero(data, stats)
        _require(stats["format"] == "VXM2" and stats["version"] == data[4]
                 and stats["vxm_bytes"] == len(data), f"{kind}: stale VXM2 stats")
        _require(body["mm"] == stats["mm"] and body["split"] == stats["turret_y"]
                 and len(body["frames"]) == 1
                 and body["frames"][0]["size"] == stats["dims"]
                 and bytes.fromhex(body["frames"][0]["cells"]) == cells,
                 f"{kind}: VXM2/body mismatch")
        return stats
    forms = _forms_for_kind(kind)
    form_bodies: list[tuple[str | None, dict[str, Any]]] = []
    base_stats: dict[str, Any] | None = None
    for _, subdir in forms:
        form_dir = _form_dir(out_dir, kind, subdir)
        label = _form_label(kind, subdir)
        body, stats = _validate_existing_form(form_dir, kind, label=label)
        form_bodies.append((subdir, body))
        if base_stats is None:
            base_stats = stats
    if len(form_bodies) > 1:
        validate_form_set(kind, form_bodies)
    assert base_stats is not None
    return base_stats


def render_catalog(kinds: Sequence[str]) -> str:
    """Render catalog.in Rust macro invocation in canonical registry order."""
    valid_unique = sorted(
        {kind for kind in kinds if kind in KIND_RANK},
        key=lambda kind: KIND_RANK[kind],
    )
    return f"foundry_models!({', '.join(valid_unique)})\n"


def scan_valid_catalog_kinds(out_dir: Path) -> tuple[list[str], list[tuple[str, str]]]:
    """Inspect out_dir in canonical order and return valid kinds plus errors."""
    valid: list[str] = []
    errors: list[tuple[str, str]] = []
    if not out_dir.is_dir():
        return valid, errors
    for kind in CANONICAL_KINDS:
        kind_dir = out_dir / kind
        if not kind_dir.is_dir():
            continue
        try:
            validate_existing_kind(out_dir, kind)
        except Exception as exc:
            errors.append((kind, f"{type(exc).__name__}: {exc}"))
        else:
            valid.append(kind)
    return valid, errors


def _collect_artifact_mismatches(
    target_dir: Path, expected: dict[str, bytes], *, prefix: str | None = None
) -> list[str]:
    mismatches: list[str] = []
    for filename, expected_bytes in expected.items():
        label = filename if prefix is None else f"{prefix}/{filename}"
        path = target_dir / filename
        if not path.is_file():
            mismatches.append(f"{label}: missing")
            continue
        actual_bytes = path.read_bytes()
        if actual_bytes != expected_bytes:
            mismatches.append(
                f"{label}: mismatch "
                f"(expected {len(expected_bytes)}B/{_sha256_hex(expected_bytes)[:12]}, "
                f"actual {len(actual_bytes)}B/{_sha256_hex(actual_bytes)[:12]})"
            )
    return mismatches


def _verify_artifact_bytes(
    kind_dir: Path, expected: dict[str, bytes], *, prefix: str | None = None
) -> None:
    mismatches = _collect_artifact_mismatches(kind_dir, expected, prefix=prefix)
    if mismatches:
        raise ValueError("; ".join(mismatches))


def _compile_form(
    kind: str,
    *,
    form: int | None,
    subdir: str | None,
    out_dir: Path,
    threshold: float,
    from_glb: Path | None,
    single_kind: bool,
) -> _CompiledForm:
    model = load_model(kind, form=form)
    src_glb: Path | None = None
    if from_glb is not None:
        src_glb = resolve_glb_source(
            from_glb, kind, single_kind=single_kind, subdir=subdir
        )
        raw_glb = src_glb.read_bytes()
        source_mode = "from_glb"
    else:
        source_mod = importlib.import_module("foundry.source")
        export_fn = getattr(source_mod, "export", None)
        if not callable(export_fn):
            raise ValueError("foundry.source does not expose callable export")
        raw_glb = export_fn(model)
        source_mode = "authored"

    _require(
        isinstance(raw_glb, (bytes, bytearray)) and len(raw_glb) > 0,
        "model.glb bytes must be non-empty",
    )
    raw_glb_bytes = bytes(raw_glb)

    bake_mod = importlib.import_module("foundry.bake")
    compile_fn = getattr(bake_mod, "compile_model", None)
    if not callable(compile_fn):
        raise ValueError("foundry.bake does not expose callable compile_model")
    body_dict, vxm_raw, compile_stats = compile_fn(
        model, raw_glb_bytes, threshold=threshold
    )

    validate_body_json(body_dict, expected_kind=kind)
    vxm_bytes = bytes(vxm_raw)
    validate_vxm_bytes(vxm_bytes, body_dict)

    body_bytes = serialize_body_json(body_dict)
    stats_dict = build_stats(
        model,
        body_dict,
        raw_glb_bytes,
        body_bytes,
        vxm_bytes,
        compile_stats,
        threshold=threshold,
        source_mode=source_mode,
    )
    stats_bytes = serialize_stats_json(stats_dict)

    artifacts = {
        "model.glb": raw_glb_bytes,
        "body.json": body_bytes,
        "model.vxm": vxm_bytes,
        "stats.json": stats_bytes,
    }
    return _CompiledForm(
        form=form,
        subdir=subdir,
        target_dir=_form_dir(out_dir, kind, subdir),
        src_glb=src_glb,
        body=body_dict,
        stats=stats_dict,
        artifacts=artifacts,
    )


def compile_kind(
    kind: str,
    *,
    out_dir: Path,
    threshold: float = DEFAULT_THRESHOLD,
    from_glb: Path | None = None,
    verify: bool = False,
    single_kind: bool = False,
) -> KindOutcome:
    """Compile or deterministically verify a single kind in isolation."""
    _ensure_scripts_on_path()
    active_subdir: str | None = None
    try:
        forms = _forms_for_kind(kind)
        allow_single_file = single_kind and len(forms) == 1
        compiled: list[_CompiledForm] = []
        for form_id, subdir in forms:
            active_subdir = subdir
            compiled.append(
                _compile_form(
                    kind,
                    form=form_id,
                    subdir=subdir,
                    out_dir=out_dir,
                    threshold=threshold,
                    from_glb=from_glb,
                    single_kind=allow_single_file,
                )
            )
        active_subdir = None
        if len(compiled) > 1:
            validate_form_set(
                kind, [(entry.subdir, entry.body) for entry in compiled]
            )

        if verify:
            mismatches: list[str] = []
            for entry in compiled:
                mismatches.extend(
                    _collect_artifact_mismatches(
                        entry.target_dir, entry.artifacts, prefix=entry.subdir
                    )
                )
            if mismatches:
                raise ValueError("; ".join(mismatches))
            action = "verified"
        else:
            for entry in compiled:
                entry.target_dir.mkdir(parents=True, exist_ok=True)
                dst_glb = entry.target_dir / "model.glb"
                if entry.src_glb is None or not _same_file(entry.src_glb, dst_glb):
                    _write_file_atomic(dst_glb, entry.artifacts["model.glb"])
                _write_file_atomic(
                    entry.target_dir / "body.json", entry.artifacts["body.json"]
                )
                _write_file_atomic(
                    entry.target_dir / "model.vxm", entry.artifacts["model.vxm"]
                )
                _write_file_atomic(
                    entry.target_dir / "stats.json", entry.artifacts["stats.json"]
                )
            action = "built"

        base_stats = compiled[0].stats
        env_size = tuple(base_stats["envelope_m"]["size"])
        total_solids = sum(int(entry.stats["geometry"]["solids"]) for entry in compiled)
        total_triangles = sum(
            int(entry.stats["geometry"]["triangles"]) for entry in compiled
        )
        total_bytes = sum(
            len(blob) for entry in compiled for blob in entry.artifacts.values()
        )
        return KindOutcome(
            kind=kind,
            ok=True,
            action=action,
            envelope_size_m=(float(env_size[0]), float(env_size[1]), float(env_size[2])),
            solids=total_solids,
            triangles=total_triangles,
            bytes_total=total_bytes,
        )
    except Exception as exc:
        prefix = "" if active_subdir is None else f"{_form_label(kind, active_subdir)}: "
        return KindOutcome(
            kind=kind,
            ok=False,
            action="verify" if verify else "build",
            error=f"{prefix}{type(exc).__name__}: {exc}",
            traceback_text=traceback.format_exc(),
        )


def _compile_kind_worker(
    kind: str,
    out_dir_str: str,
    threshold: float,
    from_glb_str: str | None,
    verify: bool,
    single_kind: bool,
) -> KindOutcome:
    """Top-level picklable worker entry point for ProcessPoolExecutor."""
    if _published_vxm2(Path(out_dir_str), kind):
        try:
            if from_glb_str:
                raise ValueError("use vxm2_to_foundry.py to import VXM2 packs")
            validate_existing_kind(Path(out_dir_str), kind)
            return KindOutcome(kind=kind, ok=True, action="validated")
        except Exception as exc:
            return KindOutcome(kind=kind, ok=False, action="validate", error=str(exc))
    return compile_kind(
        kind,
        out_dir=Path(out_dir_str),
        threshold=threshold,
        from_glb=None if from_glb_str is None else Path(from_glb_str),
        verify=verify,
        single_kind=single_kind,
    )


def _publish_catalog(path: Path, valid: list[str], text: str) -> str | None:
    # Never turn a failed/missing external import into a destructive registry edit.
    old = path.read_text("utf8") if path.exists() else ""
    lost = [k for k in EXTERNAL_VXM2_KINDS + REMASTERED if k not in valid and
            _published_vxm2(path.parent, k) and
            (k in old or (path.parent / k).exists() or path.parent.resolve() == DEFAULT_OUT_DIR.resolve())]
    if lost:
        return "refusing to drop VXM2 packs: " + ", ".join(lost)
    _write_file_atomic(path, text.encode("utf-8"))
    return None


def _check_catalog_matches(catalog_path: Path, expected_text: str) -> str | None:
    if not catalog_path.is_file():
        return f"catalog missing: {catalog_path}"
    actual_text = catalog_path.read_text(encoding="utf-8")
    if actual_text != expected_text:
        return (
            f"catalog mismatch at {catalog_path}: "
            f"expected {expected_text.strip()!r}, actual {actual_text.strip()!r}"
        )
    return None


def _run_registry_only(
    kinds: Sequence[str] | None,
    *,
    out_dir: Path,
    verify: bool,
) -> FleetResult:
    catalog_path = out_dir / CATALOG_FILENAME
    valid_kinds, scan_errors = scan_valid_catalog_kinds(out_dir)
    valid_set = set(valid_kinds)
    scan_error_map = dict(scan_errors)

    outcomes: list[KindOutcome] = []
    if kinds:
        requested = resolve_kinds(kinds)
        for kind in requested:
            if kind in valid_set:
                outcomes.append(KindOutcome(kind=kind, ok=True, action="validated"))
            elif kind in scan_error_map:
                outcomes.append(
                    KindOutcome(
                        kind=kind,
                        ok=False,
                        action="validate",
                        error=scan_error_map[kind],
                    )
                )
            else:
                outcomes.append(
                    KindOutcome(
                        kind=kind,
                        ok=False,
                        action="validate",
                        error=f"FileNotFoundError: missing directory {out_dir / kind}",
                    )
                )
    else:
        for kind in valid_kinds:
            outcomes.append(KindOutcome(kind=kind, ok=True, action="validated"))
        for kind, err in scan_errors:
            outcomes.append(
                KindOutcome(kind=kind, ok=False, action="validate", error=err)
            )

    expected_catalog = render_catalog(valid_kinds)
    catalog_error: str | None = None
    if verify:
        catalog_error = _check_catalog_matches(catalog_path, expected_catalog)
    else:
        catalog_error = _publish_catalog(catalog_path, valid_kinds, expected_catalog)

    has_failures = any(not o.ok for o in outcomes) or catalog_error is not None
    return FleetResult(
        outcomes=tuple(outcomes),
        catalog_kinds=tuple(valid_kinds),
        catalog_path=catalog_path,
        catalog_error=catalog_error,
        registry_errors=tuple(scan_errors),
        exit_code=1 if has_failures else 0,
    )


def run_fleet(
    kinds: Sequence[str] | None = None,
    *,
    out_dir: Path = DEFAULT_OUT_DIR,
    threshold: float = DEFAULT_THRESHOLD,
    jobs: int = 1,
    verify: bool = False,
    keep_going: bool = False,
    from_glb: Path | None = None,
    registry_only: bool = False,
) -> FleetResult:
    """Compile, verify, or index foundry models deterministically."""
    if registry_only:
        if from_glb is not None:
            raise ValueError("--registry-only cannot be combined with --from-glb")
        return _run_registry_only(kinds, out_dir=out_dir, verify=verify)

    if not math.isfinite(threshold) or not (0.0 <= threshold <= 1.0):
        raise ValueError(f"threshold must be in [0.0, 1.0], got {threshold!r}")
    if not _is_int(jobs) or jobs < MIN_JOBS:
        raise ValueError(f"jobs must be >= {MIN_JOBS}, got {jobs!r}")

    target_kinds = resolve_kinds(kinds)
    effective_jobs = min(jobs, MAX_JOBS, max(len(target_kinds), 1))
    single_kind = len(target_kinds) == 1
    out_dir_str = str(out_dir)
    from_glb_str = None if from_glb is None else str(from_glb)

    results_by_kind: dict[str, KindOutcome] = {}
    ordered_attempted: list[str] = []

    if effective_jobs == 1:
        for kind in target_kinds:
            ordered_attempted.append(kind)
            outcome = _compile_kind_worker(
                kind,
                out_dir_str,
                threshold,
                from_glb_str,
                verify,
                single_kind,
            )
            results_by_kind[kind] = outcome
            if not outcome.ok and not keep_going:
                break
    else:
        pending_iter = iter(target_kinds)
        in_flight: dict[Future[KindOutcome], str] = {}
        stop_submitting = False

        def submit_next(pool: ProcessPoolExecutor) -> bool:
            try:
                next_kind = next(pending_iter)
            except StopIteration:
                return False
            ordered_attempted.append(next_kind)
            future = pool.submit(
                _compile_kind_worker,
                next_kind,
                out_dir_str,
                threshold,
                from_glb_str,
                verify,
                single_kind,
            )
            in_flight[future] = next_kind
            return True

        with ProcessPoolExecutor(max_workers=effective_jobs) as pool:
            for _ in range(effective_jobs):
                if not submit_next(pool):
                    break
            while in_flight:
                done, _ = wait(in_flight.keys(), return_when=FIRST_COMPLETED)
                for future in done:
                    kind = in_flight.pop(future)
                    try:
                        outcome = future.result()
                    except Exception as exc:
                        outcome = KindOutcome(
                            kind=kind,
                            ok=False,
                            action="verify" if verify else "build",
                            error=f"{type(exc).__name__}: {exc}",
                            traceback_text=traceback.format_exc(),
                        )
                    results_by_kind[kind] = outcome
                    if not outcome.ok and not keep_going:
                        stop_submitting = True
                while not stop_submitting and len(in_flight) < effective_jobs:
                    if not submit_next(pool):
                        break

    outcomes = tuple(
        results_by_kind[kind] for kind in ordered_attempted if kind in results_by_kind
    )
    catalog_path = out_dir / CATALOG_FILENAME
    valid_kinds, scan_errors = scan_valid_catalog_kinds(out_dir)
    expected_catalog = render_catalog(valid_kinds)
    catalog_error: str | None = None

    if verify:
        catalog_error = _check_catalog_matches(catalog_path, expected_catalog)
    elif out_dir.is_dir() or any(o.ok for o in outcomes):
        catalog_error = _publish_catalog(catalog_path, valid_kinds, expected_catalog)

    failed = any(not o.ok for o in outcomes) or catalog_error is not None
    return FleetResult(
        outcomes=outcomes,
        catalog_kinds=tuple(valid_kinds),
        catalog_path=catalog_path,
        catalog_error=catalog_error,
        registry_errors=tuple(scan_errors),
        exit_code=1 if failed else 0,
    )


def _parse_threshold(raw: str) -> float:
    try:
        value = float(raw)
    except ValueError as exc:
        raise argparse.ArgumentTypeError(f"invalid float threshold: {raw!r}") from exc
    if not math.isfinite(value) or not (0.0 <= value <= 1.0):
        raise argparse.ArgumentTypeError(
            f"threshold must be between 0.0 and 1.0, got {raw!r}"
        )
    return value


def _parse_jobs(raw: str) -> int:
    try:
        value = int(raw)
    except ValueError as exc:
        raise argparse.ArgumentTypeError(f"invalid integer jobs: {raw!r}") from exc
    if value < MIN_JOBS:
        raise argparse.ArgumentTypeError(f"jobs must be >= {MIN_JOBS}, got {value}")
    return min(value, MAX_JOBS)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="foundry_fleet.py",
        description="Compile, verify, or index deterministic foundry unit assets.",
    )
    parser.add_argument(
        "kinds",
        nargs="*",
        metavar="KIND",
        help="Case-sensitive unit kinds to process (default: all registered kinds).",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=DEFAULT_OUT_DIR,
        metavar="DIR",
        help="Output asset directory (default: data/asset-studio/foundry).",
    )
    parser.add_argument(
        "--threshold",
        type=_parse_threshold,
        default=DEFAULT_THRESHOLD,
        metavar="FLOAT",
        help=f"Voxel fill threshold in [0.0, 1.0] (default: {DEFAULT_THRESHOLD}).",
    )
    parser.add_argument(
        "--jobs",
        type=_parse_jobs,
        default=1,
        metavar="N",
        help=f"Bounded worker processes {MIN_JOBS}..{MAX_JOBS} (default: 1).",
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="Deterministically verify on-disk artifacts and catalog without writing.",
    )
    parser.add_argument(
        "--keep-going",
        action="store_true",
        help="Continue compiling remaining kinds after a failure.",
    )
    parser.add_argument(
        "--from-glb",
        type=Path,
        default=None,
        metavar="DIR",
        help="Read user-supplied GLB meshes read-only from DIR instead of exporting.",
    )
    parser.add_argument(
        "--registry-only",
        action="store_true",
        help="List and index currently present validated directories without recompiling.",
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if args.registry_only and args.from_glb is not None:
        print(
            "foundry_fleet: --registry-only cannot be combined with --from-glb",
            file=sys.stderr,
        )
        return 2

    if args.kinds:
        try:
            resolve_kinds(args.kinds)
        except ValueError as exc:
            print(f"foundry_fleet: {exc}", file=sys.stderr)
            return 2

    result = run_fleet(
        args.kinds or None,
        out_dir=args.out,
        threshold=args.threshold,
        jobs=args.jobs,
        verify=args.verify,
        keep_going=args.keep_going,
        from_glb=args.from_glb,
        registry_only=args.registry_only,
    )

    ok_count = 0
    fail_count = 0
    for outcome in result.outcomes:
        if outcome.ok:
            ok_count += 1
            if outcome.envelope_size_m is not None:
                ex, ey, ez = outcome.envelope_size_m
                print(
                    f"[OK] {outcome.kind}: {outcome.action} "
                    f"({ex:.2f}x{ey:.2f}x{ez:.2f}m, "
                    f"{outcome.solids} solids, {outcome.triangles} tris)"
                )
            else:
                print(f"[OK] {outcome.kind}: {outcome.action}")
        else:
            fail_count += 1
            print(f"[FAIL] {outcome.kind}: {outcome.error}", file=sys.stderr)
            if outcome.traceback_text:
                print(outcome.traceback_text.rstrip(), file=sys.stderr)

    if result.catalog_error is not None:
        print(f"[FAIL] catalog: {result.catalog_error}", file=sys.stderr)

    print(
        f"foundry_fleet: {ok_count} ok, {fail_count} failed, "
        f"catalog={len(result.catalog_kinds)} ({result.catalog_path})"
    )
    return result.exit_code


if __name__ == "__main__":
    raise SystemExit(main())
