"""Unified headless walking verification, A/B regression gate, zero-recompile RON
parameter sweep, and offline 20 Hz + 200 FPS biomechanical inspector.

Python 3 standard library only. Reuses test-fast.py process/hash/slot guards.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import ctypes
import hashlib
import html
import importlib.util
import itertools
import json
import math
import os
from pathlib import Path
import re
import shutil
import sys
import time
import uuid

spec = importlib.util.spec_from_file_location("fast", Path(__file__).with_name("test-fast.py"))
fast = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fast)

WALKER_SLUGS = ("strider", "spider", "walker04", "commander")
SURFACE_SLUGS = (
    "soil", "forest", "hills", "forest-hills", "craters", "stairs",
    "boulders", "rubble", "sand", "water", "molten", "canyon",
    "metronome", "split-stair", "side-slope",
)
SURFACE_NAMES = (
    "SoilGrass", "DenseForest", "TerracedHills", "ForestedHills",
    "CratersDynamic", "ConcreteSteelStairs", "RockyBoulders", "DebrisRubbleHeaps",
    "SandDunesFlow", "WaterFordShore", "MoltenScorched", "SCanyonCauseway",
    "MetronomeFlat", "SplitStairRidge", "CrossSideSlope",
)
VALID_WALKER_TOKENS = {"all"} | set(WALKER_SLUGS)
VALID_SURFACE_TOKENS = (
    {"all"}
    | set(SURFACE_SLUGS)
    | {name.lower() for name in SURFACE_NAMES}
)
PRESETS = ("quick", "hard", "all", "torture")
SCENARIOS = (
    "solo",
    "squad",
    "crossing",
    "retarget",
    "metronome",
    "pivot",
    "strafe-aim",
    "slalom",
    "stop-reverse-spam",
    "shove-midswing",
    "bridge-2v2",
)

RON_TARGETS = {
    "walking-terrain": ("data/walking-terrain.ron", "--walking-terrain", "walking_terrain"),
    "walking-ml": ("data/walking-ml.ron", "--walking-ml", "walking_ml"),
    "navigation": ("data/range-navigation.ron", "--navigation", "navigation"),
    "range-navigation": ("data/range-navigation.ron", "--navigation", "navigation"),
    "sim": ("data/sim.ron", "--sim", "sim"),
    "spider": ("data/spider.ron", "--spider", "spider"),
    "walker-rig": ("data/walker-rig.ron", "--walker-rig", "walker_rig"),
    "walking-gate": ("data/walking-gate.ron", "--walking-gate", "walking_gate"),
}
CANONICAL_RON_TARGETS = (
    "walking-terrain",
    "walking-ml",
    "navigation",
    "sim",
    "spider",
    "walker-rig",
    "walking-gate",
)
LEGACY_BATCH_RON_TARGETS = (
    "walking-terrain",
    "walking-ml",
    "navigation",
    "sim",
    "spider",
    "walker-rig",
)

SCALAR_VALUE_RE = re.compile(r"^(?:true|false|Classical|Hybrid|Ml|classical|hybrid|ml|-?\d+(?:\.\d+)?)$")
ENUM_MODE_VALUES = {"Classical", "Hybrid", "Ml", "classical", "hybrid", "ml"}
LOCOMOTION_MODES = ("classical", "hybrid", "ml")
FIELD_PATH_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*){0,2}$")


# ---------------------------------------------------------------------------
# Adaptive Bounded CPU Affinity Environment
# ---------------------------------------------------------------------------

def compute_even_affinity_mask(jobs=4, sys_mask=None):
    """Compute an even-core physical affinity mask for 2..4 worker cores."""
    target_cores = max(2, min(4, int(jobs if jobs is not None else 4)))
    even_mask = sum(1 << (2 * i) for i in range(target_cores))
    if sys_mask:
        return (even_mask & int(sys_mask)) or int(sys_mask)
    return even_mask


def bounded_lab_environment(jobs=4):
    """Bounded BelowNormal environment scaling physical core affinity to 2..4 jobs."""
    env = os.environ.copy()
    env.update(CARGO_BUILD_JOBS="2", RAYON_NUM_THREADS="1", RUST_TEST_THREADS="1")
    if os.name == "nt":
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.GetCurrentProcess.restype = ctypes.c_void_p
        kernel.SetPriorityClass.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
        kernel.SetPriorityClass.restype = ctypes.c_int
        kernel.GetProcessAffinityMask.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(ctypes.c_size_t),
            ctypes.POINTER(ctypes.c_size_t),
        ]
        kernel.GetProcessAffinityMask.restype = ctypes.c_int
        kernel.SetProcessAffinityMask.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
        kernel.SetProcessAffinityMask.restype = ctypes.c_int
        handle = kernel.GetCurrentProcess()
        proc_mask = ctypes.c_size_t(0)
        sys_mask = ctypes.c_size_t(0)
        ok_query = kernel.GetProcessAffinityMask(
            handle, ctypes.byref(proc_mask), ctypes.byref(sys_mask)
        )
        mask = compute_even_affinity_mask(jobs, sys_mask.value if ok_query and sys_mask.value else None)
        if not kernel.SetPriorityClass(handle, 0x4000) or not kernel.SetProcessAffinityMask(handle, mask):
            raise RuntimeError("Could not apply bounded background CPU settings")
    return env


# ---------------------------------------------------------------------------
# Input validation & zero-recompile RON mutator
# ---------------------------------------------------------------------------

def validate_csv_tokens(raw, valid_set, label):
    if raw is None:
        return None
    parts = [p.strip() for p in raw.split(",")]
    if not parts or any(not p for p in parts):
        raise ValueError(f"Invalid empty token in {label}: {raw!r}")
    bad = [p for p in parts if p.lower() not in valid_set]
    if bad:
        raise ValueError(f"Unknown {label} token(s): {bad}")
    return ",".join(parts)


def validate_sever_legs(raw):
    if raw is None:
        return None
    parts = [p.strip() for p in raw.split(",")]
    if not parts or any(not p.isdigit() or not (0 <= int(p) < 16) for p in parts):
        raise ValueError(f"--sever-legs must be comma-separated leg indices 0..15, got {raw!r}")
    return ",".join(parts)


def validate_shove(raw):
    if raw is None:
        return None
    parts = [p.strip() for p in raw.split(",")]
    if len(parts) != 2 or any(not re.match(r"^-?\d+(?:\.\d+)?$", p) for p in parts):
        raise ValueError(f"--shove must be 'vx,vz' numeric pair, got {raw!r}")
    return f"{parts[0]},{parts[1]}"


def canonical_ron_target(name):
    key = name.strip().lower()
    if key not in RON_TARGETS:
        raise ValueError(
            f"Unknown RON sweep target {name!r}; expected one of: {', '.join(CANONICAL_RON_TARGETS)}"
        )
    return "navigation" if key == "range-navigation" else key


def parse_sweep_spec(spec_text):
    """Parse '<target>:<field_or_dotted_path>=<v1,v2,...>' (1 to 3 levels)."""
    if not spec_text or ":" not in spec_text or "=" not in spec_text:
        raise ValueError(
            f"Invalid --sweep {spec_text!r}; expected <target>:<field>=<v1,v2,...>"
        )
    target_part, rest = spec_text.split(":", 1)
    if "=" not in rest:
        raise ValueError(f"Invalid --sweep {spec_text!r}; missing '='")
    field_spec, values_part = rest.split("=", 1)
    target = canonical_ron_target(target_part)
    field_spec = field_spec.strip()
    if not FIELD_PATH_RE.match(field_spec):
        raise ValueError(f"Invalid RON field path {field_spec!r}")
    values = [v.strip() for v in values_part.split(",")]
    if not values or any(not v for v in values):
        raise ValueError(f"--sweep requires at least one non-empty value in {spec_text!r}")
    for v in values:
        if not SCALAR_VALUE_RE.match(v):
            raise ValueError(f"Invalid RON scalar value {v!r} in --sweep")
    return dict(target=target, field=field_spec, values=values)


def parse_eval_candidates_spec(spec_text):
    """Parse '<target>:<dir_or_comma_paths>' into canonical target + sorted .ron paths."""
    if not spec_text or ":" not in spec_text:
        raise ValueError(
            f"Invalid --eval-candidates {spec_text!r}; expected <target>:<dir_or_comma_paths>"
        )
    target_part, raw_paths = spec_text.split(":", 1)
    target = canonical_ron_target(target_part)
    raw_paths = raw_paths.strip()
    if not raw_paths:
        raise ValueError(f"Missing candidate path(s) in --eval-candidates {spec_text!r}")

    discovered = []
    single_candidate = Path(raw_paths)
    if "," not in raw_paths and single_candidate.is_dir():
        discovered.extend(sorted(p.resolve() for p in single_candidate.glob("*.ron") if p.is_file()))
        if not discovered:
            raise ValueError(f"No *.ron files found in candidate directory: {single_candidate}")
    else:
        items = [p.strip() for p in raw_paths.split(",") if p.strip()]
        if not items:
            raise ValueError(f"Empty candidate path list in {spec_text!r}")
        for item in items:
            p = Path(item)
            if p.is_dir():
                found = sorted(q.resolve() for q in p.glob("*.ron") if q.is_file())
                if not found:
                    raise ValueError(f"No *.ron files found in candidate directory: {p}")
                discovered.extend(found)
            elif p.is_file():
                if p.suffix.lower() != ".ron":
                    raise ValueError(f"Candidate file must have .ron suffix: {p}")
                discovered.append(p.resolve())
            else:
                raise ValueError(f"Candidate RON path does not exist: {item}")

    deduped = []
    seen = set()
    for p in discovered:
        if p not in seen:
            seen.add(p)
            deduped.append(p)
    return dict(target=target, paths=deduped)


def _tokenize_ron(text):
    """Lex RON into tokens while skipping comments and preserving exact char offsets."""
    tokens = []
    i, n = 0, len(text)
    paren_depth = 0
    bracket_depth = 0
    ident_re = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
    num_re = re.compile(r"-?\d+(?:\.\d+)?")
    while i < n:
        ch = text[i]
        if ch.isspace():
            i += 1
            continue
        if text.startswith("//", i):
            nl = text.find("\n", i + 2)
            i = n if nl < 0 else nl + 1
            continue
        if text.startswith("/*", i):
            end = text.find("*/", i + 2)
            if end < 0:
                raise ValueError("Unterminated block comment in RON file")
            i = end + 2
            continue
        if ch == '"':
            j = i + 1
            while j < n:
                if text[j] == "\\":
                    j += 2
                elif text[j] == '"':
                    j += 1
                    break
                else:
                    j += 1
            tokens.append(("str", text[i:j], i, j, paren_depth, bracket_depth))
            i = j
            continue
        if ch in "(),:[]":
            tokens.append((ch, ch, i, i + 1, paren_depth, bracket_depth))
            if ch == "(":
                paren_depth += 1
            elif ch == ")":
                paren_depth = max(0, paren_depth - 1)
            elif ch == "[":
                bracket_depth += 1
            elif ch == "]":
                bracket_depth = max(0, bracket_depth - 1)
            i += 1
            continue
        m_num = num_re.match(text, i)
        if m_num:
            tokens.append(("num", m_num.group(0), i, m_num.end(), paren_depth, bracket_depth))
            i = m_num.end()
            continue
        m_id = ident_re.match(text, i)
        if m_id:
            val = m_id.group(0)
            kind = "bool" if val in ("true", "false") else "ident"
            tokens.append((kind, val, i, m_id.end(), paren_depth, bracket_depth))
            i = m_id.end()
            continue
        tokens.append(("other", ch, i, i + 1, paren_depth, bracket_depth))
        i += 1
    return tokens


def _check_scalar_compatibility(existing_kind, existing_text, new_value, field_label):
    new_is_bool = new_value in ("true", "false")
    new_is_enum = new_value in ENUM_MODE_VALUES
    if existing_kind == "ident":
        if existing_text in ENUM_MODE_VALUES and new_is_enum:
            return
        raise ValueError(
            f"Type mismatch for {field_label}: field is enum ({existing_text}), got {new_value!r}"
        )
    if new_is_enum:
        raise ValueError(
            f"Type mismatch for {field_label}: field is {existing_kind} ({existing_text}), got enum {new_value!r}"
        )
    if existing_kind == "bool" and not new_is_bool:
        raise ValueError(
            f"Type mismatch for {field_label}: field is boolean ({existing_text}), got {new_value!r}"
        )
    if existing_kind == "num" and new_is_bool:
        raise ValueError(
            f"Type mismatch for {field_label}: field is numeric ({existing_text}), got {new_value!r}"
        )
    if existing_kind == "num" and "." not in existing_text and "." in new_value:
        raise ValueError(
            f"Type mismatch for {field_label}: field is integer ({existing_text}), got float {new_value!r}"
        )


def _find_section_in_range(tokens, start_idx, end_idx, section_name, expected_pdepth):
    """Find (child_start, child_end, child_pdepth) for 'sec: ( ... )' or 'sec: Some(( ... ))'."""
    for idx in range(start_idx, max(start_idx, end_idx - 2)):
        kind, val, _, _, pdepth, bdepth = tokens[idx]
        if not (kind == "ident" and val == section_name and pdepth == expected_pdepth and bdepth == 0):
            continue
        if tokens[idx + 1][0] != ":":
            continue
        inner_open_idx = None
        if tokens[idx + 2][0] == "(":
            inner_open_idx = idx + 2
        elif (
            tokens[idx + 2][0] == "ident"
            and tokens[idx + 2][1] == "Some"
            and idx + 4 < end_idx
            and tokens[idx + 3][0] == "("
            and tokens[idx + 4][0] == "("
        ):
            inner_open_idx = idx + 4
        if inner_open_idx is None:
            return None
        child_pdepth = tokens[inner_open_idx][4] + 1
        for close_idx in range(inner_open_idx + 1, end_idx):
            ekind, _, _, _, epdepth, _ = tokens[close_idx]
            if ekind == ")" and epdepth == child_pdepth:
                return inner_open_idx + 1, close_idx, child_pdepth
        raise ValueError(f"Unclosed section {section_name!r} in RON")
    return None


def _find_field_value_in_range(tokens, start_idx, end_idx, field_name, expected_pdepth):
    for idx in range(start_idx, end_idx - 1):
        kind, val, _, _, pdepth, bdepth = tokens[idx]
        if (kind == "ident" and val == field_name and pdepth == expected_pdepth and bdepth == 0
                and tokens[idx + 1][0] == ":"):
            if idx + 2 >= end_idx:
                raise ValueError(f"Missing value after field {field_name!r}")
            vtok = tokens[idx + 2]
            if vtok[0] not in ("num", "bool") and not (vtok[0] == "ident" and vtok[1] in ENUM_MODE_VALUES):
                raise ValueError(
                    f"Field {field_name!r} is non-scalar ({vtok[1]!r}); cannot sweep scalar value"
                )
            return vtok
    return None


def mutate_ron_text(text, target, field_spec, new_value):
    """Surgically update a 1-to-3 level scalar field in RON while preserving formatting & comments.

    Supports both 'section: ( ... )' and 'section: Some(( ... ))' blocks.
    Rejects unknown sections, unknown fields, non-scalar targets, and type mismatches.
    """
    target = canonical_ron_target(target)
    field_spec = str(field_spec).strip()
    if not FIELD_PATH_RE.match(field_spec):
        raise ValueError(f"Invalid RON field path: {field_spec!r}")
    new_value = str(new_value).strip()
    if not SCALAR_VALUE_RE.match(new_value):
        raise ValueError(f"Invalid RON scalar value: {new_value!r}")
    tokens = _tokenize_ron(text)
    spans_to_replace = []
    parts = field_spec.split(".")

    if len(parts) >= 2:
        cur_start, cur_end, cur_pdepth = 0, len(tokens), 1
        for sec_name in parts[:-1]:
            sec = _find_section_in_range(tokens, cur_start, cur_end, sec_name, cur_pdepth)
            if sec is None:
                raise ValueError(f"Unknown section {sec_name!r} in {target}:{field_spec}")
            cur_start, cur_end, cur_pdepth = sec
        leaf = parts[-1]
        vtok = _find_field_value_in_range(tokens, cur_start, cur_end, leaf, expected_pdepth=cur_pdepth)
        if vtok is None:
            raise ValueError(f"Unknown field {leaf!r} in section {'.'.join(parts[:-1])!r} of {target}")
        _check_scalar_compatibility(vtok[0], vtok[1], new_value, f"{target}:{field_spec}")
        spans_to_replace.append((vtok[2], vtok[3]))
    else:
        vtok = _find_field_value_in_range(tokens, 0, len(tokens), field_spec, expected_pdepth=1)
        if vtok is not None:
            _check_scalar_compatibility(vtok[0], vtok[1], new_value, f"{target}:{field_spec}")
            spans_to_replace.append((vtok[2], vtok[3]))
        elif target in ("walking-terrain", "walking-gate"):
            # Unscoped field on walking-terrain or walking-gate applies across all sections that define it.
            for idx in range(len(tokens) - 2):
                kind, sec_name, _, _, pdepth, bdepth = tokens[idx]
                if kind == "ident" and pdepth == 1 and bdepth == 0 and tokens[idx + 1][0] == ":":
                    sec = _find_section_in_range(tokens, 0, len(tokens), sec_name, 1)
                    if sec is not None:
                        sub_vtok = _find_field_value_in_range(
                            tokens, sec[0], sec[1], field_spec, expected_pdepth=sec[2]
                        )
                        if sub_vtok is not None:
                            _check_scalar_compatibility(
                                sub_vtok[0], sub_vtok[1], new_value, f"{target}:{sec_name}.{field_spec}"
                            )
                            spans_to_replace.append((sub_vtok[2], sub_vtok[3]))
            if not spans_to_replace:
                raise ValueError(f"Unknown field {field_spec!r} in {target}")
        else:
            raise ValueError(f"Unknown top-level field {field_spec!r} in {target}")

    out = text
    for start, end in sorted(spans_to_replace, reverse=True):
        out = out[:start] + new_value + out[end:]
    return out


# ---------------------------------------------------------------------------
# Smart Binary Cache (target/walking-lab-stamp.json + target/walking-lab-filecache.json)
# ---------------------------------------------------------------------------

_INCLUDE_MACRO_RE = re.compile(r'include_(?:str|bytes)!\s*\(\s*"([^"\\]+)"\s*\)')


def _scandir_collect(base_dir, rel_prefix, extensions):
    """Recursively scan directory via os.scandir reusing cached Windows DirEntry.stat()."""
    stack = [(str(base_dir), rel_prefix)]
    results = []
    while stack:
        cur_dir, cur_rel = stack.pop()
        try:
            with os.scandir(cur_dir) as it:
                for entry in it:
                    name = entry.name
                    if entry.is_dir(follow_symlinks=False):
                        if name not in ("target", ".git"):
                            stack.append((entry.path, f"{cur_rel}/{name}"))
                    elif entry.is_file(follow_symlinks=False):
                        dot = name.rfind(".")
                        if dot >= 0 and name[dot:] in extensions:
                            results.append((entry.path, f"{cur_rel}/{name}", name[dot:], entry.stat(follow_symlinks=False)))
        except OSError:
            continue
    return results


def walking_compile_fingerprints(root=None):
    """Compute crates-only SHA-256, per-data-.ron SHA-256 map, and combined rust_source_sha256.

    Caches per-file [mtime_ns, size, sha256, include_rel_list] in target/walking-lab-filecache.json
    and reuses os.scandir() DirEntry.stat() (< 20 ms warm latency on Windows).
    """
    root = Path(root or fast.ROOT)
    cache_path = root / "target/walking-lab-filecache.json"
    old_cache = {}
    if cache_path.is_file():
        try:
            loaded = json.loads(cache_path.read_text(encoding="utf-8"))
            if isinstance(loaded, dict):
                old_cache = loaded
        except (OSError, ValueError, TypeError):
            old_cache = {}

    new_cache = {}
    cache_dirty = False

    def inspect_file(path_or_str, rel_posix, suffix, st=None):
        nonlocal cache_dirty
        if st is None:
            st = os.stat(path_or_str)
        mtime_ns = int(st.st_mtime_ns)
        size = int(st.st_size)
        cached = old_cache.get(rel_posix)
        if (
            isinstance(cached, list)
            and len(cached) == 4
            and cached[0] == mtime_ns
            and cached[1] == size
            and isinstance(cached[2], str)
            and len(cached[2]) == 64
            and isinstance(cached[3], list)
        ):
            new_cache[rel_posix] = cached
            return cached[2], cached[3]

        p_obj = path_or_str if isinstance(path_or_str, Path) else Path(path_or_str)
        raw = p_obj.read_bytes()
        digest_hex = hashlib.sha256(raw).hexdigest()
        includes = []
        if suffix == ".rs":
            includes = _INCLUDE_MACRO_RE.findall(raw.decode("utf-8", errors="replace"))
        entry = [mtime_ns, size, digest_hex, includes]
        new_cache[rel_posix] = entry
        cache_dirty = True
        return digest_hex, includes

    crate_entries = []
    for name in ("Cargo.toml", "Cargo.lock", "scripts/cargo-local.ps1", "rust-toolchain", "rust-toolchain.toml"):
        p = root / name
        if p.is_file():
            crate_entries.append((str(p), name, p.suffix, p.stat()))
    for folder, extensions in [("crates", {".rs", ".toml"}), (".cargo", {".toml"})]:
        base = root / folder
        if base.is_dir():
            crate_entries.extend(_scandir_collect(base, folder, extensions))

    ron_map = {}
    data_dir = root / "data"
    if data_dir.is_dir():
        for full_p, rel_posix, suffix, st in _scandir_collect(data_dir, "data", {".ron"}):
            d_hex, _ = inspect_file(full_p, rel_posix, suffix, st)
            ron_map[rel_posix] = d_hex

    root_norm = os.path.normcase(os.path.abspath(str(root)))
    root_prefix = root_norm + os.sep
    root_abs = os.path.abspath(str(root))
    crate_digests = {}
    for full_p, rel_posix, suffix, st in crate_entries:
        d_hex, includes = inspect_file(full_p, rel_posix, suffix, st)
        crate_digests[rel_posix] = d_hex
        if suffix == ".rs" and includes:
            parent_str = os.path.dirname(os.path.abspath(full_p))
            for relative in includes:
                cand_abs = os.path.normpath(os.path.join(parent_str, relative))
                if os.path.normcase(cand_abs).startswith(root_prefix):
                    inc_rel = cand_abs[len(root_abs) + 1:].replace("\\", "/")
                    dot = inc_rel.rfind(".")
                    inc_suffix = inc_rel[dot:] if dot >= 0 else ""
                    if not inc_rel.startswith("data/") or inc_suffix != ".ron":
                        if inc_rel not in crate_digests and os.path.isfile(cand_abs):
                            inc_hex, _ = inspect_file(cand_abs, inc_rel, inc_suffix)
                            crate_digests[inc_rel] = inc_hex

    if cache_dirty or len(new_cache) != len(old_cache) or set(new_cache) != set(old_cache):
        try:
            cache_path.parent.mkdir(parents=True, exist_ok=True)
            cache_path.write_text(json.dumps(new_cache, separators=(",", ":")), encoding="utf-8")
        except OSError:
            pass

    h_crates = hashlib.sha256()
    for rel_posix in sorted(crate_digests):
        h_crates.update(rel_posix.encode("utf-8"))
        h_crates.update(bytes.fromhex(crate_digests[rel_posix]))
    crates_sha256 = h_crates.hexdigest()

    h_all = hashlib.sha256()
    h_all.update(bytes.fromhex(crates_sha256))
    for rel_posix, d in sorted(ron_map.items()):
        h_all.update(rel_posix.encode("utf-8"))
        h_all.update(bytes.fromhex(d))
    return dict(
        rust_source_sha256=h_all.hexdigest(),
        crates_sha256=crates_sha256,
        ron_hashes=ron_map,
    )


def _stamp_is_fresh(saved, fps, b_env, overridden_stock_rons):
    try:
        binary = Path(saved["binary"])
        if not binary.is_file() or fast.digest(binary) != saved["binary_sha256"]:
            return False
        if saved.get("build_environment") != b_env:
            return False
        if saved.get("rust_source_sha256") == fps["rust_source_sha256"]:
            return True
        if saved.get("crates_sha256") and saved["crates_sha256"] == fps["crates_sha256"]:
            saved_rons = saved.get("ron_hashes")
            if isinstance(saved_rons, dict):
                current_rons = fps["ron_hashes"]
                all_keys = set(saved_rons) | set(current_rons)
                non_overridden = all_keys - set(overridden_stock_rons)
                if all(saved_rons.get(k) == current_rons.get(k) for k in non_overridden):
                    return True
        return False
    except (OSError, KeyError, TypeError, ValueError):
        return False


def default_cached_binary_candidates(root=None):
    root = Path(root or fast.ROOT)
    names = ["walking_lab.exe", "walking_lab"] if os.name == "nt" else ["walking_lab", "walking_lab.exe"]
    return [root / "target/sim-test" / n for n in names]


def resolve_walking_binary(args, out_dir, env, overridden_stock_rons=()):
    """Resolve explicit, cached, or freshly built walking_lab executable."""
    if getattr(args, "binary", None):
        binary = Path(args.binary).resolve()
        if not binary.is_file():
            raise FileNotFoundError(f"Explicit --binary does not exist: {binary}")
        return dict(
            binary=binary,
            binary_sha256=fast.digest(binary),
            rust_source_sha256=walking_compile_fingerprints()["rust_source_sha256"],
            build_seconds=0.0,
            recompiled=False,
            provenance="explicit binary",
        )

    stamp_path = fast.ROOT / "target/walking-lab-stamp.json"
    fps = walking_compile_fingerprints()
    b_env = fast.build_environment(env)

    if getattr(args, "no_build", False):
        if stamp_path.is_file():
            saved = json.loads(stamp_path.read_text(encoding="utf-8"))
            if not _stamp_is_fresh(saved, fps, b_env, overridden_stock_rons):
                raise ValueError("Cached walking_lab binary is stale or modified; rerun without --no-build")
            binary = Path(saved["binary"])
            return dict(
                binary=binary,
                binary_sha256=saved["binary_sha256"],
                rust_source_sha256=fps["rust_source_sha256"],
                build_seconds=0.0,
                recompiled=False,
                provenance="verified target/walking-lab-stamp.json (--no-build)",
            )
        for candidate in default_cached_binary_candidates():
            if candidate.is_file():
                sha = fast.digest(candidate)
                return dict(
                    binary=candidate.resolve(),
                    binary_sha256=sha,
                    rust_source_sha256=fps["rust_source_sha256"],
                    build_seconds=0.0,
                    recompiled=False,
                    provenance="cached target/sim-test binary (--no-build)",
                )
        raise ValueError("Cached walking_lab binary not found; rerun without --no-build")

    if not getattr(args, "force_build", False) and stamp_path.is_file():
        try:
            saved = json.loads(stamp_path.read_text(encoding="utf-8"))
        except ValueError:
            saved = None
        if saved and _stamp_is_fresh(saved, fps, b_env, overridden_stock_rons):
            return dict(
                binary=Path(saved["binary"]),
                binary_sha256=saved["binary_sha256"],
                rust_source_sha256=fps["rust_source_sha256"],
                build_seconds=0.0,
                recompiled=False,
                provenance="smart cache hit (target/walking-lab-stamp.json)",
            )

    command = [
        "cargo", "build", "--profile", "sim-test", "--offline",
        "-p", "sim-core", "--bin", "walking_lab", "--message-format=json",
    ]
    if os.name == "nt":
        command = fast.cargo_local_command() + command[1:]
    out_dir.mkdir(parents=True, exist_ok=True)
    code, seconds, output = fast.run(command, out_dir / "walking-lab-build.log", args.build_timeout, env)
    if code:
        raise RuntimeError(f"walking_lab build failed ({code}); see walking-lab-build.log")

    artifacts = []
    for line in output.splitlines():
        try:
            item = json.loads(line)
        except ValueError:
            continue
        if (item.get("reason") == "compiler-artifact" and item.get("executable")
                and item.get("target", {}).get("name") == "walking_lab"):
            artifacts.append(item["executable"])
    if len(set(artifacts)) != 1:
        raise ValueError(f"Expected exactly one walking_lab executable, found {artifacts}")

    binary = Path(artifacts[0]).resolve()
    after_fps = walking_compile_fingerprints()
    if after_fps["rust_source_sha256"] != fps["rust_source_sha256"]:
        raise ValueError("Sources changed while building walking_lab; stamp rejected")

    binary_sha = fast.digest(binary)
    stamp = dict(
        binary=str(binary),
        binary_sha256=binary_sha,
        rust_source_sha256=fps["rust_source_sha256"],
        crates_sha256=fps["crates_sha256"],
        ron_hashes=fps["ron_hashes"],
        profile="sim-test",
        build_environment=b_env,
    )
    stamp_path.parent.mkdir(parents=True, exist_ok=True)
    stamp_path.write_text(json.dumps(stamp, indent=2), encoding="utf-8")
    return dict(
        binary=binary,
        binary_sha256=binary_sha,
        rust_source_sha256=fps["rust_source_sha256"],
        build_seconds=seconds,
        recompiled=True,
        provenance="fresh Cargo sim-test build",
    )


# ---------------------------------------------------------------------------
# Summary Normalization, 7-Component Table & Automatic Problem Attribution
# ---------------------------------------------------------------------------

def _int_field(rec, key, default=0):
    val = rec.get(key)
    return int(val) if val is not None else default


def _float_field(rec, key, default=0.0):
    val = rec.get(key)
    return float(val) if val is not None else default


def _is_biped_run(rec):
    raw_slug = str(rec.get("walker_slug") or rec.get("walker") or "").strip().lower()
    base_slug = raw_slug.split("@", 1)[0]
    return base_slug in ("commander", "walker04")


def _classify_run_replay(rec, top_replay_check):
    """Classify per-run replay evidence into distinct states:
    `passed`, `legacy_passed`, `round_trip_only`, `not_run`, `failed`, or `missing`.
    """
    explicit = rec.get("replay_status")
    if explicit is not None:
        status = str(explicit).strip()
        steps = max(
            0,
            _int_field(rec, "replay_compared_steps", _int_field(rec, "replay_steps", 0)),
        )
        if status == "passed" and steps <= 0:
            status = "round_trip_only"
        return status, steps

    if "replay_passed" not in rec:
        return "missing", 0
    if top_replay_check is False:
        return "not_run", 0
    if rec.get("replay_passed") is False:
        return "failed", max(
            0,
            _int_field(rec, "replay_compared_steps", _int_field(rec, "replay_steps", 0)),
        )
    if "replay_compared_steps" in rec or "replay_steps" in rec:
        steps = max(
            0,
            _int_field(rec, "replay_compared_steps", _int_field(rec, "replay_steps", 0)),
        )
        return ("passed" if steps > 0 else "round_trip_only"), steps
    inferred_steps = max(0, _int_field(rec, "ticks_simulated", 0) - 45)
    if inferred_steps > 0:
        return "legacy_passed", inferred_steps
    return "round_trip_only", 0


def normalize_summary(raw):
    if not isinstance(raw, dict) or raw.get("schema_version") != 1:
        raise ValueError(f"Unsupported or invalid walking_lab JSON schema: {raw.get('schema_version') if isinstance(raw, dict) else type(raw)}")
    runs = list(raw.get("runs") or [])
    if not runs:
        raise ValueError("walking_lab produced zero runs")
    top_replay_check = raw.get("replay_check")
    runs_enriched = []
    for r in runs:
        rc = dict(r)
        r_status, r_steps = _classify_run_replay(rc, top_replay_check)
        rc["replay_status"] = r_status
        rc["replay_steps"] = r_steps
        runs_enriched.append(rc)
    runs_sorted = sorted(runs_enriched, key=lambda r: (str(r.get("surface", "")), str(r.get("walker", ""))))
    totals = dict(raw.get("totals") or {})
    totals.setdefault("cases", len(runs_sorted))
    totals.setdefault("reached", sum(1 for r in runs_sorted if r.get("reached")))
    totals.setdefault("total_stalls", sum(_int_field(r, "stall_ticks", 0) for r in runs_sorted))
    totals.setdefault("total_recovery_escapes", sum(_int_field(r, "recovery_escapes", 0) for r in runs_sorted))
    totals.setdefault("total_replans", sum(_int_field(r, "replans", 0) for r in runs_sorted))
    totals.setdefault("max_tick_us", max((_int_field(r, "max_tick_us", 0) for r in runs_sorted), default=0))
    totals.setdefault("max_motor_p99_us", max((_int_field(r, "motor_p99_us", 0) for r in runs_sorted), default=0))
    totals.setdefault("max_pelvis_dy_u", max((_float_field(r, "max_pelvis_dy_u", 0.0) for r in runs_sorted), default=0.0))
    totals.setdefault("max_tilt_step_deg", max((_float_field(r, "max_tilt_step_deg", 0.0) for r in runs_sorted), default=0.0))
    totals.setdefault("total_riser_wait_ticks", sum(_int_field(r, "riser_wait_ticks", 0) for r in runs_sorted))
    totals.setdefault("max_knee_at_90pct_deg", max((_float_field(r, "max_knee_at_90pct_deg", 0.0) for r in runs_sorted), default=0.0))
    totals.setdefault(
        "max_hermite_200fps_knee_dps",
        max((float(r.get("hermite_200fps_knee_dps", r.get("max_hermite_200fps_knee_dps", 0.0)) or 0.0) for r in runs_sorted), default=0.0),
    )
    computed_balanced = all(r.get("matter_balanced") is True for r in runs_sorted)
    totals["all_matter_balanced"] = bool(totals.get("all_matter_balanced", True)) and computed_balanced

    statuses = [r["replay_status"] for r in runs_sorted]
    if "failed" in statuses:
        agg_replay_status = "failed"
    elif "missing" in statuses:
        agg_replay_status = "missing"
    elif "round_trip_only" in statuses:
        agg_replay_status = "round_trip_only"
    elif "not_run" in statuses:
        agg_replay_status = "not_run"
    elif "legacy_passed" in statuses:
        agg_replay_status = "legacy_passed"
    else:
        agg_replay_status = "passed"
    totals["replay_status"] = agg_replay_status
    totals["replay_compared_steps"] = sum(int(r["replay_steps"]) for r in runs_sorted)
    totals["min_replay_steps"] = min((int(r["replay_steps"]) for r in runs_sorted), default=0)
    computed_replays_ok = all(
        r["replay_status"] in ("passed", "legacy_passed") and int(r["replay_steps"]) > 0
        for r in runs_sorted
    )
    totals["all_replays_passed"] = bool(totals.get("all_replays_passed", True)) and computed_replays_ok
    totals.setdefault("total_gate_violations", sum(len(r.get("gate_violations") or []) for r in runs_sorted))
    totals.setdefault("total_teleport_events", sum(_int_field(r, "teleport_events", 0) for r in runs_sorted))
    totals.setdefault("total_swing_reversals", sum(_int_field(r, "swing_reversals", 0) for r in runs_sorted))
    totals.setdefault("total_planted_jumps", sum(_int_field(r, "planted_jumps", 0) for r in runs_sorted))
    totals.setdefault("total_short_stances", sum(_int_field(r, "short_stances", 0) for r in runs_sorted))
    totals.setdefault("total_shin_flips", sum(_int_field(r, "shin_flips", 0) for r in runs_sorted))
    totals.setdefault("total_trace_dropped", sum(_int_field(r, "trace_dropped", 0) for r in runs_sorted))
    totals.setdefault(
        "max_subtick_knee_rate_dps",
        max((_float_field(r, "subtick_knee_rate_max_dps", 0.0) for r in runs_sorted), default=0.0),
    )
    totals.setdefault(
        "max_ext98_ticks_pct",
        max((_float_field(r, "ext98_ticks_pct", 0.0) for r in runs_sorted), default=0.0),
    )
    if any(r.get("min_swing_ticks") is not None for r in runs_sorted):
        totals.setdefault(
            "min_swing_ticks",
            min(int(r["min_swing_ticks"]) for r in runs_sorted if r.get("min_swing_ticks") is not None),
        )
    if any(r.get("hull_contacts") is not None for r in runs_sorted):
        totals.setdefault("total_hull_contacts", sum(_int_field(r, "hull_contacts", 0) for r in runs_sorted))
    if any(r.get("retarget_orders") is not None for r in runs_sorted):
        totals.setdefault("total_retarget_orders", sum(_int_field(r, "retarget_orders", 0) for r in runs_sorted))
    if any(r.get("min_retarget_spd_pct") is not None for r in runs_sorted):
        totals.setdefault(
            "min_retarget_spd_pct",
            min(float(r["min_retarget_spd_pct"]) for r in runs_sorted if r.get("min_retarget_spd_pct") is not None),
        )
    if any(r.get("min_foot_gap_mm") is not None for r in runs_sorted):
        totals.setdefault(
            "min_foot_gap_mm",
            min(float(r["min_foot_gap_mm"]) for r in runs_sorted if r.get("min_foot_gap_mm") is not None),
        )
    out = dict(raw)
    out["runs"] = runs_sorted
    out["totals"] = totals
    return out


def _load_manifest_and_summary(entry_path):
    p = Path(entry_path)
    if p.is_dir():
        manifest_path = p / "manifest.json"
        summary_path = p / "summary.json"
    elif p.name == "manifest.json":
        manifest_path = p
        summary_path = p.with_name("summary.json")
    else:
        summary_path = p
        manifest_path = p.with_name("manifest.json")
    if not manifest_path.is_file():
        raise ValueError(f"Missing manifest.json at {manifest_path}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if not summary_path.is_file() and manifest.get("summary_json"):
        cand = Path(manifest["summary_json"])
        if cand.is_file():
            summary_path = cand
    if not summary_path.is_file():
        raise ValueError(f"Missing summary.json at {summary_path}")
    summary = normalize_summary(json.loads(summary_path.read_text(encoding="utf-8")))
    return manifest, summary


def compare_paired_manifests(pairs, require_replay=True):
    """Validate and aggregate paired (suite_id, classical_path, hybrid_path) runs.

    Enforces:
    1. Key uniqueness `(surface_slug, walker_slug)` within every suite summary.
    2. Exact key-set equality between Classical and Hybrid within every suite pair.
    3. Matching `binary_sha256` across all manifests in the publication.
    4. Verified replay execution (`replay_status in ('passed', 'legacy_passed')` and `replay_steps > 0`) when `require_replay=True`.
    """
    if not pairs:
        raise ValueError("No manifest pairs provided")

    binary_hashes = set()
    suite_rows = []
    only_hybrid = []
    only_classical = []
    both_missed = []
    both_reached_count = 0
    total_rows = 0
    classical_reached = 0
    hybrid_reached = 0
    classical_stalls = 0
    hybrid_stalls = 0
    group_orders = []

    seen_suite_ids = set()
    for suite_id, cls_path, hyb_path in pairs:
        suite_id = str(suite_id).strip()
        if not suite_id:
            raise ValueError("Empty suite_id in pair")
        if suite_id in seen_suite_ids:
            raise ValueError(f"Duplicate suite_id in pair list: {suite_id}")
        seen_suite_ids.add(suite_id)

        m_cls, s_cls = _load_manifest_and_summary(cls_path)
        m_hyb, s_hyb = _load_manifest_and_summary(hyb_path)

        for label, m, s in ((f"{suite_id}:classical", m_cls, s_cls), (f"{suite_id}:hybrid", m_hyb, s_hyb)):
            bsha = str(m.get("binary_sha256") or "").strip()
            if not bsha:
                raise ValueError(f"Missing binary_sha256 in {label}")
            binary_hashes.add(bsha)
            if require_replay:
                r_stat = s["totals"].get("replay_status", "missing")
                if not s["totals"].get("all_replays_passed", False) or r_stat not in ("passed", "legacy_passed"):
                    raise ValueError(
                        f"Unverified replay in {label}: replay_status={r_stat}, min_steps={s['totals'].get('min_replay_steps', 0)}"
                    )

        def index_runs(summary, side_label):
            by_key = {}
            for r in summary["runs"]:
                surf = str(r.get("surface_slug") or r.get("surface") or "").strip()
                walk = str(r.get("walker_slug") or r.get("walker") or "").strip()
                key = (surf, walk)
                if key in by_key:
                    raise ValueError(f"Duplicate run key {key} inside {suite_id}:{side_label}")
                by_key[key] = r
            return by_key

        cls_map = index_runs(s_cls, "classical")
        hyb_map = index_runs(s_hyb, "hybrid")
        if set(cls_map.keys()) != set(hyb_map.keys()):
            missing_in_hyb = sorted(set(cls_map.keys()) - set(hyb_map.keys()))
            missing_in_cls = sorted(set(hyb_map.keys()) - set(cls_map.keys()))
            raise ValueError(
                f"Key mismatch in suite {suite_id}: missing_in_hybrid={missing_in_hyb}, missing_in_classical={missing_in_cls}"
            )

        keys_sorted = sorted(cls_map.keys())
        s_cls_reach = 0
        s_hyb_reach = 0
        s_cls_stalls = 0
        s_hyb_stalls = 0

        # Group runs by surface within suite to compute multi-participant group order completion & last arrival tick.
        by_surface = {}
        for key in keys_sorted:
            rc = cls_map[key]
            rh = hyb_map[key]
            c_ok = bool(rc.get("reached"))
            h_ok = bool(rh.get("reached"))
            c_st = _int_field(rc, "stall_ticks", 0)
            h_st = _int_field(rh, "stall_ticks", 0)

            total_rows += 1
            classical_stalls += c_st
            hybrid_stalls += h_st
            s_cls_stalls += c_st
            s_hyb_stalls += h_st
            if c_ok:
                classical_reached += 1
                s_cls_reach += 1
            if h_ok:
                hybrid_reached += 1
                s_hyb_reach += 1

            entry = {
                "suite": suite_id,
                "scenario": str(rh.get("scenario") or m_hyb.get("scenario") or suite_id),
                "surface": str(rh.get("surface") or key[0]),
                "surface_slug": key[0],
                "walker": str(rh.get("walker") or key[1]),
                "walker_slug": key[1],
                "classical_arrival_tick": rc.get("arrival_tick"),
                "hybrid_arrival_tick": rh.get("arrival_tick"),
                "classical_stalls": c_st,
                "hybrid_stalls": h_st,
            }
            if c_ok and h_ok:
                both_reached_count += 1
            elif h_ok and not c_ok:
                only_hybrid.append(entry)
            elif c_ok and not h_ok:
                only_classical.append(entry)
            else:
                both_missed.append(entry)

            by_surface.setdefault(key[0], []).append((rc, rh))

        s_cls_groups_ok = 0
        s_hyb_groups_ok = 0
        for surf_slug, surf_pairs in sorted(by_surface.items()):
            c_all = all(bool(rc.get("reached")) for rc, _ in surf_pairs)
            h_all = all(bool(rh.get("reached")) for _, rh in surf_pairs)
            c_last = max((int(rc["arrival_tick"]) for rc, _ in surf_pairs), default=None) if c_all else None
            h_last = max((int(rh["arrival_tick"]) for _, rh in surf_pairs), default=None) if h_all else None
            if c_all:
                s_cls_groups_ok += 1
            if h_all:
                s_hyb_groups_ok += 1
            group_orders.append({
                "suite": suite_id,
                "surface_slug": surf_slug,
                "participants": len(surf_pairs),
                "classical_all_reached": c_all,
                "hybrid_all_reached": h_all,
                "classical_last_arrival_tick": c_last,
                "hybrid_last_arrival_tick": h_last,
            })

        suite_rows.append({
            "suite": suite_id,
            "scenario": str(m_hyb.get("scenario") or suite_id),
            "cases": len(keys_sorted),
            "classical_reached": s_cls_reach,
            "hybrid_reached": s_hyb_reach,
            "classical_stalls": s_cls_stalls,
            "hybrid_stalls": s_hyb_stalls,
            "groups": len(by_surface),
            "classical_groups_all_reached": s_cls_groups_ok,
            "hybrid_groups_all_reached": s_hyb_groups_ok,
            "replay_status": s_hyb["totals"]["replay_status"],
        })

    if len(binary_hashes) != 1:
        raise ValueError(f"Mismatched binary_sha256 across paired manifests: {sorted(binary_hashes)}")

    stall_delta_pct = (
        ((hybrid_stalls - classical_stalls) / classical_stalls * 100.0) if classical_stalls > 0 else 0.0
    )
    return {
        "binary_sha256": next(iter(binary_hashes)),
        "suite_count": len(suite_rows),
        "total_rows": total_rows,
        "classical_reached": classical_reached,
        "hybrid_reached": hybrid_reached,
        "delta_reached": hybrid_reached - classical_reached,
        "classical_stalls": classical_stalls,
        "hybrid_stalls": hybrid_stalls,
        "stall_delta_pct": round(stall_delta_pct, 2),
        "transitions": {
            "both_reached": both_reached_count,
            "only_hybrid": len(only_hybrid),
            "only_classical": len(only_classical),
            "both_missed": len(both_missed),
        },
        "only_hybrid_cases": only_hybrid,
        "only_classical_cases": only_classical,
        "both_missed_cases": both_missed,
        "group_orders_total": len(group_orders),
        "classical_groups_all_reached": sum(1 for g in group_orders if g["classical_all_reached"]),
        "hybrid_groups_all_reached": sum(1 for g in group_orders if g["hybrid_all_reached"]),
        "suites": suite_rows,
        "group_orders": group_orders,
    }


def publish_paired_directory(root_dir, require_replay=True):
    root = Path(root_dir)
    if not root.is_dir():
        raise ValueError(f"Paired audit directory does not exist: {root}")
    classical_dirs = {}
    hybrid_dirs = {}
    for child in sorted(root.iterdir()):
        if not child.is_dir():
            continue
        if child.name.endswith("-classical") and (child / "manifest.json").is_file():
            classical_dirs[child.name[: -len("-classical")]] = child
        elif child.name.endswith("-hybrid") and (child / "manifest.json").is_file():
            hybrid_dirs[child.name[: -len("-hybrid")]] = child
    if not classical_dirs and not hybrid_dirs:
        raise ValueError(f"No *-classical / *-hybrid manifest directories found in {root}")
    if set(classical_dirs.keys()) != set(hybrid_dirs.keys()):
        raise ValueError(
            f"Unpaired suite directories in {root}: only_classical={sorted(set(classical_dirs) - set(hybrid_dirs))}, "
            f"only_hybrid={sorted(set(hybrid_dirs) - set(classical_dirs))}"
        )
    pairs = [(suite_id, classical_dirs[suite_id], hybrid_dirs[suite_id]) for suite_id in sorted(classical_dirs.keys())]
    return compare_paired_manifests(pairs, require_replay=require_replay)


def format_paired_publication_markdown(report):
    tr = report["transitions"]
    lines = [
        f"# Paired Locomotion Audit (`binary_sha256={report['binary_sha256'][:16]}…`)",
        "",
        f"- **Rows per mode:** `{report['total_rows']}` across `{report['suite_count']}` suites",
        f"- **Participant arrivals:** Hybrid `{report['hybrid_reached']}/{report['total_rows']}` vs Classical `{report['classical_reached']}/{report['total_rows']}` (`{report['delta_reached']:+d}`)",
        f"- **Transitions:** both `{tr['both_reached']}`, Hybrid-only `+{tr['only_hybrid']}`, Classical-only `-{tr['only_classical']}`, shared misses `{tr['both_missed']}`",
        f"- **Whole-group orders reached:** Hybrid `{report['hybrid_groups_all_reached']}/{report['group_orders_total']}` vs Classical `{report['classical_groups_all_reached']}/{report['group_orders_total']}`",
        f"- **Total stall ticks:** Hybrid `{report['hybrid_stalls']}` vs Classical `{report['classical_stalls']}` (`{report['stall_delta_pct']:+.1f}%`)",
        "",
        "| Suite ID | Cases | Classical Reached | Hybrid Reached | Groups (Cls / Hyb) | Stalls (Cls -> Hyb) | Replay |",
        "|---|---:|---:|---:|---:|---:|---|",
    ]
    for s in report["suites"]:
        lines.append(
            f"| `{s['suite']}` | {s['cases']} | {s['classical_reached']}/{s['cases']} | {s['hybrid_reached']}/{s['cases']} | "
            f"{s['classical_groups_all_reached']}/{s['groups']} -> {s['hybrid_groups_all_reached']}/{s['groups']} | "
            f"{s['classical_stalls']} -> {s['hybrid_stalls']} | `{s['replay_status']}` |"
        )
    return "\n".join(lines) + "\n"


def score_summary(summary, stall_tol=0):
    """Compute Pareto locomotion feasibility & numeric quality_score (higher is better)."""
    norm = normalize_summary(summary)
    t = norm["totals"]
    runs = norm["runs"]
    cases = int(t.get("cases", len(runs)))
    reached = int(t.get("reached", 0))
    total_stalls = int(t.get("total_stalls", 0))
    total_escapes = int(t.get("total_recovery_escapes", 0))
    total_gate_violations = int(
        t.get("total_gate_violations", sum(len(r.get("gate_violations") or []) for r in runs))
    )
    has_any_run_violation = any(len(r.get("gate_violations") or []) > 0 for r in runs)
    total_teleports = int(t.get("total_teleport_events", sum(_int_field(r, "teleport_events", 0) for r in runs)))
    total_reversals = int(t.get("total_swing_reversals", sum(_int_field(r, "swing_reversals", 0) for r in runs)))
    total_short_stances = int(t.get("total_short_stances", sum(_int_field(r, "short_stances", 0) for r in runs)))
    total_planted_jumps = int(t.get("total_planted_jumps", sum(_int_field(r, "planted_jumps", 0) for r in runs)))
    total_shin_flips = int(t.get("total_shin_flips", sum(_int_field(r, "shin_flips", 0) for r in runs)))
    total_window_rejections = int(
        t.get("total_window_rejections", sum(_int_field(r, "window_rejections", 0) for r in runs))
    )
    max_subtick_knee_dps = float(
        t.get(
            "max_subtick_knee_rate_dps",
            max((_float_field(r, "subtick_knee_rate_max_dps", 0.0) for r in runs), default=0.0),
        )
    )
    max_ext98_pct = float(
        t.get(
            "max_ext98_ticks_pct",
            max((_float_field(r, "ext98_ticks_pct", 0.0) for r in runs), default=0.0),
        )
    )
    matter_ok = bool(t.get("all_matter_balanced", True))
    replay_ok = bool(t.get("all_replays_passed", True))
    feasible = (
        cases > 0
        and reached == cases
        and total_stalls <= stall_tol
        and total_escapes == 0
        and total_gate_violations == 0
        and not has_any_run_violation
        and matter_ok
        and replay_ok
    )
    mean_spd_pct = (
        sum(_float_field(r, "mean_spd_pct", 0.0) for r in runs) / len(runs)
        if runs else 0.0
    )
    score = (
        100.0
        + 0.35 * mean_spd_pct
        - 4.0 * float(t.get("max_pelvis_dy_u", 0.0))
        - 1.5 * float(t.get("max_tilt_step_deg", 0.0))
        - 2.0 * float(t.get("total_riser_wait_ticks", 0))
        - 0.02 * float(t.get("max_hermite_200fps_knee_dps", 0.0))
        - 0.001 * float(t.get("max_motor_p99_us", 0))
        - 25.0 * float(total_teleports)
        - 12.0 * float(total_reversals)
        - 4.0 * float(total_short_stances)
        - 15.0 * float(total_planted_jumps)
        - 25.0 * float(total_shin_flips)
        - 0.03 * max_subtick_knee_dps
        - 1.5 * max_ext98_pct
        - 0.01 * float(total_window_rejections)
    )
    if not feasible:
        unreached = max(0, cases - reached)
        excess_stalls = max(0, total_stalls - stall_tol)
        score -= (
            10000.0
            + 500.0 * unreached
            + 10.0 * excess_stalls
            + 50.0 * total_escapes
            + 100.0 * max(total_gate_violations, 1 if has_any_run_violation else 0)
        )
    return dict(
        feasible=feasible,
        quality_score=round(score, 4),
        mean_spd_pct=round(mean_spd_pct, 3),
    )


def diagnose_summary(summary):
    """Map metric anomalies directly to the responsible 7-component engine source module."""
    findings = []
    top_scenario = summary.get("scenario")
    for r in summary["runs"]:
        case = f"{r.get('surface')}/{r.get('walker')}"
        scenario = r.get("scenario") or top_scenario or "solo"
        is_biped = _is_biped_run(r)
        gate_viols = [str(v) for v in (r.get("gate_violations") or [])]
        gate_viols_lower = [v.lower() for v in gate_viols]
        has_ik_gate_viol = any(
            any(tok in gv for tok in ("knee_delta", "shin_flip", "ext98", "max_ext", "2bone", "ik"))
            for gv in gate_viols_lower
        )
        has_subtick_gate_viol = any(
            any(tok in gv for tok in ("subtick_knee", "subtick_foot", "200fps"))
            for gv in gate_viols_lower
        )
        has_phase_gate_viol = any(
            any(
                tok in gv
                for tok in (
                    "short_stance",
                    "min_swing",
                    "ds_ticks",
                    "min_ds",
                    "duty_dev",
                    "stance_asym",
                    "urgent_lift",
                )
            )
            for gv in gate_viols_lower
        )

        if not r.get("reached", False):
            findings.append(dict(
                case=case, component="1-Route", severity="error",
                metric="reached", value=False,
                module="crates/nav/src/vehicle/ + data/range-navigation.ron",
                detail=f"Failed to reach goal in {r.get('ticks_simulated')} ticks (replans={r.get('replans', 0)}, escapes={r.get('recovery_escapes', 0)})",
            ))
        if _int_field(r, "recovery_escapes", 0) > 0:
            findings.append(dict(
                case=case, component="1-Route", severity="warn",
                metric="recovery_escapes", value=r.get("recovery_escapes"),
                module="crates/nav/src/vehicle/ + data/range-navigation.ron",
                detail="Escape maneuver cycle triggered; inspect corridor clearance or grade refusal",
            ))
        if (
            scenario in ("retarget", "stop-reverse-spam", "slalom")
            and _int_field(r, "retarget_orders", 0) > 0
            and r.get("min_retarget_spd_pct") is not None
            and _float_field(r, "min_retarget_spd_pct", 100.0) < 25.0
        ):
            findings.append(dict(
                case=case, component="1-Route", severity="warn",
                metric="min_retarget_spd_pct", value=r.get("min_retarget_spd_pct"),
                module="crates/nav/src/vehicle/ + data/range-navigation.ron",
                detail=(
                    f"Live re-order speed dip (min_retarget_spd_pct={_float_field(r, 'min_retarget_spd_pct', 0.0):.1f}% "
                    f"across {_int_field(r, 'retarget_orders', 0)} retargets); inspect retarget_units or search_start_budget"
                ),
            ))
        if _int_field(r, "stall_ticks", 0) > 0:
            causes = r.get("stall_causes") or {}
            findings.append(dict(
                case=case, component="2-Steering", severity="error",
                metric="stall_ticks", value=r.get("stall_ticks"),
                module="crates/sim-core/src/range_steering.rs + crates/sim-core/src/range_motion.rs",
                detail=f"Forward progress stalled (causes={causes})",
            ))
        if scenario in ("squad", "crossing", "bridge-2v2") and _int_field(r, "hull_contacts", 0) > 60:
            findings.append(dict(
                case=case, component="2-Steering", severity="warn",
                metric="hull_contacts", value=r.get("hull_contacts"),
                module="crates/sim-core/src/range_steering.rs + crates/sim-core/src/traffic_index.rs",
                detail=f"Sustained multi-walker crowding ({_int_field(r, 'hull_contacts', 0)} hull_contacts in {scenario}); inspect separation or passing clearance",
            ))
        if _int_field(r, "start_delay", 0) > 8:
            findings.append(dict(
                case=case, component="2-Steering", severity="warn",
                metric="start_delay", value=r.get("start_delay"),
                module="crates/sim-core/src/range_steering.rs",
                detail="Slow initial departure (>8 ticks); check initial search slice or turn-alignment gate",
            ))

        if is_biped and r.get("xcom_margin_mm") is not None:
            if _float_field(r, "xcom_margin_mm", 0.0) < 0.0:
                findings.append(dict(
                    case=case, component="3-Suspension/CoM", severity="warn",
                    metric="xcom_margin_mm", value=r.get("xcom_margin_mm"),
                    module="crates/sim-core/src/range_motion.rs + crates/sim-core/src/gait.rs",
                    detail=(
                        f"Biped dynamic XcoM capture point outside stance support "
                        f"(xcom_margin_mm={_float_field(r, 'xcom_margin_mm', 0.0):.1f}mm < 0)"
                    ),
                ))
        elif _float_field(r, "min_com_margin_mm", 0.0) < 0.0:
            findings.append(dict(
                case=case, component="3-Suspension/CoM", severity="warn",
                metric="min_com_margin_mm", value=r.get("min_com_margin_mm"),
                module="crates/sim-core/src/range_motion.rs + crates/sim-core/src/gait.rs",
                detail="CoM projected outside 2D Ready support polygon; inspect support duty or limp sway",
            ))

        if _float_field(r, "max_pelvis_dy_u", 0.0) > 0.45 or _float_field(r, "max_tilt_step_deg", 0.0) > 8.0:
            findings.append(dict(
                case=case, component="3-Suspension/CoM", severity="warn",
                metric="pelvis_smoothness",
                value=f"dy={_float_field(r, 'max_pelvis_dy_u', 0.0):.3f}u, tilt={_float_field(r, 'max_tilt_step_deg', 0.0):.2f}deg",
                module="crates/sim-core/src/range_motion.rs",
                detail="Abrupt pelvis height step or hull normal slew across tick boundary",
            ))
        if _int_field(r, "riser_wait_ticks", 0) > 0 or _int_field(r, "zero_ready_ticks", 0) > 0:
            findings.append(dict(
                case=case, component="4-Gait/Foothold", severity="warn",
                metric="riser_wait_ticks", value=_int_field(r, "riser_wait_ticks", 0),
                module="crates/sim-core/src/gait.rs + data/walking-terrain.ron",
                detail=f"Riser wait={_int_field(r, 'riser_wait_ticks', 0)}, zero_ready={_int_field(r, 'zero_ready_ticks', 0)}; inspect step_pct/sole_ready_pct",
            ))

        short_stances = _int_field(r, "short_stances", 0)
        urgent_share = _float_field(r, "urgent_lift_share_pct", 0.0)
        if short_stances > 0 or urgent_share > 25.0 or has_phase_gate_viol:
            findings.append(dict(
                case=case,
                component="4-Gait/Phase",
                severity="error",
                metric="short_stances" if short_stances > 0 else "urgent_lift_share_pct",
                value=short_stances if short_stances > 0 else urgent_share,
                module="crates/sim-core/src/gait.rs + crates/sim-core/src/range_motion.rs",
                detail=(
                    f"Phase-starved / stutter gait: short_stances={short_stances}, "
                    f"urgent_lift_share={urgent_share:.1f}%, min_swing_ticks={r.get('min_swing_ticks')}, "
                    f"ds_ticks_min={r.get('ds_ticks_min')}, duty_dev_pts={_float_field(r, 'duty_dev_pts', 0.0):.1f}"
                ),
            ))

        swing_reversals = _int_field(r, "swing_reversals", 0)
        if swing_reversals > 0:
            findings.append(dict(
                case=case,
                component="4-Gait/Retarget",
                severity="error",
                metric="swing_reversals",
                value=swing_reversals,
                module="crates/sim-core/src/gait.rs + crates/sim-core/src/range_motion.rs",
                detail=(
                    f"Mid-swing foot velocity reversal ({swing_reversals} reversals, "
                    f"max_swing_jerk={_float_field(r, 'max_swing_jerk_mm', 0.0):.1f}mm); "
                    f"inspect fit_walker_landing_side two-frame clamp or uncompensated goal rewrites"
                ),
            ))

        teleport_events = _int_field(r, "teleport_events", 0)
        if teleport_events > 0:
            findings.append(dict(
                case=case,
                component="5-FootAnchor/6-2BoneIK",
                severity="error",
                metric="teleport_events",
                value=teleport_events,
                module="crates/sim-core/src/gait.rs + crates/sim-core/src/range_motion.rs",
                detail=(
                    f"Single-tick 3D ankle teleport ({teleport_events} events, "
                    f"max_foot_step_3d={_float_field(r, 'max_foot_step_3d_mm', 0.0):.1f}mm); "
                    f"inspect airborne shin-guard fallback, fit_takeoff, or late landing snap"
                ),
            ))

        planted_jumps = _int_field(r, "planted_jumps", 0)
        if planted_jumps > 0:
            findings.append(dict(
                case=case,
                component="5-FootAnchor",
                severity="error",
                metric="planted_jumps",
                value=planted_jumps,
                module="crates/sim-core/src/gait.rs",
                detail=(
                    f"Planted-to-planted ankle snap ({planted_jumps} jumps, "
                    f"max_slide={_float_field(r, 'max_planted_slide_mm', 0.0):.1f}mm); "
                    f"inspect Reproject/SideGuard/LaneFit without recovery swing"
                ),
            ))

        if _float_field(r, "max_planted_slide_mm", 0.0) > 25.0 or _float_field(r, "max_contact_error_mm", 0.0) > 80.0:
            findings.append(dict(
                case=case, component="5-FootAnchor", severity="warn",
                metric="max_planted_slide_mm", value=_float_field(r, "max_planted_slide_mm", 0.0),
                module="crates/sim-core/src/gait.rs",
                detail=f"Planted foot slip={_float_field(r, 'max_planted_slide_mm', 0.0):.1f}mm, contact_err={_float_field(r, 'max_contact_error_mm', 0.0):.1f}mm",
            ))
        if r.get("min_foot_gap_mm") is not None and _float_field(r, "min_foot_gap_mm", 0.0) < -15.0:
            findings.append(dict(
                case=case, component="5-FootAnchor", severity="warn",
                metric="min_foot_gap_mm", value=r.get("min_foot_gap_mm"),
                module="crates/sim-core/src/gait.rs + crates/sim-core/src/range_motion.rs",
                detail=f"Underground foot sole penetration (min_foot_gap_mm={_float_field(r, 'min_foot_gap_mm', 0.0):.1f}mm < -15.0mm); inspect sole_bottom or floor settlement",
            ))

        max_ext_pct = _float_field(r, "max_ext_pct", 0.0)
        ext98_pct = _float_field(r, "ext98_ticks_pct", 0.0)
        shin_flips = _int_field(r, "shin_flips", 0)
        knee_delta_deg = _float_field(r, "max_knee_delta_deg", 0.0)
        knee_delta_swing_deg = _float_field(r, "max_knee_delta_swing_deg", 0.0)
        knee_delta_stance_deg = _float_field(r, "max_knee_delta_stance_deg", 0.0)
        if (
            max_ext_pct >= 98.0
            or ext98_pct > 1.0
            or shin_flips > 0
            or knee_delta_swing_deg > 30.0
            or knee_delta_deg > 45.0
            or has_ik_gate_viol
        ):
            ik_severity = (
                "error"
                if (shin_flips > 0 or ext98_pct > 3.0 or has_ik_gate_viol)
                else "warn"
            )
            findings.append(dict(
                case=case,
                component="6-2BoneIK",
                severity=ik_severity,
                metric="shin_flips" if shin_flips > 0 else ("ext98_ticks_pct" if ext98_pct > 1.0 else "max_ext_pct"),
                value=shin_flips if shin_flips > 0 else (ext98_pct if ext98_pct > 1.0 else max_ext_pct),
                module="crates/sim-core/src/gait.rs + crates/render/src/gait.rs + data/walker-rig.ron",
                detail=(
                    f"Near-singular leg extension ({max_ext_pct:.1f}%, ext98_ticks={ext98_pct:.1f}%) "
                    f"or knee snap/flip (shin_flips={shin_flips}, dknee_swing={knee_delta_swing_deg:.1f}deg, "
                    f"dknee_stance={knee_delta_stance_deg:.1f}deg, dknee={knee_delta_deg:.1f}deg)"
                ),
            ))

        if _int_field(r, "motor_p99_us", 0) > 500:
            findings.append(dict(
                case=case, component="7-CPU/SubTick", severity="warn",
                metric="motor_p99_us", value=_int_field(r, "motor_p99_us", 0),
                module="crates/sim-core/src/range_motion.rs",
                detail=f"High motor P99={r.get('motor_p99_us')}us; inspect foothold candidate probes",
            ))

        subtick_knee_dps = _float_field(r, "subtick_knee_rate_max_dps", 0.0)
        subtick_foot_acc = _float_field(r, "subtick_foot_accel_max_mps2", 0.0)
        subtick_knee_cap = 450.0 if is_biped else 700.0
        subtick_acc_cap = 40.0 if is_biped else 80.0
        if subtick_knee_dps > subtick_knee_cap or subtick_foot_acc > subtick_acc_cap or has_subtick_gate_viol:
            findings.append(dict(
                case=case,
                component="7-SubTick200FPS",
                severity="error",
                metric="subtick_knee_rate_max_dps",
                value=subtick_knee_dps,
                module="crates/render/src/gait.rs + crates/render/src/bin/blast/moving.rs",
                detail=(
                    f"200 FPS swing+stance sub-tick whip: knee_rate={subtick_knee_dps:.1f}deg/s, "
                    f"foot_accel={subtick_foot_acc:.1f}m/s^2"
                ),
            ))

        if _float_field(r, "hermite_hull_vel_kink_u_s", 0.0) > 0.05 or _float_field(r, "hermite_200fps_knee_dps", 0.0) > 720.0:
            findings.append(dict(
                case=case, component="7-CPU/SubTick", severity="warn",
                metric="hermite_200fps_knee_dps", value=_float_field(r, "hermite_200fps_knee_dps", 0.0),
                module="crates/render/src/gait.rs",
                detail="200 FPS sub-tick Hermite velocity kink or excessive knee angular rate",
            ))
        if not r.get("replay_passed", True) or not r.get("matter_balanced", True):
            findings.append(dict(
                case=case, component="Determinism/Matter", severity="error",
                metric="invariants",
                value=f"replay={r.get('replay_passed')}, matter={r.get('matter_balanced')}",
                module="crates/sim-core/src/blast.rs + crates/sim-core/src/range_motion.rs",
                detail="Snapshot/restore state hash divergence or matter conservation imbalance",
            ))
    return findings


def format_summary_report(summary, findings):
    lines = []
    t = summary["totals"]
    runs = summary["runs"]
    show_foot_gap = any(r.get("min_foot_gap_mm") is not None for r in runs)
    show_contacts = any(
        (r.get("scenario") in ("squad", "crossing", "bridge-2v2")) or _int_field(r, "hull_contacts", 0) > 0
        for r in runs
    )
    show_retarget = any(
        (r.get("scenario") in ("retarget", "stop-reverse-spam", "slalom")) or _int_field(r, "retarget_orders", 0) > 0
        for r in runs
    )
    extra_hdr = ""
    if show_foot_gap:
        extra_hdr += f" {'FootGap':>7}"
    if show_contacts:
        extra_hdr += f" {'HullCnt':>7}"
    if show_retarget:
        extra_hdr += f" {'Retarg':>6} {'RetSpd%':>7}"
    header = (
        f"{'Case':<28} {'Reach':<7} {'Arr':>4} {'Stall':>5} {'Spd%':>6} "
        f"{'PelvDy':>7} {'Tilt°':>6} {'CoMmm':>7} {'RWait':>5} "
        f"{'Ext%':>5} {'Telep':>5} {'SwRev':>5} {'ShStn':>5} {'MinSw':>5} "
        f"{'SwKn°/s':>8} {'GateViol':>8} {'Herm°/s':>8} {'MotP99':>7}{extra_hdr}"
    )
    lines.append(header)
    lines.append("-" * len(header))
    for r in runs:
        case = f"{r.get('surface_slug') or r.get('surface')}/{r.get('walker_slug') or r.get('walker')}"
        reach = "OK" if r.get("reached") else "FAIL"
        arr = str(r.get("arrival_tick") if r.get("arrival_tick") is not None else "-")
        com_val = (
            _float_field(r, "xcom_margin_mm", 0.0)
            if (_is_biped_run(r) and r.get("xcom_margin_mm") is not None)
            else _float_field(r, "min_com_margin_mm", 0.0)
        )
        min_sw_str = str(int(r["min_swing_ticks"])) if r.get("min_swing_ticks") is not None else "-"
        sw_kn_dps = _float_field(r, "subtick_knee_rate_max_dps", 0.0)
        gate_viol_n = len(r.get("gate_violations") or [])
        extra_row = ""
        if show_foot_gap:
            fg = r.get("min_foot_gap_mm")
            extra_row += f" {(f'{float(fg):.1f}' if fg is not None else '-'):>7}"
        if show_contacts:
            extra_row += f" {_int_field(r, 'hull_contacts', 0):>7}"
        if show_retarget:
            rs = r.get("min_retarget_spd_pct")
            extra_row += f" {_int_field(r, 'retarget_orders', 0):>6} {(f'{float(rs):.1f}' if rs is not None else '-'):>7}"
        lines.append(
            f"{case:<28.28} {reach:<7} {arr:>4} {_int_field(r, 'stall_ticks', 0):>5} "
            f"{_float_field(r, 'mean_spd_pct', 0.0):>6.1f} {_float_field(r, 'max_pelvis_dy_u', 0.0):>7.3f} "
            f"{_float_field(r, 'max_tilt_step_deg', 0.0):>6.2f} {com_val:>7.1f} "
            f"{_int_field(r, 'riser_wait_ticks', 0):>5} {_float_field(r, 'max_ext_pct', 0.0):>5.1f} "
            f"{_int_field(r, 'teleport_events', 0):>5} {_int_field(r, 'swing_reversals', 0):>5} "
            f"{_int_field(r, 'short_stances', 0):>5} {min_sw_str:>5} "
            f"{sw_kn_dps:>8.1f} {gate_viol_n:>8} "
            f"{_float_field(r, 'hermite_200fps_knee_dps', 0.0):>8.1f} {_int_field(r, 'motor_p99_us', 0):>7}{extra_row}"
        )
    lines.append("-" * len(header))
    extra_totals = ""
    if show_foot_gap and "min_foot_gap_mm" in t:
        extra_totals += f" | min_foot_gap={float(t['min_foot_gap_mm']):.1f}mm"
    if show_contacts:
        extra_totals += f" | hull_contacts={int(t.get('total_hull_contacts', 0))}"
    if show_retarget:
        extra_totals += f" | retarget_orders={int(t.get('total_retarget_orders', 0))}"
        if "min_retarget_spd_pct" in t:
            extra_totals += f" | min_retarget_spd={float(t['min_retarget_spd_pct']):.1f}%"
    lines.append(
        f"Totals: reached {t['reached']}/{t['cases']} | stalls={t['total_stalls']} | "
        f"escapes={t['total_recovery_escapes']} | riser_wait={t['total_riser_wait_ticks']} | "
        f"teleports={t.get('total_teleport_events', 0)} | sw_rev={t.get('total_swing_reversals', 0)} | "
        f"short_stances={t.get('total_short_stances', 0)} | "
        f"max_sw_knee_dps={float(t.get('max_subtick_knee_rate_dps', 0.0)):.1f} | "
        f"gate_violations={t.get('total_gate_violations', 0)} | "
        f"max_pelvis_dy={t['max_pelvis_dy_u']:.3f}u | max_tilt={t['max_tilt_step_deg']:.2f}deg | "
        f"motor_p99_max={t['max_motor_p99_us']}us | matter={t['all_matter_balanced']} | replay={t['all_replays_passed']}{extra_totals}"
    )
    if findings:
        lines.append("\nAutomatic 7-Component Problem Attribution:")
        for f in findings:
            lines.append(
                f"  [{f['severity'].upper()}] {f['case']} ({f['component']} -> {f['module']}): {f['detail']}"
            )
    else:
        lines.append("7-Component Attribution: all cases nominal (0 anomalies).")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# A/B Baseline Save, Diff & Regression Gate
# ---------------------------------------------------------------------------

def save_baseline(summary, path):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    normalized = normalize_summary(summary)
    path.write_text(json.dumps(normalized, ensure_ascii=False, indent=2), encoding="utf-8")
    return normalized


def diff_summaries(baseline_raw, current_raw):
    base = normalize_summary(baseline_raw)
    cur = normalize_summary(current_raw)
    base_map = {(r["surface"], r["walker"]): r for r in base["runs"]}
    cur_map = {(r["surface"], r["walker"]): r for r in cur["runs"]}

    missing_cases = [f"{s}/{w}" for (s, w) in sorted(set(base_map) - set(cur_map))]
    extra_cases = [f"{s}/{w}" for (s, w) in sorted(set(cur_map) - set(base_map))]
    matched_keys = sorted(set(base_map) & set(cur_map))

    cases = []
    for key in matched_keys:
        b = base_map[key]
        c = cur_map[key]
        b_arr, c_arr = b.get("arrival_tick"), c.get("arrival_tick")
        d_arr = (int(c_arr) - int(b_arr)) if (b_arr is not None and c_arr is not None) else None
        b_msw, c_msw = b.get("min_swing_ticks"), c.get("min_swing_ticks")
        d_msw = (int(c_msw) - int(b_msw)) if (b_msw is not None and c_msw is not None) else None
        c_viols = list(c.get("gate_violations") or [])
        b_viols = list(b.get("gate_violations") or [])
        cases.append({
            "surface": key[0],
            "walker": key[1],
            "reached_before": bool(b.get("reached")),
            "reached_now": bool(c.get("reached")),
            "Δstalls": _int_field(c, "stall_ticks", 0) - _int_field(b, "stall_ticks", 0),
            "Δarrival": d_arr,
            "Δmean_spd_pct": round(_float_field(c, "mean_spd_pct", 0.0) - _float_field(b, "mean_spd_pct", 0.0), 3),
            "Δmotor_p99_us": _int_field(c, "motor_p99_us", 0) - _int_field(b, "motor_p99_us", 0),
            "Δmax_pelvis_dy_u": round(_float_field(c, "max_pelvis_dy_u", 0.0) - _float_field(b, "max_pelvis_dy_u", 0.0), 4),
            "Δmax_tilt_step_deg": round(_float_field(c, "max_tilt_step_deg", 0.0) - _float_field(b, "max_tilt_step_deg", 0.0), 4),
            "Δriser_wait_ticks": _int_field(c, "riser_wait_ticks", 0) - _int_field(b, "riser_wait_ticks", 0),
            "Δmax_knee_at_90pct_deg": round(_float_field(c, "max_knee_at_90pct_deg", 0.0) - _float_field(b, "max_knee_at_90pct_deg", 0.0), 3),
            "Δhermite_200fps_knee_dps": round(_float_field(c, "hermite_200fps_knee_dps", 0.0) - _float_field(b, "hermite_200fps_knee_dps", 0.0), 3),
            "Δteleport_events": _int_field(c, "teleport_events", 0) - _int_field(b, "teleport_events", 0),
            "Δswing_reversals": _int_field(c, "swing_reversals", 0) - _int_field(b, "swing_reversals", 0),
            "Δshort_stances": _int_field(c, "short_stances", 0) - _int_field(b, "short_stances", 0),
            "Δplanted_jumps": _int_field(c, "planted_jumps", 0) - _int_field(b, "planted_jumps", 0),
            "Δmin_swing_ticks": d_msw,
            "Δsubtick_knee_rate_max_dps": round(_float_field(c, "subtick_knee_rate_max_dps", 0.0) - _float_field(b, "subtick_knee_rate_max_dps", 0.0), 3),
            "Δext98_ticks_pct": round(_float_field(c, "ext98_ticks_pct", 0.0) - _float_field(b, "ext98_ticks_pct", 0.0), 3),
            "Δgate_violations": len(c_viols) - len(b_viols),
            "gate_violations_now": c_viols,
            "hash_same": str(c.get("state_hash", "")) == str(b.get("state_hash", "")),
            "state_hash_before": b.get("state_hash"),
            "state_hash_now": c.get("state_hash"),
        })

    bt, ct = base["totals"], cur["totals"]
    totals_delta = {
        "Δreached": int(ct["reached"]) - int(bt["reached"]),
        "Δtotal_stalls": int(ct["total_stalls"]) - int(bt["total_stalls"]),
        "Δtotal_recovery_escapes": int(ct["total_recovery_escapes"]) - int(bt["total_recovery_escapes"]),
        "Δtotal_replans": int(ct["total_replans"]) - int(bt["total_replans"]),
        "Δmax_motor_p99_us": int(ct["max_motor_p99_us"]) - int(bt["max_motor_p99_us"]),
        "Δmax_pelvis_dy_u": round(float(ct["max_pelvis_dy_u"]) - float(bt["max_pelvis_dy_u"]), 4),
        "Δmax_tilt_step_deg": round(float(ct["max_tilt_step_deg"]) - float(bt["max_tilt_step_deg"]), 4),
        "Δtotal_riser_wait_ticks": int(ct["total_riser_wait_ticks"]) - int(bt["total_riser_wait_ticks"]),
        "Δmax_knee_at_90pct_deg": round(float(ct["max_knee_at_90pct_deg"]) - float(bt["max_knee_at_90pct_deg"]), 3),
        "Δmax_hermite_200fps_knee_dps": round(float(ct["max_hermite_200fps_knee_dps"]) - float(bt["max_hermite_200fps_knee_dps"]), 3),
        "Δtotal_teleport_events": int(ct.get("total_teleport_events", 0)) - int(bt.get("total_teleport_events", 0)),
        "Δtotal_swing_reversals": int(ct.get("total_swing_reversals", 0)) - int(bt.get("total_swing_reversals", 0)),
        "Δtotal_short_stances": int(ct.get("total_short_stances", 0)) - int(bt.get("total_short_stances", 0)),
        "Δtotal_planted_jumps": int(ct.get("total_planted_jumps", 0)) - int(bt.get("total_planted_jumps", 0)),
        "Δmax_subtick_knee_rate_dps": round(float(ct.get("max_subtick_knee_rate_dps", 0.0)) - float(bt.get("max_subtick_knee_rate_dps", 0.0)), 3),
        "Δtotal_gate_violations": int(ct.get("total_gate_violations", 0)) - int(bt.get("total_gate_violations", 0)),
        "all_hashes_same": bool(cases) and not missing_cases and not extra_cases and all(c["hash_same"] for c in cases),
    }
    return {
        "schema_version": 1,
        "matched_cases": len(cases),
        "missing_cases": missing_cases,
        "extra_cases": extra_cases,
        "totals_delta": totals_delta,
        "cases": cases,
    }


def format_diff_table(diff):
    lines = ["\nA/B Baseline Comparison:"]
    header = (
        f"{'Case':<28} {'Reach':<9} {'Δstalls':>7} {'Δarr':>6} {'Δspd%':>7} "
        f"{'Δmotµs':>7} {'Δpelv':>8} {'Δtilt°':>8} {'Δrwait':>6} "
        f"{'Telep':>6} {'SwRev':>6} {'ShStn':>6} {'MinSw':>6} {'SwKn°/s':>9} {'GateViol':>8} "
        f"{'Δk90°':>7} {'Δh200':>8} {'Hash':<5}"
    )
    lines.append(header)
    lines.append("-" * len(header))
    for c in diff["cases"]:
        name = f"{c['surface']}/{c['walker']}"
        reach = f"{int(c['reached_before'])}->{int(c['reached_now'])}"
        d_arr = f"{c['Δarrival']:+d}" if c["Δarrival"] is not None else "n/a"
        d_msw = f"{c['Δmin_swing_ticks']:+d}" if c.get("Δmin_swing_ticks") is not None else "n/a"
        h = "SAME" if c["hash_same"] else "DIFF"
        lines.append(
            f"{name:<28.28} {reach:<9} {c['Δstalls']:>+7d} {d_arr:>6} {c['Δmean_spd_pct']:>+7.2f} "
            f"{c['Δmotor_p99_us']:>+7d} {c['Δmax_pelvis_dy_u']:>+8.4f} {c['Δmax_tilt_step_deg']:>+8.4f} "
            f"{c['Δriser_wait_ticks']:>+6d} "
            f"{c.get('Δteleport_events', 0):>+6d} {c.get('Δswing_reversals', 0):>+6d} "
            f"{c.get('Δshort_stances', 0):>+6d} {d_msw:>6} "
            f"{c.get('Δsubtick_knee_rate_max_dps', 0.0):>+9.2f} {c.get('Δgate_violations', 0):>+8d} "
            f"{c['Δmax_knee_at_90pct_deg']:>+7.2f} "
            f"{c['Δhermite_200fps_knee_dps']:>+8.2f} {h:<5}"
        )
    td = diff["totals_delta"]
    lines.append("-" * len(header))
    lines.append(
        f"Summary Δ: reached={td['Δreached']:+d}, stalls={td['Δtotal_stalls']:+d}, "
        f"teleports={td.get('Δtotal_teleport_events', 0):+d}, "
        f"sw_rev={td.get('Δtotal_swing_reversals', 0):+d}, "
        f"short_stances={td.get('Δtotal_short_stances', 0):+d}, "
        f"sw_knee_dps={td.get('Δmax_subtick_knee_rate_dps', 0.0):+.2f}, "
        f"gate_violations={td.get('Δtotal_gate_violations', 0):+d}, "
        f"pelvis_dy={td['Δmax_pelvis_dy_u']:+.4f}u, tilt={td['Δmax_tilt_step_deg']:+.4f}deg, "
        f"riser_wait={td['Δtotal_riser_wait_ticks']:+d}, all_hashes_same={td['all_hashes_same']}"
    )
    return "\n".join(lines)


def evaluate_gate(
    current_summary,
    diff=None,
    stall_tol=0,
    pelvis_tol=0.0,
    tilt_tol=0.0,
    ignore_twitch_gate=False,
    require_replay=None,
):
    """Evaluate regression gate; returns (passed: bool, failures: list[str])."""
    cur = normalize_summary(current_summary)
    ct = cur["totals"]
    failures = []

    if not ct.get("all_matter_balanced", False):
        failures.append("all_matter_balanced is False")

    replay_expected = bool(require_replay) if require_replay is not None else (cur.get("replay_check") is not False)
    replay_status = ct.get("replay_status", "missing")
    if replay_expected:
        if not ct.get("all_replays_passed", False) or replay_status not in ("passed", "legacy_passed"):
            failures.append(
                f"all_replays_passed is False (replay_status={replay_status}, min_steps={ct.get('min_replay_steps', 0)})"
            )
    elif replay_status == "failed":
        failures.append("all_replays_passed is False (replay_status=failed)")
    if int(ct.get("total_recovery_escapes", 0)) > 0:
        failures.append(f"total_recovery_escapes={ct['total_recovery_escapes']} > 0")

    if not ignore_twitch_gate:
        any_run_violations = False
        for r in cur["runs"]:
            violations = list(r.get("gate_violations") or [])
            if violations:
                any_run_violations = True
                label = f"{r.get('surface')}/{r.get('walker')}"
                for viol in violations:
                    failures.append(f"{label} gate_violation: {viol}")
        if not any_run_violations and int(ct.get("total_gate_violations", 0)) > 0:
            failures.append(f"total_gate_violations={ct['total_gate_violations']} > 0")

    if diff is not None:
        if diff["missing_cases"]:
            failures.append(f"Missing baseline cases: {diff['missing_cases']}")
        if diff["totals_delta"]["Δreached"] < 0:
            failures.append(f"Total reached dropped ({diff['totals_delta']['Δreached']:+d})")
        if diff["totals_delta"]["Δtotal_stalls"] > stall_tol:
            failures.append(
                f"total_stalls increased by {diff['totals_delta']['Δtotal_stalls']:+d} (tolerance {stall_tol})"
            )
        if diff["totals_delta"]["Δmax_pelvis_dy_u"] > pelvis_tol + 1e-6:
            failures.append(
                f"max_pelvis_dy_u increased by {diff['totals_delta']['Δmax_pelvis_dy_u']:+.4f} (tolerance {pelvis_tol})"
            )
        if diff["totals_delta"]["Δmax_tilt_step_deg"] > tilt_tol + 1e-6:
            failures.append(
                f"max_tilt_step_deg increased by {diff['totals_delta']['Δmax_tilt_step_deg']:+.4f} (tolerance {tilt_tol})"
            )
        for c in diff["cases"]:
            label = f"{c['surface']}/{c['walker']}"
            if c["reached_before"] and not c["reached_now"]:
                failures.append(f"{label}: reached regressed True -> False")
            if c["Δstalls"] > stall_tol:
                failures.append(f"{label}: stalls increased by {c['Δstalls']:+d} (tolerance {stall_tol})")
            if c["Δmax_pelvis_dy_u"] > pelvis_tol + 1e-6:
                failures.append(
                    f"{label}: max_pelvis_dy_u increased by {c['Δmax_pelvis_dy_u']:+.4f} (tolerance {pelvis_tol})"
                )
            if c["Δmax_tilt_step_deg"] > tilt_tol + 1e-6:
                failures.append(
                    f"{label}: max_tilt_step_deg increased by {c['Δmax_tilt_step_deg']:+.4f} (tolerance {tilt_tol})"
                )
    else:
        if int(ct["reached"]) < int(ct["cases"]):
            failures.append(f"Only {ct['reached']}/{ct['cases']} cases reached goal")
        if int(ct["total_stalls"]) > stall_tol:
            failures.append(f"total_stalls={ct['total_stalls']} exceeds tolerance {stall_tol}")

    return (len(failures) == 0), failures


# ---------------------------------------------------------------------------
# Standalone Interactive HTML + SVG Biomechanical Inspector (20 Hz + 200 FPS)
# ---------------------------------------------------------------------------

def validate_trace(trace):
    if not isinstance(trace, dict) or trace.get("schema_version") != 1:
        raise ValueError("Invalid trace schema_version (expected 1)")
    cases = trace.get("cases")
    if not isinstance(cases, list) or not cases:
        raise ValueError("Trace contains zero cases")
    for c in cases:
        if not c.get("frames"):
            raise ValueError(f"Case {c.get('key', '?')} has zero frames")
    return trace


def _leg_color(leg):
    if leg.get("severed"):
        return "#ff4d5e"
    if leg.get("planted"):
        return "#3ee08f" if leg.get("ready", 1) else "#4cc9f0"
    return "#ffb74d"


def make_biomechanics_svg(trace):
    """Static 6-frame key-pose SVG sheet showing true 2-bone Hip->Knee->Ankle + Hildebrand strip."""
    validate_trace(trace)
    width, col_w, row_h = 1500, 250, 340
    cases = trace["cases"]
    total_h = 72 + row_h * len(cases)
    parts = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{total_h}" viewBox="0 0 {width} {total_h}">',
        '<rect width="100%" height="100%" fill="#0b131a"/>',
        '<g font-family="monospace" fill="#d7e9f2">',
        '<text x="18" y="26" font-size="15" font-weight="bold">Biomechanics Key-Pose Sheet (2-Bone Hip → Knee → Ankle + Hildebrand Footfall)</text>',
        '<text x="18" y="48" font-size="12" fill="#8fb3c4">emerald = Ready · cyan = Planted-Pending · amber = Swing · crimson = Severed · magenta halo = IK ext ≥ 95%</text>',
    ]

    for ci, case in enumerate(cases):
        frames = case["frames"]
        key_label = html.escape(str(case.get("key") or f"{case.get('surface', '')}/{case.get('walker', '')}"), quote=True)
        chosen = [frames[round(i * (len(frames) - 1) / 5)] for i in range(6)]
        extent = 900.0
        for fr in frames:
            rx, ry, rz = fr["root_mm"]
            for leg in fr.get("legs", []):
                for joint in ("hip_mm", "knee_mm", "ankle_mm"):
                    jx, jy, jz = leg[joint]
                    extent = max(extent, abs(jx - rx), abs(jy - ry), abs(jz - rz))
        scale = 48.0 / (extent * 1.2)
        y0 = 72 + ci * row_h

        for col, fr in enumerate(chosen):
            x0 = col * col_w
            tick = int(fr["tick"])
            rx, ry, rz = fr["root_mm"]
            head = float(fr.get("head_rad", 0.0))
            fx, fz = math.cos(head), math.sin(head)
            com_ok = float(fr.get("com_margin_mm", 0.0)) >= 0.0
            parts.append(f'<rect x="{x0 + 4}" y="{y0}" width="{col_w - 8}" height="242" fill="#101d27" stroke="#223848"/>')
            parts.append(f'<text x="{x0 + 12}" y="{y0 + 18}" font-size="11">{key_label} · t={tick}</text>')

            # Top View (X/Z)
            tcx, tcy = x0 + 125.0, y0 + 78.0
            parts.append(f'<path d="M {tcx - 95} {tcy} H {tcx + 95} M {tcx} {tcy - 44} V {tcy + 44}" stroke="#1d3240" fill="none"/>')
            poly = fr.get("support_poly_xz_mm") or []
            if len(poly) >= 3:
                pts = " ".join(f"{tcx + (px - rx) * scale:.2f},{tcy + (pz - rz) * scale:.2f}" for px, pz in poly)
                parts.append(f'<polygon points="{pts}" fill="#3ee08f" fill-opacity="0.14" stroke="#3ee08f" stroke-opacity="0.55" stroke-width="1"/>')
            parts.append(f'<line x1="{tcx:.1f}" y1="{tcy:.1f}" x2="{tcx + fx * 22:.2f}" y2="{tcy + fz * 22:.2f}" stroke="#7cc6fe" stroke-width="1.8"/>')
            for leg in fr.get("legs", []):
                col_hex = _leg_color(leg)
                hx, _, hz = leg["hip_mm"]
                kx, _, kz = leg["knee_mm"]
                ax, _, az = leg["ankle_mm"]
                p_h = (tcx + (hx - rx) * scale, tcy + (hz - rz) * scale)
                p_k = (tcx + (kx - rx) * scale, tcy + (kz - rz) * scale)
                p_a = (tcx + (ax - rx) * scale, tcy + (az - rz) * scale)
                if float(leg.get("ext_pct", 0.0)) >= 95.0:
                    parts.append(f'<polyline points="{p_h[0]:.2f},{p_h[1]:.2f} {p_k[0]:.2f},{p_k[1]:.2f} {p_a[0]:.2f},{p_a[1]:.2f}" fill="none" stroke="#ff5ca8" stroke-width="4.2" opacity="0.45"/>')
                parts.append(f'<polyline points="{p_h[0]:.2f},{p_h[1]:.2f} {p_k[0]:.2f},{p_k[1]:.2f} {p_a[0]:.2f},{p_a[1]:.2f}" fill="none" stroke="{col_hex}" stroke-width="2"/>')
                parts.append(f'<circle cx="{p_k[0]:.2f}" cy="{p_k[1]:.2f}" r="2.2" fill="#e6f4f8"/>')
                parts.append(f'<circle cx="{p_a[0]:.2f}" cy="{p_a[1]:.2f}" r="3.0" fill="{col_hex}"/>')
            parts.append(f'<circle cx="{tcx:.1f}" cy="{tcy:.1f}" r="3.8" fill="{"#3ee08f" if com_ok else "#ff4d5e"}"/>')

            # Side View (Sagittal along heading vs Y)
            scx, scy = x0 + 125.0, y0 + 184.0
            parts.append(f'<path d="M {scx - 95} {scy} H {scx + 95} M {scx} {scy - 44} V {scy + 44}" stroke="#1d3240" fill="none"/>')
            for leg in fr.get("legs", []):
                col_hex = _leg_color(leg)
                hx, hy, hz = leg["hip_mm"]
                kx, ky, kz = leg["knee_mm"]
                ax, ay, az = leg["ankle_mm"]
                hs = (hx - rx) * fx + (hz - rz) * fz
                ks = (kx - rx) * fx + (kz - rz) * fz
                as_ = (ax - rx) * fx + (az - rz) * fz
                p_h = (scx + hs * scale, scy - (hy - ry) * scale)
                p_k = (scx + ks * scale, scy - (ky - ry) * scale)
                p_a = (scx + as_ * scale, scy - (ay - ry) * scale)
                parts.append(f'<polyline points="{p_h[0]:.2f},{p_h[1]:.2f} {p_k[0]:.2f},{p_k[1]:.2f} {p_a[0]:.2f},{p_a[1]:.2f}" fill="none" stroke="{col_hex}" stroke-width="2"/>')
                parts.append(f'<circle cx="{p_k[0]:.2f}" cy="{p_k[1]:.2f}" r="2.2" fill="#e6f4f8"/>')
                parts.append(f'<circle cx="{p_a[0]:.2f}" cy="{p_a[1]:.2f}" r="2.8" fill="{col_hex}"/>')
                su = leg.get("sole_up") or [0.0, 1.0, 0.0]
                ns = su[0] * fx + su[2] * fz
                parts.append(f'<line x1="{p_a[0]:.2f}" y1="{p_a[1]:.2f}" x2="{p_a[0] + ns * 8:.2f}" y2="{p_a[1] - su[1] * 8:.2f}" stroke="#9be7ff" stroke-width="1.2"/>')

        # Hildebrand Footfall Strip across all frames
        hy = y0 + 252
        leg_count = int(case.get("leg_count") or len(frames[0].get("legs", [])))
        parts.append(f'<g class="hildebrand-strip"><text x="10" y="{hy + 13}" font-size="11" fill="#9bc0d1">Hildebrand · {key_label}</text>')
        bx, bw = 220.0, 1260.0
        n_fr = max(1, len(frames))
        rh = min(11.0, max(5.0, 66.0 / max(1, leg_count)))
        for li in range(leg_count):
            ly = hy + 4 + li * (rh + 2.0)
            parts.append(f'<text x="182" y="{ly + rh - 1:.1f}" font-size="10" fill="#8fb3c4">L{li}</text>')
            parts.append(f'<rect x="{bx:.1f}" y="{ly:.1f}" width="{bw:.1f}" height="{rh:.1f}" fill="#142430"/>')
            run_start, run_col = None, None
            for fi, fr in enumerate(frames):
                legs_list = fr.get("legs", [])
                leg_obj = legs_list[li] if li < len(legs_list) else None
                c_hex = None
                if leg_obj:
                    if leg_obj.get("severed"):
                        c_hex = "#ff4d5e"
                    elif leg_obj.get("planted"):
                        c_hex = "#3ee08f" if leg_obj.get("ready", 1) else "#4cc9f0"
                if c_hex != run_col:
                    if run_col is not None:
                        rx0 = bx + (run_start / n_fr) * bw
                        rw0 = max(1.2, ((fi - run_start) / n_fr) * bw)
                        parts.append(f'<rect x="{rx0:.2f}" y="{ly:.1f}" width="{rw0:.2f}" height="{rh:.1f}" fill="{run_col}"/>')
                    run_start, run_col = fi, c_hex
            if run_col is not None:
                rx0 = bx + (run_start / n_fr) * bw
                rw0 = max(1.2, ((n_fr - run_start) / n_fr) * bw)
                parts.append(f'<rect x="{rx0:.2f}" y="{ly:.1f}" width="{rw0:.2f}" height="{rh:.1f}" fill="{run_col}"/>')
        for fi, fr in enumerate(frames):
            if int(fr.get("twitch_flag") or 0) == 1:
                tx0 = bx + (fi / n_fr) * bw
                tw0 = max(2.4, bw / n_fr)
                parts.append(
                    f'<rect class="twitch-marker" x="{tx0:.2f}" y="{hy - 2:.1f}" width="{tw0:.2f}" height="4.5" fill="#ff2e4c">'
                    f'<title>t={fr["tick"]} twitch_flag=1</title></rect>'
                )
            for ev in fr.get("events") or []:
                eli = int(ev.get("leg", 0))
                if 0 <= eli < leg_count:
                    ex = bx + ((fi + 0.5) / n_fr) * bw
                    ey = hy + 4 + eli * (rh + 2.0) + rh * 0.5
                    reason = html.escape(str(ev.get("reason", "")), quote=True)
                    parts.append(f'<circle cx="{ex:.2f}" cy="{ey:.2f}" r="2.6" fill="#ffe066"><title>t={fr["tick"]} L{eli}: {reason}</title></circle>')
        parts.append("</g>")

    parts.append("</g></svg>")
    return "".join(parts)


def _safe_script_json(obj):
    return (
        json.dumps(obj, ensure_ascii=False)
        .replace("<", "\\u003c")
        .replace("\u2028", "\\u2028")
        .replace("\u2029", "\\u2029")
    )


INSPECTOR_HTML_TEMPLATE = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Walking Lab · 20 Hz + 200 FPS Biomechanical Inspector</title>
<style>
  :root {
    --bg: #0b131a;
    --panel: #101d27;
    --border: #233a4a;
    --text: #d7e9f2;
    --muted: #88acc0;
    --ready: #3ee08f;
    --pending: #4cc9f0;
    --swing: #ffb74d;
    --severed: #ff4d5e;
    --accent: #7cc6fe;
    --ghost-cyan: #4cc9f0;
    --ghost-violet: #b388ff;
  }
  * { box-sizing: border-box; }
  body {
    margin: 0; padding: 18px 22px;
    background: var(--bg); color: var(--text);
    font: 13px/1.45 ui-monospace, SFMono-Regular, Consolas, monospace;
  }
  header {
    display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between;
    gap: 12px; padding-bottom: 12px; border-bottom: 1px solid var(--border);
  }
  h1 { margin: 0; font-size: 16px; color: #eef8fc; letter-spacing: 0.3px; }
  .sub { color: var(--muted); font-size: 12px; }
  .controls, .jump-bar {
    display: flex; flex-wrap: wrap; align-items: center; gap: 8px;
    margin: 10px 0; padding: 9px 12px;
    background: var(--panel); border: 1px solid var(--border); border-radius: 4px;
  }
  .jump-bar { padding: 7px 12px; background: #0e1a24; }
  .jump-label { color: var(--muted); font-size: 11px; margin-right: 4px; }
  select, button {
    background: #182c3a; color: var(--text); border: 1px solid #305066;
    padding: 5px 9px; border-radius: 3px; font: inherit; font-size: 12px; cursor: pointer;
  }
  button:hover:not(:disabled) { border-color: var(--accent); color: #fff; }
  button:disabled { opacity: 0.45; cursor: default; }
  button.active { background: #234960; border-color: var(--accent); color: #fff; }
  button.ghost-active { background: #2b2147; border-color: var(--ghost-violet); color: #efe6ff; }
  .slider-group { display: flex; align-items: center; gap: 6px; flex: 1 1 250px; }
  .slider-group input[type=range] { flex: 1; accent-color: var(--accent); }
  .badge {
    display: inline-block; padding: 2px 7px; border-radius: 3px;
    background: #162836; border: 1px solid #294457; font-size: 11px;
  }
  .hotkey-hint { color: var(--muted); font-size: 11px; margin-left: auto; }
  .grid-views {
    display: grid; grid-template-columns: 1fr 1fr; gap: 12px; margin-bottom: 12px;
  }
  @media (max-width: 1050px) { .grid-views { grid-template-columns: 1fr; } }
  .card {
    background: var(--panel); border: 1px solid var(--border); border-radius: 4px; padding: 8px 10px;
  }
  .card-title {
    display: flex; justify-content: space-between; align-items: center;
    color: var(--muted); font-size: 12px; margin-bottom: 6px; gap: 8px;
  }
  canvas {
    width: 100%; display: block; background: #0d1821; border: 1px solid #1d313f; border-radius: 2px;
  }
  .legend { display: flex; flex-wrap: wrap; gap: 12px; font-size: 11px; color: var(--muted); margin: 6px 0; }
  .dot { display: inline-block; width: 9px; height: 9px; border-radius: 50%; margin-right: 4px; vertical-align: middle; }
  .readout {
    display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 8px; margin-top: 10px;
  }
  .kv { background: #0e1a23; border: 1px solid #1d313f; padding: 7px 9px; border-radius: 3px; font-size: 12px; }
  .previews { display: flex; flex-wrap: wrap; gap: 10px; margin-top: 10px; }
  .previews img { max-height: 160px; border: 1px solid var(--border); border-radius: 3px; }
  a { color: var(--accent); text-decoration: none; }
</style>
</head>
<body>
<header>
  <div>
    <h1>RTS-VOX · Biomechanical Walking Inspector (20 Hz Authoritative SIM + 200 FPS Hermite Sub-Tick)</h1>
    <div class="sub">Fritsch–Carlson Monotone Cubic Hermite Hull + Quintic/Hermite Swing Arc + Analytic 2-Bone Soft-IK · Ghost A/B &amp; Live Terrain Silhouette</div>
  </div>
  <div><a href="biomechanics.svg">biomechanics.svg (6-pose sheet)</a></div>
</header>

<div class="controls">
  <label>Case <select id="caseSelect"></select></label>
  <button id="playBtn" title="Play / Pause (Space)">▶ Play</button>
  <button id="speed1x" class="active">1x (200 FPS)</button>
  <button id="speedSlow">0.25x Slow-Mo</button>
  <button id="modeBtn" class="active" title="Toggle Monotone Cubic Hermite vs Linear chord">Hermite C¹</button>
  <button id="ghostBtn" title="Toggle Ghost A/B baseline overlay (Hotkey: G)">Ghost A/B (G)</button>
  <div class="slider-group">
    <span>Tick</span>
    <input id="tickSlider" type="range" min="0" max="0" step="1" value="0">
    <span id="tickOut" class="badge">0</span>
  </div>
  <div class="slider-group">
    <span>Sub-tick α (5ms)</span>
    <input id="alphaSlider" type="range" min="0" max="1" step="0.10" value="0">
    <span id="alphaOut" class="badge">0.00 (+0.0ms)</span>
  </div>
</div>

<div class="jump-bar">
  <span class="jump-label">1-Click Jump:</span>
  <button id="jumpNextTwitch" type="button">[Next Twitch]</button>
  <button id="jumpPeakSwingKneeDps" type="button">[Peak Swing Knee °/s]</button>
  <button id="jumpPeakTilt" type="button">[Peak Tilt]</button>
  <button id="jumpMinCom" type="button">[Min CoM]</button>
  <button id="jumpMaxPelvis" type="button">[Max ΔPelvis]</button>
  <button id="jumpMaxKneeDps" type="button">[Max Knee °/s]</button>
  <button id="jumpPeakCpu" type="button">[Peak CPU]</button>
  <button id="jumpNextEvent" type="button">[Next Event]</button>
  <button id="copyBlastBtn" type="button">[Copy blast --load]</button>
  <span id="jumpStatus" class="badge">Ready</span>
  <span class="hotkey-hint">Keys: Space Play · ←/→ ±5ms (α±0.10) · Shift+←/→ ±1 tick · G Ghost A/B</span>
</div>

<div class="legend">
  <span><i class="dot" style="background:#3ee08f"></i>Ready Stance</span>
  <span><i class="dot" style="background:#4cc9f0"></i>Planted-Pending</span>
  <span><i class="dot" style="background:#ffb74d"></i>Swing Airborne</span>
  <span><i class="dot" style="background:#ff4d5e"></i>Severed / CoM Outside / Penetration</span>
  <span><i class="dot" style="background:#ff2e4c"></i>Twitch Flag (Teleport / Flip / Knee Snap)</span>
  <span><i class="dot" style="background:#ff5ca8"></i>IK Extension ≥ 95%</span>
  <span><i class="dot" style="background:#ffe066"></i>AnchorTrace Event</span>
  <span><i class="dot" style="background:#b388ff"></i>Ghost A/B Baseline</span>
  <span><i class="dot" style="background:#3d6e8a"></i>Terrain Floor Silhouette</span>
</div>

<div class="grid-views">
  <div class="card">
    <div class="card-title">
      <span>Top View (World X/Z) · Support Polygon, CoM Margin &amp; 2-Bone Hip → Knee → Ankle</span>
      <span id="topMeta"></span>
    </div>
    <canvas id="topCanvas" width="680" height="420"></canvas>
  </div>
  <div class="card">
    <div class="card-title">
      <span>Side View (Heading Sagittal S/Y) · Terrain Silhouette, Pelvis, 2-Bone Limbs &amp; Foot Gap</span>
      <span id="sideMeta"></span>
    </div>
    <canvas id="sideCanvas" width="680" height="420"></canvas>
  </div>
</div>

<div class="card" style="margin-bottom:12px">
  <div class="card-title">
    <span>Hildebrand Gait Footfall Diagram (Click/Drag to scrub · Crimson top ticks = twitch_flag · Yellow pins = AnchorTrace)</span>
    <span id="eventMeta"></span>
  </div>
  <canvas id="hildebrandCanvas" width="1380" height="165"></canvas>
</div>

<div class="card">
  <div class="card-title">
    <span>Synchronized Telemetry Sparklines: Hull Y &amp; Tilt° · Speed% · CoM Margin (mm) · Stacked CPU (µs: route/motor/feet/world)</span>
    <span id="cpuMeta"></span>
  </div>
  <canvas id="sparkCanvas" width="1380" height="250"></canvas>
</div>

<div id="readout" class="readout"></div>
<div id="previewStrip" class="previews"></div>

<script>
const TRACE = __TRACE_JSON__;
const COMPARE_TRACE = __COMPARE_TRACE_JSON__;
const SUMMARY = __SUMMARY_JSON__;
const PREVIEWS = __PREVIEWS_JSON__;

const caseSelect = document.getElementById('caseSelect');
const tickSlider = document.getElementById('tickSlider');
const alphaSlider = document.getElementById('alphaSlider');
const tickOut = document.getElementById('tickOut');
const alphaOut = document.getElementById('alphaOut');
const playBtn = document.getElementById('playBtn');
const speed1xBtn = document.getElementById('speed1x');
const speedSlowBtn = document.getElementById('speedSlow');
const modeBtn = document.getElementById('modeBtn');
const ghostBtn = document.getElementById('ghostBtn');
const jumpStatus = document.getElementById('jumpStatus');
const topCanvas = document.getElementById('topCanvas');
const sideCanvas = document.getElementById('sideCanvas');
const hildebrandCanvas = document.getElementById('hildebrandCanvas');
const sparkCanvas = document.getElementById('sparkCanvas');

const hasCompareTrace = Boolean(COMPARE_TRACE && Array.isArray(COMPARE_TRACE.cases) && COMPARE_TRACE.cases.length > 0);
let curCase = TRACE.cases[0];
let curCompareCase = null;
let viewRadiusMm = 1200;
let playing = false;
let speedScale = 1.0;
let useHermite = true;
let showGhost = hasCompareTrace;

TRACE.cases.forEach((c, idx) => {
  const opt = document.createElement('option');
  opt.value = String(idx);
  opt.textContent = c.key || (c.surface + '/' + c.walker);
  caseSelect.appendChild(opt);
});

function findCompareCase(activeCase, idx) {
  if (!hasCompareTrace) return null;
  const byKey = COMPARE_TRACE.cases.find(c => c.key && activeCase.key && c.key === activeCase.key);
  if (byKey) return byKey;
  const byPair = COMPARE_TRACE.cases.find(c => c.surface === activeCase.surface && c.walker === activeCase.walker);
  if (byPair) return byPair;
  return COMPARE_TRACE.cases[idx] || COMPARE_TRACE.cases[0] || null;
}

function syncGhostButton() {
  if (!hasCompareTrace || !curCompareCase) {
    ghostBtn.disabled = true;
    ghostBtn.classList.remove('ghost-active');
    ghostBtn.textContent = 'Ghost A/B (none)';
  } else {
    ghostBtn.disabled = false;
    ghostBtn.classList.toggle('ghost-active', showGhost);
    ghostBtn.textContent = showGhost ? 'Ghost A/B: ON (G)' : 'Ghost A/B: OFF (G)';
  }
}

function angleDiff(a, b) {
  const PI = Math.PI, TAU = Math.PI * 2;
  return (((a - b + PI) % TAU) + TAU) % TAU - PI;
}

function causalStep(d0, d1, gain) {
  if (Math.abs(d1) <= 1e-6) return 0.0;
  if (d0 * d1 > 0.0) {
    const raw = d1 + gain * (d1 - d0);
    const cap = 2.0 * Math.abs(d1);
    return d1 > 0.0 ? Math.max(0.0, Math.min(cap, raw)) : Math.max(-cap, Math.min(0.0, raw));
  }
  return d1;
}

function fritschCarlson(delta, m0, m1) {
  if (Math.abs(delta) <= 1e-6) return [0.0, 0.0];
  let a0 = (m0 * delta <= 0.0) ? 0.0 : m0;
  let a1 = (m1 * delta <= 0.0) ? 0.0 : m1;
  const al = a0 / delta, be = a1 / delta;
  const r2 = al * al + be * be;
  if (r2 > 9.0) {
    const tau = 3.0 / Math.sqrt(r2);
    a0 *= tau; a1 *= tau;
  }
  return [a0, a1];
}

function hermiteMonotoneScalar(v0, v1, m0, m1, t) {
  if (t <= 0.0) return v0;
  if (t >= 1.0) return v1;
  const delta = v1 - v0;
  if (Math.abs(delta) <= 1e-6) return v0 + delta * t;
  const [c_m0, c_m1] = fritschCarlson(delta, m0, m1);
  const c2 = 3.0 * delta - 2.0 * c_m0 - c_m1;
  const c3 = c_m0 + c_m1 - 2.0 * delta;
  return v0 + t * (c_m0 + t * (c2 + t * c3));
}

function frameTangent(frames, idx) {
  if (idx <= 0) {
    const f0 = frames[0], f1 = frames[Math.min(frames.length - 1, 1)];
    return {
      vel: [f1.root_mm[0] - f0.root_mm[0], f1.root_mm[1] - f0.root_mm[1], f1.root_mm[2] - f0.root_mm[2]],
      yaw: angleDiff(f1.head_rad || 0, f0.head_rad || 0)
    };
  }
  const prev = frames[idx - 1], cur = frames[idx];
  const d1 = [cur.root_mm[0] - prev.root_mm[0], cur.root_mm[1] - prev.root_mm[1], cur.root_mm[2] - prev.root_mm[2]];
  const dyaw1 = angleDiff(cur.head_rad || 0, prev.head_rad || 0);
  const stoppedLin = Math.hypot(d1[0], d1[2]) < 0.5;
  const stoppedTurn = Math.abs(dyaw1) < 1e-4;
  if (idx >= 2) {
    const pm1 = frames[idx - 2];
    const d0 = [prev.root_mm[0] - pm1.root_mm[0], prev.root_mm[1] - pm1.root_mm[1], prev.root_mm[2] - pm1.root_mm[2]];
    const dyaw0 = angleDiff(prev.head_rad || 0, pm1.head_rad || 0);
    return {
      vel: [
        stoppedLin ? 0 : causalStep(d0[0], d1[0], 0.5),
        causalStep(d0[1], d1[1], 0.25),
        stoppedLin ? 0 : causalStep(d0[2], d1[2], 0.5)
      ],
      yaw: stoppedTurn ? 0 : causalStep(dyaw0, dyaw1, 0.5)
    };
  }
  return { vel: [stoppedLin ? 0 : d1[0], d1[1], stoppedLin ? 0 : d1[2]], yaw: stoppedTurn ? 0 : dyaw1 };
}

function softIkDistance(d, minLen, rS, rCap) {
  const dc = Math.max(minLen, d);
  if (dc <= rS) return dc;
  const dm = rCap - rS;
  if (dm <= 1e-6) return Math.min(dc, rCap);
  const x = dc - rS;
  return rS + (dm * x) / (dm + x);
}

function solveTwoBoneKnee(hip, ankle, l1, l2, poleHint) {
  const dx = ankle[0] - hip[0], dy = ankle[1] - hip[1], dz = ankle[2] - hip[2];
  const len = Math.hypot(dx, dy, dz);
  if (len < 1e-3 || l1 <= 0 || l2 <= 0) return [(hip[0] + ankle[0]) * 0.5, (hip[1] + ankle[1]) * 0.5, (hip[2] + ankle[2]) * 0.5];
  const ux = dx / len, uy = dy / len, uz = dz / len;
  const minLen = Math.max(1.0, Math.abs(l1 - l2) + 1.0);
  const maxReach = Math.max(minLen + 1.0, l1 + l2 - 0.5);
  const distK = softIkDistance(len, minLen, maxReach * 0.94, maxReach);
  const a = (l1 * l1 - l2 * l2 + distK * distK) / (2.0 * distK);
  const h = Math.sqrt(Math.max(0.0, l1 * l1 - a * a));
  const dotPU = poleHint[0] * ux + poleHint[1] * uy + poleHint[2] * uz;
  let nx = poleHint[0] - ux * dotPU, ny = poleHint[1] - uy * dotPU, nz = poleHint[2] - uz * dotPU;
  const nLen = Math.hypot(nx, ny, nz);
  if (nLen > 1e-4) { nx /= nLen; ny /= nLen; nz /= nLen; } else { nx = 0; ny = 1; nz = 0; }
  return [hip[0] + ux * a + nx * h, hip[1] + uy * a + ny * h, hip[2] + uz * a + nz * h];
}

function quinticStep(t) {
  return t * t * t * (10.0 + t * (-15.0 + 6.0 * t));
}

function evaluatePoseForCase(caseObj, rawIdx, alpha) {
  const frames = caseObj.frames;
  const idx = Math.max(0, Math.min(frames.length - 1, rawIdx));
  const f0 = frames[idx];
  if (alpha <= 1e-6 || idx + 1 >= frames.length) {
    return Object.assign({}, f0, { sub_tick: f0.tick, is_subtick: false });
  }
  const f1 = frames[idx + 1];
  const t = Math.max(0.0, Math.min(1.0, alpha));
  let root;
  let head;
  if (useHermite) {
    const m0 = frameTangent(frames, idx);
    const m1 = frameTangent(frames, idx + 1);
    root = [
      hermiteMonotoneScalar(f0.root_mm[0], f1.root_mm[0], m0.vel[0], m1.vel[0], t),
      hermiteMonotoneScalar(f0.root_mm[1], f1.root_mm[1], m0.vel[1], m1.vel[1], t),
      hermiteMonotoneScalar(f0.root_mm[2], f1.root_mm[2], m0.vel[2], m1.vel[2], t)
    ];
    const dyaw = angleDiff(f1.head_rad || 0, f0.head_rad || 0);
    head = hermiteMonotoneScalar(f0.head_rad || 0, (f0.head_rad || 0) + dyaw, m0.yaw, m1.yaw, t);
  } else {
    root = [
      f0.root_mm[0] + (f1.root_mm[0] - f0.root_mm[0]) * t,
      f0.root_mm[1] + (f1.root_mm[1] - f0.root_mm[1]) * t,
      f0.root_mm[2] + (f1.root_mm[2] - f0.root_mm[2]) * t
    ];
    head = (f0.head_rad || 0) + angleDiff(f1.head_rad || 0, f0.head_rad || 0) * t;
  }

  const legsMeta = caseObj.legs_meta || [];
  const interpLegs = (f0.legs || []).map((l0, li) => {
    const l1 = (f1.legs && f1.legs[li]) ? f1.legs[li] : l0;
    const meta = legsMeta[li] || { l1_mm: 0, l2_mm: 0 };
    const off0 = [l0.hip_mm[0] - f0.root_mm[0], l0.hip_mm[1] - f0.root_mm[1], l0.hip_mm[2] - f0.root_mm[2]];
    const off1 = [l1.hip_mm[0] - f1.root_mm[0], l1.hip_mm[1] - f1.root_mm[1], l1.hip_mm[2] - f1.root_mm[2]];
    const hip = [
      root[0] + off0[0] + (off1[0] - off0[0]) * t,
      root[1] + off0[1] + (off1[1] - off0[1]) * t,
      root[2] + off0[2] + (off1[2] - off0[2]) * t
    ];
    let ankle;
    let extraArcLift = 0.0;
    const swinging = !(l0.planted && l1.planted);
    if (swinging && useHermite) {
      const qt = quinticStep(t);
      const chordDist = Math.hypot(l1.ankle_mm[0] - l0.ankle_mm[0], l1.ankle_mm[2] - l0.ankle_mm[2]);
      extraArcLift = Math.min(120.0, chordDist * 0.18) * Math.sin(Math.PI * t);
      ankle = [
        l0.ankle_mm[0] + (l1.ankle_mm[0] - l0.ankle_mm[0]) * qt,
        l0.ankle_mm[1] + (l1.ankle_mm[1] - l0.ankle_mm[1]) * qt + extraArcLift,
        l0.ankle_mm[2] + (l1.ankle_mm[2] - l0.ankle_mm[2]) * qt
      ];
    } else {
      ankle = [
        l0.ankle_mm[0] + (l1.ankle_mm[0] - l0.ankle_mm[0]) * t,
        l0.ankle_mm[1] + (l1.ankle_mm[1] - l0.ankle_mm[1]) * t,
        l0.ankle_mm[2] + (l1.ankle_mm[2] - l0.ankle_mm[2]) * t
      ];
    }
    let knee;
    if (meta.l1_mm > 0 && meta.l2_mm > 0) {
      const pole0 = [l0.knee_mm[0] - (l0.hip_mm[0] + l0.ankle_mm[0]) * 0.5, l0.knee_mm[1] - (l0.hip_mm[1] + l0.ankle_mm[1]) * 0.5, l0.knee_mm[2] - (l0.hip_mm[2] + l0.ankle_mm[2]) * 0.5];
      const pole1 = [l1.knee_mm[0] - (l1.hip_mm[0] + l1.ankle_mm[0]) * 0.5, l1.knee_mm[1] - (l1.hip_mm[1] + l1.ankle_mm[1]) * 0.5, l1.knee_mm[2] - (l1.hip_mm[2] + l1.ankle_mm[2]) * 0.5];
      const pole = [pole0[0] + (pole1[0] - pole0[0]) * t, pole0[1] + (pole1[1] - pole0[1]) * t + 1e-2, pole0[2] + (pole1[2] - pole0[2]) * t];
      knee = solveTwoBoneKnee(hip, ankle, meta.l1_mm, meta.l2_mm, pole);
    } else {
      knee = [
        l0.knee_mm[0] + (l1.knee_mm[0] - l0.knee_mm[0]) * t,
        l0.knee_mm[1] + (l1.knee_mm[1] - l0.knee_mm[1]) * t,
        l0.knee_mm[2] + (l1.knee_mm[2] - l0.knee_mm[2]) * t
      ];
    }
    const reach = (meta.l1_mm || 0) + (meta.l2_mm || 0);
    const extPct = reach > 1.0 ? (Math.hypot(ankle[0] - hip[0], ankle[1] - hip[1], ankle[2] - hip[2]) / reach) * 100.0 : (l0.ext_pct + (l1.ext_pct - l0.ext_pct) * t);
    const hasFloor = (l0.foot_floor_mm !== undefined && l0.foot_floor_mm !== null);
    const floorMm = hasFloor
      ? (l0.foot_floor_mm + (((l1.foot_floor_mm !== undefined && l1.foot_floor_mm !== null) ? l1.foot_floor_mm : l0.foot_floor_mm) - l0.foot_floor_mm) * t)
      : undefined;
    const hasGap = (l0.foot_gap_mm !== undefined && l0.foot_gap_mm !== null);
    const gapMm = hasGap
      ? (l0.foot_gap_mm + (((l1.foot_gap_mm !== undefined && l1.foot_gap_mm !== null) ? l1.foot_gap_mm : l0.foot_gap_mm) - l0.foot_gap_mm) * t + extraArcLift)
      : undefined;
    // Compute live 2-bone interior knee flex angle at sub-tick pose
    const v1 = [hip[0] - knee[0], hip[1] - knee[1], hip[2] - knee[2]];
    const v2 = [ankle[0] - knee[0], ankle[1] - knee[1], ankle[2] - knee[2]];
    const n1 = Math.hypot(v1[0], v1[1], v1[2]), n2 = Math.hypot(v2[0], v2[1], v2[2]);
    let kneeDeg = l0.knee_deg + (l1.knee_deg - l0.knee_deg) * t;
    if (n1 > 1e-3 && n2 > 1e-3 && meta.l1_mm > 0 && meta.l2_mm > 0) {
      const cosAng = Math.max(-1.0, Math.min(1.0, (v1[0] * v2[0] + v1[1] * v2[1] + v1[2] * v2[2]) / (n1 * n2)));
      kneeDeg = 180.0 - (Math.acos(cosAng) * 180.0 / Math.PI);
    }
    return Object.assign({}, l0, {
      planted: t < 0.5 ? l0.planted : l1.planted,
      ready: t < 0.5 ? l0.ready : l1.ready,
      severed: l0.severed || l1.severed,
      ext_pct: extPct,
      knee_deg: kneeDeg,
      hip_mm: hip,
      knee_mm: knee,
      ankle_mm: ankle,
      foot_floor_mm: floorMm,
      foot_gap_mm: gapMm,
      sole_up: [
        (l0.sole_up ? l0.sole_up[0] : 0) * (1 - t) + (l1.sole_up ? l1.sole_up[0] : 0) * t,
        (l0.sole_up ? l0.sole_up[1] : 1) * (1 - t) + (l1.sole_up ? l1.sole_up[1] : 1) * t,
        (l0.sole_up ? l0.sole_up[2] : 0) * (1 - t) + (l1.sole_up ? l1.sole_up[2] : 0) * t
      ]
    });
  });

  const hasGround = (f0.ground_y_mm !== undefined && f0.ground_y_mm !== null);
  const groundYMm = hasGround
    ? (f0.ground_y_mm + (((f1.ground_y_mm !== undefined && f1.ground_y_mm !== null) ? f1.ground_y_mm : f0.ground_y_mm) - f0.ground_y_mm) * t)
    : undefined;

  return {
    tick: f0.tick,
    sub_tick: f0.tick + t,
    is_subtick: true,
    root_mm: root,
    hull_y_mm: root[1],
    ground_y_mm: groundYMm,
    head_rad: head,
    up: f0.up || [0, 1, 0],
    tilt_deg: (f0.tilt_deg || 0) + ((f1.tilt_deg || 0) - (f0.tilt_deg || 0)) * t,
    speed_pct: (f0.speed_pct || 0) + ((f1.speed_pct || 0) - (f0.speed_pct || 0)) * t,
    com_margin_mm: (f0.com_margin_mm || 0) + ((f1.com_margin_mm || 0) - (f0.com_margin_mm || 0)) * t,
    support_poly_xz_mm: t < 0.5 ? f0.support_poly_xz_mm : f1.support_poly_xz_mm,
    cpu_us: f0.cpu_us,
    events: f0.events || [],
    legs: interpLegs
  };
}

function evaluatePose(idx, alpha) {
  return evaluatePoseForCase(curCase, idx, alpha);
}

function evaluateGhostPose(idx, alpha) {
  if (!showGhost || !curCompareCase || !curCompareCase.frames || !curCompareCase.frames.length) return null;
  const maxIdx = curCompareCase.frames.length - 1;
  const gIdx = Math.min(idx, maxIdx);
  const gAlpha = idx < maxIdx ? alpha : 0.0;
  return evaluatePoseForCase(curCompareCase, gIdx, gAlpha);
}

function legColor(leg) {
  if (leg.severed) return '#ff4d5e';
  if (leg.planted) return (leg.ready === undefined || leg.ready) ? '#3ee08f' : '#4cc9f0';
  return '#ffb74d';
}

function minFootGapOfPose(pose) {
  let best = null;
  for (const leg of (pose.legs || [])) {
    if (leg.foot_gap_mm !== undefined && leg.foot_gap_mm !== null) {
      best = (best === null) ? leg.foot_gap_mm : Math.min(best, leg.foot_gap_mm);
    }
  }
  return best;
}

function selectCase() {
  const caseIdx = Number(caseSelect.value) || 0;
  curCase = TRACE.cases[caseIdx] || TRACE.cases[0];
  curCompareCase = findCompareCase(curCase, caseIdx);
  syncGhostButton();
  tickSlider.max = String(Math.max(0, curCase.frames.length - 1));
  tickSlider.value = '0';
  alphaSlider.value = '0';
  viewRadiusMm = 900;
  for (const fr of curCase.frames) {
    const [rx, ry, rz] = fr.root_mm;
    if (fr.ground_y_mm !== undefined && fr.ground_y_mm !== null) {
      viewRadiusMm = Math.max(viewRadiusMm, Math.abs(fr.ground_y_mm - ry));
    }
    for (const leg of (fr.legs || [])) {
      for (const k of ['hip_mm', 'knee_mm', 'ankle_mm']) {
        const p = leg[k];
        if (p) {
          viewRadiusMm = Math.max(viewRadiusMm, Math.abs(p[0] - rx), Math.abs(p[1] - ry), Math.abs(p[2] - rz));
        }
      }
      if (leg.foot_floor_mm !== undefined && leg.foot_floor_mm !== null) {
        viewRadiusMm = Math.max(viewRadiusMm, Math.abs(leg.foot_floor_mm - ry));
      }
    }
  }
  viewRadiusMm *= 1.28;
  renderAll();
}

function drawTopView(pose, idx, ghostPose) {
  const ctx = topCanvas.getContext('2d');
  const W = topCanvas.width, H = topCanvas.height, cx = W * 0.5, cy = H * 0.5;
  ctx.clearRect(0, 0, W, H);
  const scale = (Math.min(W, H) * 0.43) / viewRadiusMm;
  const [rx, , rz] = pose.root_mm;

  // World 500mm grid
  ctx.strokeStyle = '#152634';
  ctx.lineWidth = 1;
  const stepMm = 500;
  const startX = Math.floor((rx - viewRadiusMm * 1.4) / stepMm) * stepMm;
  const endX = rx + viewRadiusMm * 1.4;
  for (let gx = startX; gx <= endX; gx += stepMm) {
    const sx = cx + (gx - rx) * scale;
    ctx.beginPath(); ctx.moveTo(sx, 0); ctx.lineTo(sx, H); ctx.stroke();
  }
  const startZ = Math.floor((rz - viewRadiusMm * 1.4) / stepMm) * stepMm;
  const endZ = rz + viewRadiusMm * 1.4;
  for (let gz = startZ; gz <= endZ; gz += stepMm) {
    const sz = cy + (gz - rz) * scale;
    ctx.beginPath(); ctx.moveTo(0, sz); ctx.lineTo(W, sz); ctx.stroke();
  }

  // Ghost A/B baseline pelvis path + translucent 2-bone skeleton behind active run
  if (ghostPose && curCompareCase) {
    ctx.strokeStyle = 'rgba(179, 136, 255, 0.42)';
    ctx.lineWidth = 1.5;
    ctx.setLineDash([5, 4]);
    ctx.beginPath();
    curCompareCase.frames.forEach((fr, fi) => {
      const px = cx + (fr.root_mm[0] - rx) * scale;
      const pz = cy + (fr.root_mm[2] - rz) * scale;
      if (fi === 0) ctx.moveTo(px, pz); else ctx.lineTo(px, pz);
    });
    ctx.stroke();
    ctx.setLineDash([]);

    const gcx = cx + (ghostPose.root_mm[0] - rx) * scale;
    const gcz = cy + (ghostPose.root_mm[2] - rz) * scale;
    for (const gleg of (ghostPose.legs || [])) {
      const ghx = cx + (gleg.hip_mm[0] - rx) * scale, ghz = cy + (gleg.hip_mm[2] - rz) * scale;
      const gkx = cx + (gleg.knee_mm[0] - rx) * scale, gkz = cy + (gleg.knee_mm[2] - rz) * scale;
      const gax = cx + (gleg.ankle_mm[0] - rx) * scale, gaz = cy + (gleg.ankle_mm[2] - rz) * scale;
      ctx.strokeStyle = 'rgba(76, 201, 240, 0.42)';
      ctx.lineWidth = 2.6;
      ctx.beginPath(); ctx.moveTo(ghx, ghz); ctx.lineTo(gkx, gkz); ctx.stroke();
      ctx.strokeStyle = 'rgba(179, 136, 255, 0.48)';
      ctx.lineWidth = 2.1;
      ctx.beginPath(); ctx.moveTo(gkx, gkz); ctx.lineTo(gax, gaz); ctx.stroke();
      ctx.fillStyle = 'rgba(179, 136, 255, 0.55)';
      ctx.beginPath(); ctx.arc(gkx, gkz, 2.8, 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = 'rgba(76, 201, 240, 0.55)';
      ctx.beginPath(); ctx.arc(gax, gaz, 3.8, 0, Math.PI * 2); ctx.fill();
    }
    ctx.strokeStyle = 'rgba(179, 136, 255, 0.75)';
    ctx.lineWidth = 1.6;
    ctx.beginPath(); ctx.arc(gcx, gcz, 5.5, 0, Math.PI * 2); ctx.stroke();
  }

  // Root trajectory trail
  ctx.strokeStyle = 'rgba(124, 198, 254, 0.25)';
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  curCase.frames.forEach((fr, fi) => {
    const px = cx + (fr.root_mm[0] - rx) * scale;
    const pz = cy + (fr.root_mm[2] - rz) * scale;
    if (fi === 0) ctx.moveTo(px, pz); else ctx.lineTo(px, pz);
  });
  ctx.stroke();

  // Support polygon
  const poly = pose.support_poly_xz_mm || [];
  if (poly.length >= 3) {
    ctx.fillStyle = pose.com_margin_mm >= 0 ? 'rgba(62, 224, 143, 0.14)' : 'rgba(255, 77, 94, 0.16)';
    ctx.strokeStyle = pose.com_margin_mm >= 0 ? 'rgba(62, 224, 143, 0.7)' : 'rgba(255, 77, 94, 0.8)';
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    poly.forEach((pt, pi) => {
      const px = cx + (pt[0] - rx) * scale, pz = cy + (pt[1] - rz) * scale;
      if (pi === 0) ctx.moveTo(px, pz); else ctx.lineTo(px, pz);
    });
    ctx.closePath();
    ctx.fill();
    ctx.stroke();
  }

  // Goal bearing indicator
  if (curCase.goal_mm) {
    const gdx = curCase.goal_mm[0] - rx, gdz = curCase.goal_mm[1] - rz;
    const gd = Math.hypot(gdx, gdz);
    if (gd > 1.0) {
      ctx.strokeStyle = 'rgba(255, 224, 102, 0.45)';
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      ctx.moveTo(cx, cy);
      ctx.lineTo(cx + (gdx / gd) * 64, cy + (gdz / gd) * 64);
      ctx.stroke();
      ctx.setLineDash([]);
    }
  }

  // Heading orientation arrow
  const fx = Math.cos(pose.head_rad || 0), fz = Math.sin(pose.head_rad || 0);
  const ax = cx + fx * 42, az = cy + fz * 42;
  ctx.strokeStyle = '#7cc6fe';
  ctx.lineWidth = 2.4;
  ctx.beginPath(); ctx.moveTo(cx, cy); ctx.lineTo(ax, az); ctx.stroke();
  ctx.fillStyle = '#7cc6fe';
  ctx.beginPath();
  ctx.moveTo(ax, az);
  ctx.lineTo(ax - fx * 9 - fz * 5, az - fz * 9 + fx * 5);
  ctx.lineTo(ax - fx * 9 + fz * 5, az - fz * 9 - fx * 5);
  ctx.closePath(); ctx.fill();

  // 2-bone Hip -> Knee -> Ankle limbs
  for (const leg of (pose.legs || [])) {
    const col = legColor(leg);
    const hx = cx + (leg.hip_mm[0] - rx) * scale, hz = cy + (leg.hip_mm[2] - rz) * scale;
    const kx = cx + (leg.knee_mm[0] - rx) * scale, kz = cy + (leg.knee_mm[2] - rz) * scale;
    const kx2 = cx + (leg.ankle_mm[0] - rx) * scale, kz2 = cy + (leg.ankle_mm[2] - rz) * scale;
    if ((leg.ext_pct || 0) >= 95.0) {
      ctx.strokeStyle = 'rgba(255, 92, 168, 0.55)';
      ctx.lineWidth = 7;
      ctx.beginPath(); ctx.moveTo(hx, hz); ctx.lineTo(kx, kz); ctx.lineTo(kx2, kz2); ctx.stroke();
    }
    ctx.strokeStyle = col;
    ctx.lineWidth = leg.severed ? 1.8 : 3.2;
    if (leg.severed) ctx.setLineDash([4, 3]);
    ctx.beginPath(); ctx.moveTo(hx, hz); ctx.lineTo(kx, kz); ctx.stroke();
    ctx.lineWidth = leg.severed ? 1.5 : 2.4;
    ctx.beginPath(); ctx.moveTo(kx, kz); ctx.lineTo(kx2, kz2); ctx.stroke();
    ctx.setLineDash([]);

    ctx.fillStyle = '#9ec4d6';
    ctx.beginPath(); ctx.arc(hx, hz, 3.2, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = '#eef8fc';
    ctx.beginPath(); ctx.arc(kx, kz, 3.8, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = col;
    ctx.beginPath(); ctx.arc(kx2, kz2, 5.2, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = '#cde2ec';
    ctx.font = '11px monospace';
    ctx.fillText('L' + leg.leg + ((leg.ext_pct || 0) >= 95 ? '!' : ''), kx2 + 7, kz2 + 4);
  }

  // CoM projection dot
  const comOk = (pose.com_margin_mm || 0) >= 0;
  ctx.fillStyle = comOk ? '#3ee08f' : '#ff4d5e';
  ctx.beginPath(); ctx.arc(cx, cy, 5.8, 0, Math.PI * 2); ctx.fill();
  if (!comOk) {
    ctx.strokeStyle = '#ff4d5e'; ctx.lineWidth = 1.6;
    ctx.beginPath(); ctx.arc(cx, cy, 10.5, 0, Math.PI * 2); ctx.stroke();
  }
  document.getElementById('topMeta').textContent =
    `CoM margin: ${(pose.com_margin_mm || 0).toFixed(1)} mm · Yaw: ${(((pose.head_rad || 0) * 180 / Math.PI)).toFixed(1)}°`;
}

function drawTerrainSilhouette(ctx, pose, idx, W, H, cx, cy, scale, rx, ry, rz, fx, fz) {
  const bins = new Map();
  const binMm = 60.0;
  const addSample = (wx, wz, floorY) => {
    if (floorY === undefined || floorY === null || Number.isNaN(floorY)) return;
    const s = (wx - rx) * fx + (wz - rz) * fz;
    if (Math.abs(s) > viewRadiusMm * 1.65) return;
    const b = Math.round(s / binMm);
    const prev = bins.get(b);
    if (prev === undefined || floorY > prev) bins.set(b, floorY);
  };

  if (pose.ground_y_mm !== undefined && pose.ground_y_mm !== null) {
    addSample(rx, rz, pose.ground_y_mm);
  }
  for (const leg of (pose.legs || [])) {
    if (leg.foot_floor_mm !== undefined && leg.foot_floor_mm !== null) {
      addSample(leg.ankle_mm[0], leg.ankle_mm[2], leg.foot_floor_mm);
    }
  }
  const lo = Math.max(0, idx - 28), hi = Math.min(curCase.frames.length - 1, idx + 28);
  for (let k = lo; k <= hi; k++) {
    const fr = curCase.frames[k];
    if (fr.ground_y_mm !== undefined && fr.ground_y_mm !== null) {
      addSample(fr.root_mm[0], fr.root_mm[2], fr.ground_y_mm);
    }
    for (const fl of (fr.legs || [])) {
      if (fl.foot_floor_mm !== undefined && fl.foot_floor_mm !== null) {
        addSample(fl.ankle_mm[0], fl.ankle_mm[2], fl.foot_floor_mm);
      }
    }
  }
  if (!bins.size) return;

  const sortedKeys = Array.from(bins.keys()).sort((a, b) => a - b);
  const pts = sortedKeys.map(k => [
    Math.max(16, Math.min(W - 16, cx + (k * binMm) * scale)),
    Math.max(14, Math.min(H - 8, cy - (bins.get(k) - ry) * scale))
  ]);
  const leftY = pts[0][1], rightY = pts[pts.length - 1][1];

  // Stepped voxel terrain floor polygon
  ctx.fillStyle = 'rgba(33, 63, 82, 0.36)';
  ctx.strokeStyle = '#3d6e8a';
  ctx.lineWidth = 1.8;
  ctx.beginPath();
  ctx.moveTo(16, H - 8);
  ctx.lineTo(16, leftY);
  let prevY = leftY;
  for (const [px, py] of pts) {
    ctx.lineTo(px, prevY);
    ctx.lineTo(px, py);
    prevY = py;
  }
  ctx.lineTo(W - 16, rightY);
  ctx.lineTo(W - 16, H - 8);
  ctx.closePath();
  ctx.fill();

  ctx.beginPath();
  ctx.moveTo(16, leftY);
  prevY = leftY;
  for (const [px, py] of pts) {
    ctx.lineTo(px, prevY);
    ctx.lineTo(px, py);
    prevY = py;
  }
  ctx.lineTo(W - 16, rightY);
  ctx.stroke();

  // Per-foot local floor ledge & underground penetration indicator
  for (const leg of (pose.legs || [])) {
    if (leg.foot_floor_mm === undefined || leg.foot_floor_mm === null) continue;
    const as_ = (leg.ankle_mm[0] - rx) * fx + (leg.ankle_mm[2] - rz) * fz;
    const ax = cx + as_ * scale;
    const fy = cy - (leg.foot_floor_mm - ry) * scale;
    const penetrated = (leg.foot_gap_mm !== undefined && leg.foot_gap_mm < -15.0);
    ctx.strokeStyle = penetrated ? '#ff4d5e' : 'rgba(124, 198, 254, 0.65)';
    ctx.lineWidth = penetrated ? 2.6 : 1.8;
    ctx.beginPath();
    ctx.moveTo(ax - 9, fy);
    ctx.lineTo(ax + 9, fy);
    ctx.stroke();
  }
}

function drawSideView(pose, idx, ghostPose) {
  const ctx = sideCanvas.getContext('2d');
  const W = sideCanvas.width, H = sideCanvas.height, cx = W * 0.5, cy = H * 0.46;
  ctx.clearRect(0, 0, W, H);
  const scale = (Math.min(W, H) * 0.43) / viewRadiusMm;
  const [rx, ry, rz] = pose.root_mm;
  const fx = Math.cos(pose.head_rad || 0), fz = Math.sin(pose.head_rad || 0);

  ctx.strokeStyle = '#1c3140';
  ctx.lineWidth = 1;
  ctx.beginPath(); ctx.moveTo(20, cy); ctx.lineTo(W - 20, cy); ctx.moveTo(cx, 16); ctx.lineTo(cx, H - 16); ctx.stroke();

  // Live stepped terrain floor silhouette under the walker
  drawTerrainSilhouette(ctx, pose, idx, W, H, cx, cy, scale, rx, ry, rz, fx, fz);

  // Ghost A/B baseline 2-bone skeleton behind active run (aligned on ghost sagittal S & true world Y)
  if (ghostPose) {
    const [grx, gry, grz] = ghostPose.root_mm;
    const gfx = Math.cos(ghostPose.head_rad || 0), gfz = Math.sin(ghostPose.head_rad || 0);
    const gcy = cy - (gry - ry) * scale;
    const gup = ghostPose.up || [0, 1, 0];
    const gupS = gup[0] * gfx + gup[2] * gfz;
    const gtilt = Math.atan2(gupS, gup[1] || 1);
    ctx.strokeStyle = 'rgba(179, 136, 255, 0.52)';
    ctx.lineWidth = 3.5;
    ctx.beginPath();
    ctx.moveTo(cx - Math.cos(gtilt) * 26, gcy - Math.sin(gtilt) * 26);
    ctx.lineTo(cx + Math.cos(gtilt) * 26, gcy + Math.sin(gtilt) * 26);
    ctx.stroke();

    for (const gleg of (ghostPose.legs || [])) {
      const ghs = (gleg.hip_mm[0] - grx) * gfx + (gleg.hip_mm[2] - grz) * gfz;
      const gks = (gleg.knee_mm[0] - grx) * gfx + (gleg.knee_mm[2] - grz) * gfz;
      const gas = (gleg.ankle_mm[0] - grx) * gfx + (gleg.ankle_mm[2] - grz) * gfz;
      const ghx = cx + ghs * scale, ghy = cy - (gleg.hip_mm[1] - ry) * scale;
      const gkx = cx + gks * scale, gky = cy - (gleg.knee_mm[1] - ry) * scale;
      const gax = cx + gas * scale, gay = cy - (gleg.ankle_mm[1] - ry) * scale;
      ctx.strokeStyle = 'rgba(76, 201, 240, 0.42)';
      ctx.lineWidth = 2.5;
      ctx.beginPath(); ctx.moveTo(ghx, ghy); ctx.lineTo(gkx, gky); ctx.stroke();
      ctx.strokeStyle = 'rgba(179, 136, 255, 0.48)';
      ctx.lineWidth = 2.0;
      ctx.beginPath(); ctx.moveTo(gkx, gky); ctx.lineTo(gax, gay); ctx.stroke();
      ctx.fillStyle = 'rgba(179, 136, 255, 0.55)';
      ctx.beginPath(); ctx.arc(gkx, gky, 3.0, 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = 'rgba(76, 201, 240, 0.55)';
      ctx.beginPath(); ctx.arc(gax, gay, 3.6, 0, Math.PI * 2); ctx.fill();
    }
  }

  // Swing clearance trajectory preview for any airborne leg
  for (const leg of (pose.legs || [])) {
    if (!leg.planted && !leg.severed) {
      const li = leg.leg;
      let sIdx = idx, eIdx = idx;
      while (sIdx > 0 && curCase.frames[sIdx - 1].legs[li] && !curCase.frames[sIdx - 1].legs[li].planted) sIdx--;
      while (eIdx + 1 < curCase.frames.length && curCase.frames[eIdx + 1].legs[li] && !curCase.frames[eIdx + 1].legs[li].planted) eIdx++;
      sIdx = Math.max(0, sIdx - 1);
      eIdx = Math.min(curCase.frames.length - 1, eIdx + 1);
      ctx.strokeStyle = 'rgba(255, 183, 77, 0.42)';
      ctx.lineWidth = 1.5;
      ctx.setLineDash([3, 3]);
      ctx.beginPath();
      for (let k = sIdx; k <= eIdx; k++) {
        const fl = curCase.frames[k].legs[li];
        if (!fl) continue;
        const ps = (fl.ankle_mm[0] - rx) * fx + (fl.ankle_mm[2] - rz) * fz;
        const py = fl.ankle_mm[1] - ry;
        const sx = cx + ps * scale, sy = cy - py * scale;
        if (k === sIdx) ctx.moveTo(sx, sy); else ctx.lineTo(sx, sy);
      }
      ctx.stroke();
      ctx.setLineDash([]);
    }
  }

  // Pelvis bar tilted along hull up vector
  const up = pose.up || [0, 1, 0];
  const upS = up[0] * fx + up[2] * fz;
  const tiltAngle = Math.atan2(upS, up[1] || 1);
  ctx.strokeStyle = '#7cc6fe';
  ctx.lineWidth = 4;
  ctx.beginPath();
  ctx.moveTo(cx - Math.cos(tiltAngle) * 28, cy - Math.sin(tiltAngle) * 28);
  ctx.lineTo(cx + Math.cos(tiltAngle) * 28, cy + Math.sin(tiltAngle) * 28);
  ctx.stroke();

  for (const leg of (pose.legs || [])) {
    const col = legColor(leg);
    const hs = (leg.hip_mm[0] - rx) * fx + (leg.hip_mm[2] - rz) * fz;
    const ks = (leg.knee_mm[0] - rx) * fx + (leg.knee_mm[2] - rz) * fz;
    const as_ = (leg.ankle_mm[0] - rx) * fx + (leg.ankle_mm[2] - rz) * fz;
    const hx = cx + hs * scale, hy = cy - (leg.hip_mm[1] - ry) * scale;
    const kx = cx + ks * scale, ky = cy - (leg.knee_mm[1] - ry) * scale;
    const ax = cx + as_ * scale, ay = cy - (leg.ankle_mm[1] - ry) * scale;

    if ((leg.ext_pct || 0) >= 95.0) {
      ctx.strokeStyle = 'rgba(255, 92, 168, 0.5)';
      ctx.lineWidth = 7;
      ctx.beginPath(); ctx.moveTo(hx, hy); ctx.lineTo(kx, ky); ctx.lineTo(ax, ay); ctx.stroke();
    }
    ctx.strokeStyle = col;
    ctx.lineWidth = 3.0;
    ctx.beginPath(); ctx.moveTo(hx, hy); ctx.lineTo(kx, ky); ctx.stroke();
    ctx.lineWidth = 2.3;
    ctx.beginPath(); ctx.moveTo(kx, ky); ctx.lineTo(ax, ay); ctx.stroke();

    // Sole normal tick & sole pad
    const su = leg.sole_up || [0, 1, 0];
    const ns = su[0] * fx + su[2] * fz, ny = su[1];
    ctx.strokeStyle = '#9be7ff';
    ctx.lineWidth = 1.6;
    ctx.beginPath(); ctx.moveTo(ax, ay); ctx.lineTo(ax + ns * 14, ay - ny * 14); ctx.stroke();
    ctx.beginPath(); ctx.moveTo(ax - ny * 7, ay - ns * 7); ctx.lineTo(ax + ny * 7, ay + ns * 7); ctx.stroke();

    ctx.fillStyle = '#eef8fc';
    ctx.beginPath(); ctx.arc(kx, ky, 3.6, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = col;
    ctx.beginPath(); ctx.arc(ax, ay, 4.6, 0, Math.PI * 2); ctx.fill();
    ctx.fillStyle = '#cde2ec';
    ctx.font = '11px monospace';
    ctx.fillText(`L${leg.leg} ${(leg.knee_deg || 0).toFixed(0)}°`, kx + 6, ky - 4);
  }
  const minGap = minFootGapOfPose(pose);
  const groundTag = (pose.ground_y_mm !== undefined && pose.ground_y_mm !== null)
    ? ` · Floor: ${pose.ground_y_mm.toFixed(0)} mm` : '';
  const gapTag = (minGap !== null)
    ? ` · foot_gap_mm: ${minGap >= 0 ? '+' : ''}${minGap.toFixed(1)} mm` : '';
  document.getElementById('sideMeta').textContent =
    `Hull Y: ${(pose.hull_y_mm || 0).toFixed(0)} mm · Tilt: ${(pose.tilt_deg || 0).toFixed(2)}°${groundTag}${gapTag}`;
}

function frameTwitchInfo(caseObj, fi) {
  const frames = caseObj.frames || [];
  const fr = frames[fi];
  if (!fr) return { flagged: false, reason: '' };
  if (Number(fr.twitch_flag) === 1 || fr.twitch_flag === true) {
    return { flagged: true, reason: fr.twitch_reason ? String(fr.twitch_reason) : 'twitch_flag=1' };
  }
  if (fi > 0) {
    const prev = frames[fi - 1];
    const metas = caseObj.legs_meta || [];
    const curLegs = fr.legs || [];
    const prevLegs = (prev && prev.legs) || [];
    for (let li = 0; li < curLegs.length; li++) {
      const cLeg = curLegs[li];
      const pLeg = prevLegs[li];
      if (!cLeg || !pLeg || cLeg.severed || pLeg.severed) continue;
      const meta = metas[li] || {};
      const reach = (meta.l1_mm || 0) + (meta.l2_mm || 0);
      const jumpCap = reach > 1.0 ? Math.max(350.0, 0.42 * reach) : 450.0;
      const step3d = Math.hypot(
        cLeg.ankle_mm[0] - pLeg.ankle_mm[0],
        cLeg.ankle_mm[1] - pLeg.ankle_mm[1],
        cLeg.ankle_mm[2] - pLeg.ankle_mm[2]
      );
      if (step3d > jumpCap) {
        return { flagged: true, reason: `L${li} ankle jump ${step3d.toFixed(0)}mm` };
      }
      const kneeDelta = Math.abs((cLeg.knee_deg || 0) - (pLeg.knee_deg || 0));
      if (kneeDelta > 30.0) {
        return { flagged: true, reason: `L${li} Δknee ${kneeDelta.toFixed(1)}°` };
      }
    }
  }
  return { flagged: false, reason: '' };
}

function drawHildebrand(idx, alpha) {
  const ctx = hildebrandCanvas.getContext('2d');
  const W = hildebrandCanvas.width, H = hildebrandCanvas.height;
  ctx.clearRect(0, 0, W, H);
  const frames = curCase.frames;
  const n = Math.max(1, frames.length);
  const legCount = curCase.leg_count || ((frames[0] && frames[0].legs) ? frames[0].legs.length : 0);
  const x0 = 68, bw = W - 88;
  const rh = Math.min(20, Math.max(9, Math.floor((H - 24) / Math.max(1, legCount)) - 4));

  ctx.font = '11px monospace';
  for (let li = 0; li < legCount; li++) {
    const y = 12 + li * (rh + 4);
    ctx.fillStyle = '#95bacd';
    ctx.fillText('Leg ' + li, 12, y + rh - 3);
    ctx.fillStyle = '#132330';
    ctx.fillRect(x0, y, bw, rh);
    for (let fi = 0; fi < n; fi++) {
      const leg = frames[fi].legs && frames[fi].legs[li];
      if (!leg) continue;
      const sx = x0 + (fi / n) * bw, sw = Math.max(1.5, bw / n + 0.4);
      if (leg.severed) {
        ctx.fillStyle = 'rgba(255, 77, 94, 0.7)';
        ctx.fillRect(sx, y, sw, rh);
      } else if (leg.planted) {
        ctx.fillStyle = (leg.ready === undefined || leg.ready) ? '#3ee08f' : '#4cc9f0';
        ctx.fillRect(sx, y, sw, rh);
      } else {
        ctx.fillStyle = 'rgba(255, 183, 77, 0.25)';
        ctx.fillRect(sx, y + rh * 0.38, sw, rh * 0.24);
      }
    }
  }

  // Crimson twitch_flag markers along the top of the Hildebrand footfall bar
  let twitchCount = 0;
  const stripBottom = 12 + Math.max(1, legCount) * (rh + 4) - 4;
  for (let fi = 0; fi < n; fi++) {
    const twInfo = frameTwitchInfo(curCase, fi);
    if (!twInfo.flagged) continue;
    twitchCount++;
    const tx = x0 + ((fi + 0.5) / n) * bw;
    const twW = Math.max(3.2, bw / n + 0.6);
    ctx.fillStyle = 'rgba(255, 46, 76, 0.20)';
    ctx.fillRect(tx - twW * 0.5, 12, twW, Math.max(6, stripBottom - 12));
    ctx.fillStyle = '#ff2e4c';
    ctx.fillRect(tx - twW * 0.5, 1, twW, 5.5);
    ctx.beginPath();
    ctx.moveTo(tx - 3.6, 6.5);
    ctx.lineTo(tx + 3.6, 6.5);
    ctx.lineTo(tx, 11.2);
    ctx.closePath();
    ctx.fill();
  }

  // AnchorTrace event markers
  for (let fi = 0; fi < n; fi++) {
    for (const ev of (frames[fi].events || [])) {
      const li = ev.leg || 0;
      if (li >= 0 && li < legCount) {
        const ex = x0 + ((fi + 0.5) / n) * bw;
        const ey = 12 + li * (rh + 4) + rh * 0.5;
        ctx.fillStyle = '#ffe066';
        ctx.beginPath(); ctx.arc(ex, ey, 3.2, 0, Math.PI * 2); ctx.fill();
      }
    }
  }
  const curX = x0 + ((idx + alpha) / Math.max(1, n - 1 || 1)) * bw;
  ctx.strokeStyle = '#ffffff';
  ctx.lineWidth = 1.6;
  ctx.beginPath(); ctx.moveTo(curX, 4); ctx.lineTo(curX, H - 4); ctx.stroke();

  const evs = (frames[idx] && frames[idx].events) || [];
  const curTw = frameTwitchInfo(curCase, idx);
  const twSuffix = ` · Twitches: ${twitchCount}` + (curTw.flagged ? ` [TWITCH: ${curTw.reason}]` : '');
  document.getElementById('eventMeta').textContent = (evs.length
    ? 'Events @ tick ' + frames[idx].tick + ': ' + evs.map(e => `L${e.leg}:${e.reason}`).join(', ')
    : 'Events @ tick ' + frames[idx].tick + ': none') + twSuffix;
}

function drawSparklines(idx, alpha) {
  const ctx = sparkCanvas.getContext('2d');
  const W = sparkCanvas.width, H = sparkCanvas.height;
  ctx.clearRect(0, 0, W, H);
  const frames = curCase.frames;
  const gFrames = (showGhost && curCompareCase && curCompareCase.frames) ? curCompareCase.frames : null;
  const n = Math.max(1, frames.length);
  const x0 = 68, bw = W - 88;
  const bands = [
    { label: 'HullY/Tilt', y: 8, h: 50 },
    { label: 'Speed %', y: 68, h: 48 },
    { label: 'CoM mm', y: 126, h: 50 },
    { label: 'CPU µs', y: 186, h: 54 }
  ];
  ctx.font = '11px monospace';
  bands.forEach(b => {
    ctx.fillStyle = '#12212d';
    ctx.fillRect(x0, b.y, bw, b.h);
    ctx.fillStyle = '#8eb1c4';
    ctx.fillText(b.label, 8, b.y + b.h * 0.58);
  });

  const plotLine = (vals, band, color, lo, hi, dashed, countDenom) => {
    if (!vals.length) return;
    const denom = Math.max(1, (countDenom !== undefined ? countDenom : vals.length) - 1);
    if (Math.abs(hi - lo) < 1e-6) hi = lo + 1.0;
    ctx.strokeStyle = color;
    ctx.lineWidth = dashed ? 1.3 : 1.6;
    if (dashed) ctx.setLineDash([4, 3]);
    ctx.beginPath();
    vals.forEach((v, i) => {
      const px = x0 + (Math.min(i, denom) / denom) * bw;
      const py = band.y + band.h - 3 - ((v - lo) / (hi - lo)) * (band.h - 6);
      if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
    });
    ctx.stroke();
    if (dashed) ctx.setLineDash([]);
  };

  const hullVals = frames.map(f => f.hull_y_mm || 0);
  const gHullVals = gFrames ? gFrames.map(f => f.hull_y_mm || 0) : [];
  const hullLo = Math.min(...hullVals, ...(gHullVals.length ? gHullVals : hullVals));
  const hullHi = Math.max(...hullVals, ...(gHullVals.length ? gHullVals : hullVals));
  if (gHullVals.length) plotLine(gHullVals, bands[0], 'rgba(76, 201, 240, 0.55)', hullLo, hullHi, true, n);
  plotLine(hullVals, bands[0], '#7cc6fe', hullLo, hullHi, false, n);

  const tiltVals = frames.map(f => f.tilt_deg || 0);
  const gTiltVals = gFrames ? gFrames.map(f => f.tilt_deg || 0) : [];
  const tiltHi = Math.max(1.0, ...tiltVals, ...(gTiltVals.length ? gTiltVals : [0]));
  if (gTiltVals.length) plotLine(gTiltVals, bands[0], 'rgba(179, 136, 255, 0.60)', 0, tiltHi, true, n);
  plotLine(tiltVals, bands[0], '#ffb74d', 0, tiltHi, false, n);

  const spdVals = frames.map(f => f.speed_pct || 0);
  const gSpdVals = gFrames ? gFrames.map(f => f.speed_pct || 0) : [];
  const spdHi = Math.max(110, ...spdVals, ...(gSpdVals.length ? gSpdVals : [0]));
  if (gSpdVals.length) plotLine(gSpdVals, bands[1], 'rgba(179, 136, 255, 0.62)', 0, spdHi, true, n);
  plotLine(spdVals, bands[1], '#3ee08f', 0, spdHi, false, n);

  const comVals = frames.map(f => f.com_margin_mm || 0);
  const gComVals = gFrames ? gFrames.map(f => f.com_margin_mm || 0) : [];
  const comLo = Math.min(-20, ...comVals, ...(gComVals.length ? gComVals : [0]));
  const comHi = Math.max(50, ...comVals, ...(gComVals.length ? gComVals : [0]));
  const zeroY = bands[2].y + bands[2].h - 3 - ((0 - comLo) / (comHi - comLo)) * (bands[2].h - 6);
  ctx.strokeStyle = 'rgba(255, 77, 94, 0.45)';
  ctx.beginPath(); ctx.moveTo(x0, zeroY); ctx.lineTo(x0 + bw, zeroY); ctx.stroke();
  if (gComVals.length) plotLine(gComVals, bands[2], 'rgba(179, 136, 255, 0.62)', comLo, comHi, true, n);
  plotLine(comVals, bands[2], '#4cc9f0', comLo, comHi, false, n);

  // Stacked CPU µs (route, motor, feet, world)
  const cpuMax = Math.max(10, ...frames.map(f => (f.cpu_us && f.cpu_us.total) || 0));
  const cpuColors = [['route', '#4cc9f0'], ['motor', '#ffb74d'], ['feet', '#3ee08f'], ['world', '#b388ff']];
  const barW = Math.max(1.2, bw / n);
  for (let i = 0; i < n; i++) {
    const cu = frames[i].cpu_us || {};
    let acc = 0;
    const px = x0 + (i / n) * bw;
    for (const [key, col] of cpuColors) {
      const v = cu[key] || 0;
      if (v > 0) {
        const hBar = (v / cpuMax) * (bands[3].h - 4);
        const py = bands[3].y + bands[3].h - 2 - ((acc + v) / cpuMax) * (bands[3].h - 4);
        ctx.fillStyle = col;
        ctx.fillRect(px, py, barW, hBar);
        acc += v;
      }
    }
  }

  const curX = x0 + ((idx + alpha) / Math.max(1, n - 1)) * bw;
  ctx.strokeStyle = '#ffffff';
  ctx.lineWidth = 1.4;
  ctx.beginPath(); ctx.moveTo(curX, 4); ctx.lineTo(curX, H - 4); ctx.stroke();

  const cuNow = (frames[idx] && frames[idx].cpu_us) || {};
  document.getElementById('cpuMeta').textContent =
    `CPU @ tick ${frames[idx].tick}: total=${cuNow.total || 0}µs (route=${cuNow.route || 0}, motor=${cuNow.motor || 0}, feet=${cuNow.feet || 0}, world=${cuNow.world || 0})`;
}

function renderReadout(pose, ghostPose, idx) {
  const readout = document.getElementById('readout');
  readout.textContent = '';
  const items = [
    ['Case / Frame', `${curCase.key} · tick ${pose.tick} + α=${Number(alphaSlider.value).toFixed(2)} (${(Number(alphaSlider.value) * 50).toFixed(1)} ms)`],
    ['Root (mm)', `[${pose.root_mm.map(v => v.toFixed(1)).join(', ')}]`],
    ['Speed / Tilt', `${(pose.speed_pct || 0).toFixed(1)}% · tilt ${(pose.tilt_deg || 0).toFixed(2)}°`],
    ['Legs State', (pose.legs || []).map(l => `L${l.leg}:${l.severed ? 'SEV' : (l.planted ? (l.ready ? 'RDY' : 'PND') : 'SWG')}(${(l.ext_pct || 0).toFixed(0)}%)`).join(' ')]
  ];
  const tw = frameTwitchInfo(curCase, idx);
  if (tw.flagged) {
    items.push(['Twitch Alert', tw.reason]);
  }
  const gapParts = (pose.legs || [])
    .filter(l => l.foot_gap_mm !== undefined && l.foot_gap_mm !== null)
    .map(l => `L${l.leg}:${l.foot_gap_mm >= 0 ? '+' : ''}${l.foot_gap_mm.toFixed(1)}`);
  if (gapParts.length || (pose.ground_y_mm !== undefined && pose.ground_y_mm !== null)) {
    const gStr = (pose.ground_y_mm !== undefined && pose.ground_y_mm !== null) ? `ground=${pose.ground_y_mm.toFixed(0)}mm · ` : '';
    items.push(['Foot Gap (mm)', gStr + (gapParts.join(' ') || 'n/a')]);
  }
  if (ghostPose) {
    const dPos = Math.hypot(pose.root_mm[0] - ghostPose.root_mm[0], pose.root_mm[2] - ghostPose.root_mm[2]);
    const dY = (pose.hull_y_mm || 0) - (ghostPose.hull_y_mm || 0);
    const dSpd = (pose.speed_pct || 0) - (ghostPose.speed_pct || 0);
    const dTilt = (pose.tilt_deg || 0) - (ghostPose.tilt_deg || 0);
    items.push([
      'Ghost A/B Δ',
      `Δxz=${dPos.toFixed(1)}mm · Δy=${dY >= 0 ? '+' : ''}${dY.toFixed(1)}mm · Δspd=${dSpd >= 0 ? '+' : ''}${dSpd.toFixed(1)}% · Δtilt=${dTilt >= 0 ? '+' : ''}${dTilt.toFixed(2)}°`
    ]);
  }
  for (const [k, v] of items) {
    const d = document.createElement('div');
    d.className = 'kv';
    const b = document.createElement('strong');
    b.textContent = k + ': ';
    d.appendChild(b);
    d.appendChild(document.createTextNode(v));
    readout.appendChild(d);
  }
}

function renderAll() {
  const idx = Math.max(0, Math.min(curCase.frames.length - 1, Number(tickSlider.value)));
  const alpha = Number(alphaSlider.value);
  const pose = evaluatePose(idx, alpha);
  const ghostPose = evaluateGhostPose(idx, alpha);
  tickOut.textContent = String(pose.tick);
  alphaOut.textContent = `${alpha.toFixed(2)} (+${(alpha * 50).toFixed(1)}ms)`;
  drawTopView(pose, idx, ghostPose);
  drawSideView(pose, idx, ghostPose);
  drawHildebrand(idx, alpha);
  drawSparklines(idx, alpha);
  renderReadout(pose, ghostPose, idx);
}

function jumpTo(idx, alpha, label) {
  const clamped = Math.max(0, Math.min(curCase.frames.length - 1, idx));
  tickSlider.value = String(clamped);
  alphaSlider.value = Number(alpha || 0).toFixed(2);
  if (label) jumpStatus.textContent = label;
  renderAll();
}

function scrubFromCanvas(e, canvas) {
  const r = canvas.getBoundingClientRect();
  const sx = (e.clientX - r.left) * (canvas.width / Math.max(1, r.width));
  const frac = (sx - 68) / (canvas.width - 88);
  const f = Math.round(Math.max(0, Math.min(1, frac)) * Math.max(0, curCase.frames.length - 1));
  jumpTo(f, 0.0, `Scrub -> tick ${curCase.frames[f] ? curCase.frames[f].tick : f}`);
}

document.getElementById('jumpNextTwitch').addEventListener('click', () => {
  const n = curCase.frames.length;
  const start = Number(tickSlider.value) || 0;
  for (let off = 1; off <= n; off++) {
    const fi = (start + off) % n;
    const tw = frameTwitchInfo(curCase, fi);
    if (tw.flagged) {
      jumpTo(fi, 0.0, `Twitch @ tick ${curCase.frames[fi].tick}: ${tw.reason}`);
      return;
    }
  }
  jumpStatus.textContent = 'No twitch frames in case';
});

document.getElementById('jumpPeakSwingKneeDps').addEventListener('click', () => {
  let bestIdx = 0, bestAlpha = 0.0, bestLeg = 0, bestDps = 0.0, foundSwing = false;
  const n = curCase.frames.length;
  if (n >= 2) {
    let prevPose = evaluatePoseForCase(curCase, 0, 0.0);
    for (let i = 0; i < n - 1; i++) {
      const f0Legs = curCase.frames[i].legs || [];
      const f1Legs = curCase.frames[i + 1].legs || [];
      for (let s = 1; s <= 10; s++) {
        const a = s === 10 ? 0.0 : s * 0.10;
        const nextI = s === 10 ? i + 1 : i;
        const curPose = evaluatePoseForCase(curCase, nextI, a);
        for (let li = 0; li < (curPose.legs || []).length; li++) {
          const l0 = f0Legs[li], l1 = f1Legs[li];
          const isSwing = (l0 && !l0.planted && !l0.severed) || (l1 && !l1.planted && !l1.severed);
          if (!isSwing) continue;
          foundSwing = true;
          const pLeg = prevPose.legs && prevPose.legs[li];
          const cLeg = curPose.legs[li];
          if (pLeg && cLeg) {
            const dps = Math.abs((cLeg.knee_deg || 0) - (pLeg.knee_deg || 0)) / 0.005;
            if (dps > bestDps) {
              bestDps = dps;
              bestIdx = nextI;
              bestAlpha = a;
              bestLeg = li;
            }
          }
        }
        prevPose = curPose;
      }
    }
  }
  if (!foundSwing) {
    jumpStatus.textContent = 'No swing frames in case';
    return;
  }
  jumpTo(
    bestIdx,
    bestAlpha,
    `Peak Swing Knee: L${bestLeg} ${bestDps.toFixed(0)} °/s @ tick ${curCase.frames[bestIdx].tick}+${bestAlpha.toFixed(2)}`
  );
});

document.getElementById('jumpPeakTilt').addEventListener('click', () => {
  let bestIdx = 0, bestVal = -1;
  curCase.frames.forEach((fr, i) => {
    const v = Math.abs(fr.tilt_deg || 0);
    if (v > bestVal) { bestVal = v; bestIdx = i; }
  });
  jumpTo(bestIdx, 0.0, `Peak Tilt: ${bestVal.toFixed(2)}° @ tick ${curCase.frames[bestIdx].tick}`);
});

document.getElementById('jumpMinCom').addEventListener('click', () => {
  let bestIdx = 0, bestVal = Infinity;
  curCase.frames.forEach((fr, i) => {
    const v = (fr.com_margin_mm !== undefined) ? fr.com_margin_mm : 0;
    if (v < bestVal) { bestVal = v; bestIdx = i; }
  });
  jumpTo(bestIdx, 0.0, `Min CoM: ${bestVal.toFixed(1)} mm @ tick ${curCase.frames[bestIdx].tick}`);
});

document.getElementById('jumpMaxPelvis').addEventListener('click', () => {
  let bestIdx = 0, bestVal = 0;
  for (let i = 1; i < curCase.frames.length; i++) {
    const y0 = curCase.frames[i - 1].hull_y_mm ?? curCase.frames[i - 1].root_mm[1];
    const y1 = curCase.frames[i].hull_y_mm ?? curCase.frames[i].root_mm[1];
    const dy = Math.abs(y1 - y0);
    if (dy > bestVal) { bestVal = dy; bestIdx = i; }
  }
  jumpTo(bestIdx, 0.0, `Max ΔPelvis: ${bestVal.toFixed(1)} mm @ tick ${curCase.frames[bestIdx].tick}`);
});

document.getElementById('jumpMaxKneeDps').addEventListener('click', () => {
  let bestIdx = 0, bestAlpha = 0.0, bestDps = 0.0;
  const n = curCase.frames.length;
  if (n >= 2) {
    let prevPose = evaluatePoseForCase(curCase, 0, 0.0);
    for (let i = 0; i < n - 1; i++) {
      for (let s = 1; s <= 10; s++) {
        const a = s === 10 ? 0.0 : s * 0.10;
        const nextI = s === 10 ? i + 1 : i;
        const curPose = evaluatePoseForCase(curCase, nextI, a);
        for (let li = 0; li < (curPose.legs || []).length; li++) {
          const pLeg = prevPose.legs && prevPose.legs[li];
          const cLeg = curPose.legs[li];
          if (pLeg && cLeg) {
            const dps = Math.abs((cLeg.knee_deg || 0) - (pLeg.knee_deg || 0)) / 0.005;
            if (dps > bestDps) {
              bestDps = dps;
              bestIdx = nextI;
              bestAlpha = a;
            }
          }
        }
        prevPose = curPose;
      }
    }
  }
  jumpTo(bestIdx, bestAlpha, `Max Knee: ${bestDps.toFixed(0)} °/s @ tick ${curCase.frames[bestIdx].tick}+${bestAlpha.toFixed(2)}`);
});

document.getElementById('jumpPeakCpu').addEventListener('click', () => {
  let bestIdx = 0, bestCpu = -1;
  curCase.frames.forEach((fr, i) => {
    const v = (fr.cpu_us && fr.cpu_us.total) || 0;
    if (v > bestCpu) { bestCpu = v; bestIdx = i; }
  });
  jumpTo(bestIdx, 0.0, `Peak CPU: ${bestCpu} µs @ tick ${curCase.frames[bestIdx].tick}`);
});

document.getElementById('jumpNextEvent').addEventListener('click', () => {
  const n = curCase.frames.length;
  const start = Number(tickSlider.value) || 0;
  for (let off = 1; off <= n; off++) {
    const fi = (start + off) % n;
    const evs = curCase.frames[fi].events || [];
    if (evs.length > 0) {
      jumpTo(fi, 0.0, `Event @ tick ${curCase.frames[fi].tick}: L${evs[0].leg}:${evs[0].reason}`);
      return;
    }
  }
  jumpStatus.textContent = 'No AnchorTrace events in case';
});

function buildBlastLoadCommand() {
  const idx = Number(tickSlider.value) || 0;
  const curTick = curCase.frames[idx] ? curCase.frames[idx].tick : idx;
  let snapPath = null;
  if (SUMMARY && Array.isArray(SUMMARY.runs)) {
    const matchRun = SUMMARY.runs.find(r =>
      (r.surface === curCase.surface && r.walker === curCase.walker) ||
      ((r.surface + '/' + r.walker) === curCase.key)
    );
    if (matchRun && Array.isArray(matchRun.snapshots) && matchRun.snapshots.length) {
      let bestDist = Infinity;
      for (const s of matchRun.snapshots) {
        if (typeof s === 'string') {
          if (!snapPath) snapPath = s;
        } else if (s && s.path) {
          const d = (s.tick !== undefined) ? Math.abs(Number(s.tick) - curTick) : 1e9;
          if (d < bestDist) { bestDist = d; snapPath = s.path; }
        }
      }
    }
  }
  if (!snapPath) {
    const slug = String(curCase.key || 'case').toLowerCase().replace(/[^a-z0-9]+/g, '-');
    snapPath = `snapshots/${slug}-peak-tilt.bin`;
  }
  return `target\\sim-test\\blast.exe --load "${snapPath}" --paused`;
}

document.getElementById('copyBlastBtn').addEventListener('click', () => {
  const cmd = buildBlastLoadCommand();
  const done = () => { jumpStatus.textContent = 'Copied: ' + cmd; };
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(cmd).then(done).catch(() => fallbackCopy(cmd, done));
  } else {
    fallbackCopy(cmd, done);
  }
});

function fallbackCopy(text, cb) {
  const ta = document.createElement('textarea');
  ta.value = text;
  document.body.appendChild(ta);
  ta.select();
  try { document.execCommand('copy'); } catch (_) {}
  document.body.removeChild(ta);
  cb();
}

hildebrandCanvas.addEventListener('click', e => scrubFromCanvas(e, hildebrandCanvas));
sparkCanvas.addEventListener('click', e => scrubFromCanvas(e, sparkCanvas));
caseSelect.addEventListener('change', selectCase);
tickSlider.addEventListener('input', renderAll);
alphaSlider.addEventListener('input', renderAll);

function togglePlay() {
  playing = !playing;
  playBtn.textContent = playing ? '⏸ Pause' : '▶ Play';
  playBtn.classList.toggle('active', playing);
}

function toggleGhost() {
  if (!hasCompareTrace || !curCompareCase) return;
  showGhost = !showGhost;
  syncGhostButton();
  renderAll();
}

playBtn.addEventListener('click', togglePlay);
ghostBtn.addEventListener('click', toggleGhost);
speed1xBtn.addEventListener('click', () => {
  speedScale = 1.0;
  speed1xBtn.classList.add('active');
  speedSlowBtn.classList.remove('active');
});
speedSlowBtn.addEventListener('click', () => {
  speedScale = 0.25;
  speedSlowBtn.classList.add('active');
  speed1xBtn.classList.remove('active');
});
modeBtn.addEventListener('click', () => {
  useHermite = !useHermite;
  modeBtn.textContent = useHermite ? 'Hermite C¹' : 'Linear Lerp';
  modeBtn.classList.toggle('active', useHermite);
  renderAll();
});

window.addEventListener('keydown', e => {
  const tag = (e.target && e.target.tagName) ? e.target.tagName.toUpperCase() : '';
  if (tag === 'TEXTAREA' || tag === 'SELECT') return;
  if (e.code === 'Space') {
    e.preventDefault();
    togglePlay();
    return;
  }
  if ((e.key === 'g' || e.key === 'G') && !e.ctrlKey && !e.metaKey && !e.altKey) {
    e.preventDefault();
    toggleGhost();
    return;
  }
  if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
    e.preventDefault();
    const maxIdx = Math.max(0, curCase.frames.length - 1);
    let idx = Number(tickSlider.value) || 0;
    let alpha = Number(alphaSlider.value) || 0.0;
    const dir = e.key === 'ArrowRight' ? 1 : -1;
    if (e.shiftKey) {
      idx = Math.max(0, Math.min(maxIdx, idx + dir));
    } else {
      alpha = Math.round((alpha + dir * 0.10) * 100) / 100;
      if (alpha >= 1.0) {
        if (idx < maxIdx) { idx += 1; alpha = 0.0; }
        else { alpha = 0.0; }
      } else if (alpha < 0.0) {
        if (idx > 0) { idx -= 1; alpha = 0.90; }
        else { alpha = 0.0; }
      }
    }
    jumpTo(idx, alpha, `Step -> tick ${curCase.frames[idx].tick} + α=${alpha.toFixed(2)}`);
  }
});

setInterval(() => {
  if (!playing || !curCase.frames.length) return;
  let idx = Number(tickSlider.value);
  let alpha = Math.round((Number(alphaSlider.value) + (speedScale >= 1.0 ? 0.20 : 0.10)) * 100) / 100;
  if (alpha >= 1.0) {
    alpha = 0.0;
    idx = (idx + 1) % curCase.frames.length;
  }
  tickSlider.value = String(idx);
  alphaSlider.value = alpha.toFixed(2);
  renderAll();
}, 20);

if (Array.isArray(PREVIEWS) && PREVIEWS.length) {
  const strip = document.getElementById('previewStrip');
  for (const rel of PREVIEWS) {
    const img = document.createElement('img');
    img.src = rel;
    img.alt = rel;
    strip.appendChild(img);
  }
}

selectCase();
</script>
</body>
</html>
"""


def make_inspector_html(trace, summary=None, preview_rel_paths=None, compare_trace=None):
    validate_trace(trace)
    if compare_trace is not None:
        validate_trace(compare_trace)
    return (
        INSPECTOR_HTML_TEMPLATE
        .replace("__TRACE_JSON__", _safe_script_json(trace))
        .replace("__COMPARE_TRACE_JSON__", _safe_script_json(compare_trace) if compare_trace is not None else "null")
        .replace("__SUMMARY_JSON__", _safe_script_json(summary or {}))
        .replace("__PREVIEWS_JSON__", _safe_script_json(preview_rel_paths or []))
    )


def write_inspector_bundle(trace, out_dir, summary=None, preview_paths=None, compare_trace=None):
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    rel_previews = []
    for p in preview_paths or []:
        p = Path(p)
        if p.is_file():
            dest = out_dir / p.name
            if p.resolve() != dest.resolve():
                shutil.copyfile(p, dest)
            rel_previews.append(dest.name)
    svg_path = out_dir / "biomechanics.svg"
    html_path = out_dir / "index.html"
    svg_path.write_text(make_biomechanics_svg(trace), encoding="utf-8")
    html_path.write_text(
        make_inspector_html(
            trace, summary=summary, preview_rel_paths=rel_previews, compare_trace=compare_trace
        ),
        encoding="utf-8",
    )
    return dict(html=str(html_path), svg=str(svg_path))


# ---------------------------------------------------------------------------
# Optional Snapshot Preview Strip & Parallel Contact Sheet (--capture-previews)
# ---------------------------------------------------------------------------

def locate_blast_binary(explicit_path=None, root=None):
    if explicit_path:
        p = Path(explicit_path).resolve()
        if not p.is_file():
            raise FileNotFoundError(f"Explicit --blast-binary not found: {p}")
        return p
    root = Path(root or fast.ROOT)
    names = ["blast.exe", "blast"] if os.name == "nt" else ["blast", "blast.exe"]
    for profile_dir in ("sim-test", "release", "debug"):
        for name in names:
            cand = root / "target" / profile_dir / name
            if cand.is_file():
                return cand.resolve()
    raise FileNotFoundError("Could not locate blast executable in target/{sim-test,release}/")


def _match_snapshot_metadata(snap_path, summary):
    """Match a .bin snapshot file to its RunSummary metrics and tick/phase tag."""
    stem = snap_path.stem
    tag = stem
    tick_label = None
    matched_run = None
    runs = (summary or {}).get("runs") or []

    for r in runs:
        for entry in r.get("snapshots") or []:
            if isinstance(entry, dict) and entry.get("path"):
                if Path(entry["path"]).name == snap_path.name:
                    matched_run = r
                    tag = str(entry.get("tag") or entry.get("label") or stem)
                    if entry.get("tick") is not None:
                        tick_label = f"t={entry['tick']}"
                    break
            elif isinstance(entry, str) and Path(entry).name == snap_path.name:
                matched_run = r
                break
        if matched_run is not None:
            break

    if matched_run is None:
        lower_stem = stem.lower()
        for r in runs:
            s_slug = str(r.get("surface_slug") or r.get("surface") or "").lower()
            w_slug = str(r.get("walker_slug") or r.get("walker") or "").lower()
            prefix = f"{s_slug}-{w_slug}-"
            if s_slug and w_slug and lower_stem.startswith(prefix):
                matched_run = r
                tag = stem[len(prefix):]
                break

    if tick_label is None:
        m_tick = re.search(r"(?:^|[-_])t(\d+)(?:$|[-_])", stem)
        if m_tick:
            tick_label = f"t={m_tick.group(1)}"
        elif matched_run is not None:
            if tag.endswith("start"):
                tick_label = "t=5"
            elif tag.endswith("end") and matched_run.get("ticks_simulated") is not None:
                tick_label = f"t={matched_run['ticks_simulated']}"

    return dict(run=matched_run, tag=tag, tick_label=tick_label)


def make_contact_sheet_html(bins, previews, blast_binary, summary=None):
    """Render self-contained dark-themed previews/contact-sheet.html for .preview.jpg cards."""
    cards_html = []
    for snap, jpg in zip(bins, previews):
        meta = _match_snapshot_metadata(snap, summary)
        run = meta["run"]
        case_title = (
            f"{run.get('surface_slug') or run.get('surface')}/{run.get('walker_slug') or run.get('walker')}"
            if run else snap.stem
        )
        tag_str = meta["tag"]
        tick_str = meta["tick_label"] or "snapshot"
        metrics_str = "No companion run metrics"
        if run:
            reach_str = "OK" if run.get("reached") else "FAIL"
            metrics_str = (
                f"Reach: {reach_str} · Spd: {float(run.get('mean_spd_pct', 0.0)):.1f}% · "
                f"Stalls: {int(run.get('stall_ticks', 0))} · "
                f"PelvDy: {float(run.get('max_pelvis_dy_u', 0.0)):.3f}u · "
                f"Tilt: {float(run.get('max_tilt_step_deg', 0.0)):.2f}° · "
                f"CoM: {float(run.get('min_com_margin_mm', 0.0)):.1f}mm"
            )
        blast_cmd = f'"{blast_binary}" --load "{snap.resolve()}" --paused'
        esc_jpg = html.escape(jpg.name, quote=True)
        esc_case = html.escape(case_title)
        esc_tag = html.escape(tag_str)
        esc_tick = html.escape(tick_str)
        esc_metrics = html.escape(metrics_str)
        esc_cmd = html.escape(blast_cmd, quote=True)
        cards_html.append(
            f'<div class="card">'
            f'<div class="card-hdr"><strong>{esc_case}</strong>'
            f'<span><span class="pill">{esc_tag}</span> <span class="pill tick">{esc_tick}</span></span></div>'
            f'<img src="{esc_jpg}" alt="{esc_case} {esc_tag}">'
            f'<div class="metrics">{esc_metrics}</div>'
            f'<div class="cmd-row"><code class="cmd">{esc_cmd}</code>'
            f'<button type="button" data-cmd="{esc_cmd}" onclick="copyCmd(this)">Copy blast --load</button></div>'
            f'</div>'
        )

    body_cards = "\n".join(cards_html)
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Walking Lab · Snapshot Contact Sheet</title>
<style>
  body {{
    margin: 0; padding: 18px 22px; background: #0b131a; color: #d7e9f2;
    font: 12px/1.45 ui-monospace, SFMono-Regular, Consolas, monospace;
  }}
  h1 {{ margin: 0 0 6px 0; font-size: 16px; color: #eef8fc; }}
  .sub {{ color: #88acc0; margin-bottom: 14px; }}
  .grid {{ display: grid; grid-template-columns: repeat(auto-fill, minmax(360px, 1fr)); gap: 12px; }}
  .card {{ background: #101d27; border: 1px solid #233a4a; border-radius: 4px; padding: 10px; }}
  .card-hdr {{ display: flex; justify-content: space-between; align-items: center; margin-bottom: 8px; gap: 6px; }}
  .pill {{ background: #182c3a; border: 1px solid #305066; padding: 1px 6px; border-radius: 3px; font-size: 11px; }}
  .pill.tick {{ color: #7cc6fe; }}
  img {{ width: 100%; height: auto; display: block; border: 1px solid #1d313f; border-radius: 3px; margin-bottom: 8px; }}
  .metrics {{ color: #9ec0d2; font-size: 11px; margin-bottom: 8px; }}
  .cmd-row {{ display: flex; gap: 6px; align-items: center; }}
  code.cmd {{
    flex: 1; overflow-x: auto; white-space: nowrap; background: #0d161e;
    border: 1px solid #1d313f; padding: 5px 7px; border-radius: 3px; color: #bfe6ff;
  }}
  button {{
    background: #182c3a; color: #d7e9f2; border: 1px solid #305066;
    padding: 5px 8px; border-radius: 3px; font: inherit; cursor: pointer; white-space: nowrap;
  }}
  button:hover {{ border-color: #7cc6fe; color: #fff; }}
</style>
</head>
<body>
<h1>RTS-VOX · Walking Lab Snapshot Contact Sheet ({len(previews)} previews)</h1>
<div class="sub">Companion .preview.jpg sheet · Click Copy blast --load to inspect any 3D voxel snapshot interactively</div>
<div class="grid">
{body_cards}
</div>
<script>
function copyCmd(btn) {{
  const cmd = btn.getAttribute('data-cmd') || '';
  const mark = () => {{ const old = btn.textContent; btn.textContent = 'Copied!'; setTimeout(() => btn.textContent = old, 1200); }};
  if (navigator.clipboard && navigator.clipboard.writeText) {{
    navigator.clipboard.writeText(cmd).then(mark).catch(() => fallback(cmd, mark));
  }} else {{
    fallback(cmd, mark);
  }}
}}
function fallback(cmd, cb) {{
  const ta = document.createElement('textarea');
  ta.value = cmd; document.body.appendChild(ta); ta.select();
  try {{ document.execCommand('copy'); }} catch (_) {{}}
  document.body.removeChild(ta); cb();
}}
</script>
</body>
</html>
"""


def capture_snapshot_previews(snapshot_dir, out_dir, env, timeout=180, blast_binary=None, summary=None):
    """Capture .bin snapshots in parallel (max 2 blast.exe workers) + write previews/contact-sheet.html."""
    snapshot_dir = Path(snapshot_dir)
    bins = sorted(snapshot_dir.glob("*.bin"))
    if not bins:
        raise ValueError(f"No .bin snapshots found in {snapshot_dir} for --capture-previews")
    blast = locate_blast_binary(blast_binary)
    captures_dir = Path(out_dir) / "previews"
    captures_dir.mkdir(parents=True, exist_ok=True)

    def _capture_single(snap):
        png_path = captures_dir / f"{snap.stem}.png"
        if png_path.is_dir():
            shutil.rmtree(png_path)
        else:
            png_path.unlink(missing_ok=True)
        stage_dir = captures_dir / f"_shot_{snap.stem}"
        if stage_dir.exists():
            shutil.rmtree(stage_dir)
        cmd = [
            str(blast),
            "--load", str(snap),
            "--paused",
            "--capture", str(stage_dir),
            "--profile-background",
            "--compute-workers", "4",
            "--fps-limit", "200",
        ]
        code, _, _ = fast.run(cmd, captures_dir / f"capture-{snap.stem}.log", timeout, env)
        shot_png = stage_dir / "0000.png"
        if not shot_png.is_file() and stage_dir.is_dir():
            candidates = sorted(stage_dir.glob("*.png"))
            if candidates:
                shot_png = candidates[0]
        if code or not shot_png.is_file():
            raise RuntimeError(f"Snapshot capture failed for {snap.name} (rc={code})")
        os.replace(shot_png, png_path)
        shutil.rmtree(stage_dir, ignore_errors=True)
        return png_path

    max_workers = min(2, len(bins))
    with ThreadPoolExecutor(max_workers=max_workers) as pool:
        futures = [pool.submit(_capture_single, snap) for snap in bins]
        png_paths = [fut.result() for fut in futures]

    preview_script = fast.ROOT / "scripts/image-preview.py"
    cmd_prev = [sys.executable, str(preview_script), *[str(p) for p in png_paths]]
    code, _, _ = fast.run(cmd_prev, captures_dir / "image-preview.log", timeout, env)
    if code:
        raise RuntimeError(f"scripts/image-preview.py failed (rc={code})")

    previews = []
    for png in png_paths:
        jpg = png.with_name(f"{png.stem}.preview.jpg")
        if not jpg.is_file():
            raise RuntimeError(f"Missing expected preview JPEG: {jpg}")
        previews.append(jpg)

    contact_sheet_path = captures_dir / "contact-sheet.html"
    contact_sheet_path.write_text(
        make_contact_sheet_html(bins, previews, blast, summary=summary),
        encoding="utf-8",
    )
    return previews


# ---------------------------------------------------------------------------
# CLI Command Construction & Execution Modes
# ---------------------------------------------------------------------------

def build_sim_command(binary, args, json_out, trace_out=None, snapshot_dir=None, override_paths=None):
    override_paths = override_paths or {}
    cmd = [str(binary)]
    if args.walkers:
        cmd += ["--walkers", args.walkers]
    if args.surfaces:
        cmd += ["--surfaces", args.surfaces]
    elif args.preset:
        cmd += ["--preset", args.preset]
    if getattr(args, "scenario", "solo") and args.scenario != "solo":
        cmd += ["--scenario", args.scenario]
    if args.ticks is not None:
        cmd += ["--ticks", str(args.ticks)]
    if args.jobs is not None:
        cmd += ["--jobs", str(args.jobs)]
    if args.profile_cpu:
        cmd.append("--profile-cpu")
    if args.replay_check:
        cmd.append("--replay-check")

    for target in CANONICAL_RON_TARGETS:
        _, cli_flag, attr_name = RON_TARGETS[target]
        override_val = override_paths.get(target) or getattr(args, attr_name, None)
        if override_val:
            cmd += [cli_flag, str(Path(override_val).resolve())]
    if getattr(args, "locomotion_mode", None):
        cmd += ["--locomotion-mode", args.locomotion_mode]

    if args.sever_legs is not None:
        cmd += ["--sever-legs", args.sever_legs]
    if args.shove is not None:
        cmd += ["--shove", args.shove]
    if args.fault_tick is not None:
        cmd += ["--fault-tick", str(args.fault_tick)]
    if json_out is not None:
        cmd += ["--json-out", str(json_out)]
    if trace_out is not None:
        cmd += ["--trace-out", str(trace_out)]
    if snapshot_dir is not None:
        cmd += ["--snapshot-dir", str(snapshot_dir)]
    cmd.append("--quiet")
    return cmd


def build_batch_command(binary, args, batch_json, batch_out):
    cmd = [str(binary)]
    if args.walkers:
        cmd += ["--walkers", args.walkers]
    if args.surfaces:
        cmd += ["--surfaces", args.surfaces]
    elif args.preset:
        cmd += ["--preset", args.preset]
    if getattr(args, "scenario", "solo") and args.scenario != "solo":
        cmd += ["--scenario", args.scenario]
    if args.ticks is not None:
        cmd += ["--ticks", str(args.ticks)]
    if args.jobs is not None:
        cmd += ["--jobs", str(args.jobs)]
    if args.profile_cpu:
        cmd.append("--profile-cpu")
    if args.replay_check:
        cmd.append("--replay-check")
    if getattr(args, "walking_gate", None):
        cmd += ["--walking-gate", str(Path(args.walking_gate).resolve())]
    if getattr(args, "locomotion_mode", None):
        cmd += ["--locomotion-mode", args.locomotion_mode]
    if args.sever_legs is not None:
        cmd += ["--sever-legs", args.sever_legs]
    if args.shove is not None:
        cmd += ["--shove", args.shove]
    if args.fault_tick is not None:
        cmd += ["--fault-tick", str(args.fault_tick)]
    cmd += ["--batch", str(batch_json), "--batch-out", str(batch_out), "--quiet"]
    return cmd


def _overridden_stock_relpaths(args, sweep_specs=None, eval_spec=None):
    rels = set()
    for target in CANONICAL_RON_TARGETS:
        stock_rel, _, attr_name = RON_TARGETS[target]
        if getattr(args, attr_name, None):
            rels.add(stock_rel)
    if sweep_specs:
        specs_iter = [sweep_specs] if isinstance(sweep_specs, dict) else list(sweep_specs)
        for sp in specs_iter:
            rels.add(RON_TARGETS[sp["target"]][0])
    if eval_spec:
        rels.add(RON_TARGETS[eval_spec["target"]][0])
    return rels


def run_batch_or_sequential(binary, args, batch_points, sweeps_dir, env):
    """Execute all sweep/candidate points in one Rust --batch call, with sequential fallback."""
    batch_json = sweeps_dir / "batch.json"
    batch_out = sweeps_dir / "batch-results.json"
    batch_log = sweeps_dir / "batch.log"
    batch_out.unlink(missing_ok=True)

    payload_points = []
    for bp in batch_points:
        entry = {"id": str(bp["id"]), "label": str(bp["label"])}
        for target in CANONICAL_RON_TARGETS:
            _, _, batch_key = RON_TARGETS[target]
            val = bp["override_paths"].get(target) or getattr(args, batch_key, None)
            if target in LEGACY_BATCH_RON_TARGETS or val:
                entry[batch_key] = str(Path(val).resolve()) if val else None
        payload_points.append(entry)
    batch_json.write_text(json.dumps({"points": payload_points}, ensure_ascii=False, indent=2), encoding="utf-8")

    batch_cmd = build_batch_command(binary, args, batch_json=batch_json, batch_out=batch_out)
    code, batch_seconds, _ = fast.run(batch_cmd, batch_log, args.timeout, env)
    if code == 0 and batch_out.is_file():
        raw_batch = json.loads(batch_out.read_text(encoding="utf-8"))
        if not isinstance(raw_batch, dict) or raw_batch.get("schema_version") != 1:
            raise ValueError("Invalid batch-results.json schema_version")
        by_id = {str(item.get("id")): item.get("summary") for item in (raw_batch.get("points") or [])}
        summaries = {}
        per_sec = round(batch_seconds / max(1, len(batch_points)), 4)
        seconds_map = {}
        for bp in batch_points:
            pid = str(bp["id"])
            if pid not in by_id or by_id[pid] is None:
                raise RuntimeError(f"batch-results.json missing summary for point id={pid!r}")
            norm = normalize_summary(by_id[pid])
            bp["json_out"].write_text(json.dumps(norm, ensure_ascii=False, indent=2), encoding="utf-8")
            summaries[pid] = norm
            seconds_map[pid] = per_sec
        return summaries, seconds_map, True

    # Sequential fallback when binary does not produce batch-results.json
    summaries = {}
    seconds_map = {}
    for bp in batch_points:
        pid = str(bp["id"])
        cmd = build_sim_command(binary, args, json_out=bp["json_out"], override_paths=bp["override_paths"])
        rc, secs, _ = fast.run(cmd, bp["log_out"], args.timeout, env)
        if rc:
            raise RuntimeError(f"Sweep point {bp['label']!r} failed (rc={rc}); see {bp['log_out']}")
        norm = normalize_summary(json.loads(bp["json_out"].read_text(encoding="utf-8")))
        summaries[pid] = norm
        seconds_map[pid] = secs
    return summaries, seconds_map, False


def _rank_and_annotate_points(points, stall_tol=0):
    scored_order = sorted(
        range(len(points)),
        key=lambda idx: (
            bool(points[idx]["feasible"]),
            float(points[idx]["quality_score"]),
            float(points[idx]["mean_spd_pct"]),
            -idx,
        ),
        reverse=True,
    )
    for rank_idx, pt_idx in enumerate(scored_order, start=1):
        points[pt_idx]["rank"] = rank_idx
        points[pt_idx]["is_best"] = (rank_idx == 1)
    best_pt = points[scored_order[0]]
    ranked_ids = [points[i]["id"] for i in scored_order]
    return best_pt, ranked_ids


def _apply_write_best(best_pt, write_best_path):
    dest = Path(write_best_path)
    ron_paths = best_pt["ron_paths"]
    written = []
    if str(dest).lower().endswith(".ron"):
        if len(ron_paths) != 1:
            raise ValueError("--write-best must be a directory (not a single .ron file) for multi-target sweeps")
        src = Path(next(iter(ron_paths.values())))
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dest)
        written.append(str(dest.resolve()))
    else:
        dest.mkdir(parents=True, exist_ok=True)
        for target, src_str in sorted(ron_paths.items()):
            stock_filename = Path(RON_TARGETS[target][0]).name
            out_file = dest / stock_filename
            shutil.copyfile(src_str, out_file)
            written.append(str(out_file.resolve()))
    return written


def format_sweep_table(sweep_report):
    title = f"{sweep_report['target']}:{sweep_report['field']}"
    lines = [f"\nZero-Recompile Batch Sweep & Pareto Ranker: {title}"]
    header = (
        f"{'Rank':<10} {'Value/Label':<24} {'Reached':<8} {'Stall':>5} {'Esc':>3} {'Spd%':>6} "
        f"{'PelvDy':>7} {'Tilt°':>6} {'RWait':>5} {'SwKn°/s':>8} {'GateViol':>8} {'Herm°/s':>8} {'MotP99':>7} {'Score':>9}"
    )
    lines.append(header)
    lines.append("-" * len(header))
    ordered = sorted(sweep_report["points"], key=lambda p: int(p.get("rank", 9999)))
    for pt in ordered:
        t = pt["totals"]
        reach = f"{t['reached']}/{t['cases']}"
        rank_str = "★ BEST" if pt.get("is_best") else f"#{pt.get('rank', '-')}"
        label_str = str(pt.get("value") or pt.get("label") or pt.get("id"))
        lines.append(
            f"{rank_str:<10} {label_str:<24.24} {reach:<8} {t['total_stalls']:>5d} {t['total_recovery_escapes']:>3d} "
            f"{pt['mean_spd_pct']:>6.1f} {t['max_pelvis_dy_u']:>7.3f} {t['max_tilt_step_deg']:>6.2f} "
            f"{t['total_riser_wait_ticks']:>5d} {float(t.get('max_subtick_knee_rate_dps', 0.0)):>8.1f} "
            f"{int(t.get('total_gate_violations', 0)):>8d} {t['max_hermite_200fps_knee_dps']:>8.1f} "
            f"{t['max_motor_p99_us']:>7d} {pt['quality_score']:>9.2f}"
        )
    lines.append("-" * len(header))
    lines.append(
        f"Winner: ★ BEST [{sweep_report['best_point_id']}] {sweep_report['best_label']} "
        f"(score={sweep_report['best_score']:.2f}, feasible={sweep_report['best_feasible']})"
    )
    return "\n".join(lines)


def _resolve_base_ron_path(args, target):
    stock_rel, _, attr_name = RON_TARGETS[target]
    explicit_base = getattr(args, attr_name, None)
    return Path(explicit_base).resolve() if explicit_base else (fast.ROOT / stock_rel)


def _combined_ron_digest(ron_files_by_target):
    if len(ron_files_by_target) == 1:
        return fast.digest(next(iter(ron_files_by_target.values())))
    h = hashlib.sha256()
    for target in sorted(ron_files_by_target):
        h.update(target.encode("utf-8"))
        h.update(bytes.fromhex(fast.digest(ron_files_by_target[target])))
    return h.hexdigest()


def execute_sweep(args, sweep_specs, binary_info, env):
    if isinstance(sweep_specs, dict):
        sweep_specs = [sweep_specs]
    mutated_targets = list(dict.fromkeys(sp["target"] for sp in sweep_specs))
    base_paths = {t: _resolve_base_ron_path(args, t) for t in mutated_targets}
    base_texts = {t: p.read_text(encoding="utf-8") for t, p in base_paths.items()}

    sweeps_dir = args.out / "sweeps"
    sweeps_dir.mkdir(parents=True, exist_ok=True)
    is_1d = len(sweep_specs) == 1

    # Pre-validate & materialize Cartesian grid .ron files before running any simulation.
    combos = list(itertools.product(*(sp["values"] for sp in sweep_specs)))
    batch_points = []
    for idx, combo in enumerate(combos):
        pid = str(idx)
        texts_for_point = dict(base_texts)
        label_parts = []
        axis_values = {}
        for sp, val in zip(sweep_specs, combo):
            t_name = sp["target"]
            texts_for_point[t_name] = mutate_ron_text(texts_for_point[t_name], t_name, sp["field"], val)
            axis_key = f"{t_name}:{sp['field']}"
            label_parts.append(f"{axis_key}={val}")
            axis_values[axis_key] = val

        override_paths = {}
        if is_1d:
            sp0 = sweep_specs[0]
            safe_field = sp0["field"].replace(".", "_")
            safe_val = re.sub(r"[^A-Za-z0-9_.-]", "_", combo[0])
            stem = f"{sp0['target']}-{safe_field}-{safe_val}"
            ron_file = sweeps_dir / f"{stem}.ron"
            ron_file.write_text(texts_for_point[sp0["target"]], encoding="utf-8")
            override_paths[sp0["target"]] = ron_file
            json_out = sweeps_dir / f"{stem}.json"
            log_out = sweeps_dir / f"{stem}.log"
            compact_val = combo[0]
        else:
            stem = f"grid-{idx:03d}"
            for t_name in mutated_targets:
                ron_file = sweeps_dir / f"{stem}-{t_name}.ron"
                ron_file.write_text(texts_for_point[t_name], encoding="utf-8")
                override_paths[t_name] = ron_file
            json_out = sweeps_dir / f"{stem}.json"
            log_out = sweeps_dir / f"{stem}.log"
            compact_val = ",".join(f"{sp['field'].split('.')[-1]}={v}" for sp, v in zip(sweep_specs, combo))

        batch_points.append({
            "id": pid,
            "label": ", ".join(label_parts),
            "value": compact_val,
            "axis_values": axis_values,
            "override_paths": override_paths,
            "json_out": json_out,
            "log_out": log_out,
        })

    binary = binary_info["binary"]
    summaries, seconds_map, used_batch = run_batch_or_sequential(binary, args, batch_points, sweeps_dir, env)

    if fast.digest(binary) != binary_info["binary_sha256"]:
        raise ValueError("Executable changed during parameter sweep")

    points = []
    for bp in batch_points:
        pid = bp["id"]
        summary = summaries[pid]
        score_info = score_summary(summary, stall_tol=args.stall_tol)
        arr_vals = [int(r["arrival_tick"]) for r in summary["runs"] if r.get("arrival_tick") is not None]
        ron_paths_str = {t: str(p) for t, p in bp["override_paths"].items()}
        ron_shas = {t: fast.digest(p) for t, p in bp["override_paths"].items()}
        first_target = mutated_targets[0]
        points.append({
            "id": pid,
            "label": bp["label"],
            "value": bp["value"],
            "axis_values": bp["axis_values"],
            "ron_path": ron_paths_str[first_target],
            "ron_paths": ron_paths_str,
            "ron_sha256": _combined_ron_digest(bp["override_paths"]),
            "ron_sha256s": ron_shas,
            "json_path": str(bp["json_out"]),
            "simulation_seconds": seconds_map[pid],
            "mean_spd_pct": score_info["mean_spd_pct"],
            "mean_arrival_tick": round(sum(arr_vals) / len(arr_vals), 2) if arr_vals else None,
            "feasible": score_info["feasible"],
            "quality_score": score_info["quality_score"],
            "totals": summary["totals"],
            "runs": summary["runs"],
        })

    best_pt, ranked_ids = _rank_and_annotate_points(points, stall_tol=args.stall_tol)
    written_best = _apply_write_best(best_pt, args.write_best) if getattr(args, "write_best", None) else []

    sweep_report = {
        "schema_version": 1,
        "mode": "sweep",
        "batch_mode": used_batch,
        "target": sweep_specs[0]["target"] if len(mutated_targets) == 1 else "+".join(mutated_targets),
        "targets": mutated_targets,
        "field": sweep_specs[0]["field"] if is_1d else ", ".join(f"{sp['target']}:{sp['field']}" for sp in sweep_specs),
        "axes": [
            {
                "target": sp["target"],
                "field": sp["field"],
                "values": sp["values"],
                "base_ron": str(base_paths[sp["target"]]),
            }
            for sp in sweep_specs
        ],
        "base_ron": str(base_paths[mutated_targets[0]]),
        "values": sweep_specs[0]["values"] if is_1d else [bp["value"] for bp in batch_points],
        "binary": str(binary),
        "binary_sha256": binary_info["binary_sha256"],
        "rust_source_sha256": binary_info["rust_source_sha256"],
        "recompiled": binary_info["recompiled"],
        "best_point_id": best_pt["id"],
        "best_label": best_pt["label"],
        "best_score": best_pt["quality_score"],
        "best_feasible": best_pt["feasible"],
        "ranked_point_ids": ranked_ids,
        "written_best": written_best,
        "points": points,
    }
    sweep_json = args.out / "sweep.json"
    sweep_json.write_text(json.dumps(sweep_report, ensure_ascii=False, indent=2), encoding="utf-8")
    if not args.quiet:
        print(format_sweep_table(sweep_report), flush=True)
        print(f"Sweep report: {sweep_json}", flush=True)
    return 0, sweep_report


def execute_eval_candidates(args, eval_spec, binary_info, env):
    target = eval_spec["target"]
    cand_paths = eval_spec["paths"]
    sweeps_dir = args.out / "sweeps"
    sweeps_dir.mkdir(parents=True, exist_ok=True)

    batch_points = []
    for idx, cand_path in enumerate(cand_paths):
        pid = str(idx)
        safe_stem = re.sub(r"[^A-Za-z0-9_.-]", "_", cand_path.stem)
        stem = f"cand-{idx:03d}-{safe_stem}"
        batch_points.append({
            "id": pid,
            "label": f"{target}:{cand_path.name}",
            "value": cand_path.name,
            "override_paths": {target: cand_path},
            "json_out": sweeps_dir / f"{stem}.json",
            "log_out": sweeps_dir / f"{stem}.log",
        })

    binary = binary_info["binary"]
    summaries, seconds_map, used_batch = run_batch_or_sequential(binary, args, batch_points, sweeps_dir, env)

    if fast.digest(binary) != binary_info["binary_sha256"]:
        raise ValueError("Executable changed during candidate evaluation")

    points = []
    for bp, cand_path in zip(batch_points, cand_paths):
        pid = bp["id"]
        summary = summaries[pid]
        score_info = score_summary(summary, stall_tol=args.stall_tol)
        arr_vals = [int(r["arrival_tick"]) for r in summary["runs"] if r.get("arrival_tick") is not None]
        sha = fast.digest(cand_path)
        points.append({
            "id": pid,
            "label": bp["label"],
            "value": bp["value"],
            "ron_path": str(cand_path),
            "ron_paths": {target: str(cand_path)},
            "ron_sha256": sha,
            "ron_sha256s": {target: sha},
            "json_path": str(bp["json_out"]),
            "simulation_seconds": seconds_map[pid],
            "mean_spd_pct": score_info["mean_spd_pct"],
            "mean_arrival_tick": round(sum(arr_vals) / len(arr_vals), 2) if arr_vals else None,
            "feasible": score_info["feasible"],
            "quality_score": score_info["quality_score"],
            "totals": summary["totals"],
            "runs": summary["runs"],
        })

    best_pt, ranked_ids = _rank_and_annotate_points(points, stall_tol=args.stall_tol)
    written_best = _apply_write_best(best_pt, args.write_best) if getattr(args, "write_best", None) else []

    sweep_report = {
        "schema_version": 1,
        "mode": "eval-candidates",
        "batch_mode": used_batch,
        "target": target,
        "targets": [target],
        "field": "candidates",
        "candidates": [str(p) for p in cand_paths],
        "values": [p.name for p in cand_paths],
        "binary": str(binary),
        "binary_sha256": binary_info["binary_sha256"],
        "rust_source_sha256": binary_info["rust_source_sha256"],
        "recompiled": binary_info["recompiled"],
        "best_point_id": best_pt["id"],
        "best_label": best_pt["label"],
        "best_score": best_pt["quality_score"],
        "best_feasible": best_pt["feasible"],
        "ranked_point_ids": ranked_ids,
        "written_best": written_best,
        "points": points,
    }
    sweep_json = args.out / "sweep.json"
    sweep_json.write_text(json.dumps(sweep_report, ensure_ascii=False, indent=2), encoding="utf-8")
    if not args.quiet:
        print(format_sweep_table(sweep_report), flush=True)
        print(f"Candidate evaluation report: {sweep_json}", flush=True)
    return 0, sweep_report


def execute(args, sweep_specs=None, eval_spec=None):
    started = time.perf_counter()
    args.out.mkdir(parents=True, exist_ok=True)
    env = bounded_lab_environment(args.jobs)
    manifest = {
        "schema_version": 1,
        "success": False,
        "headless": True,
        "scenario": getattr(args, "scenario", "solo"),
        "runner_sha256": fast.digest(__file__),
    }
    exit_code = 1
    try:
        overridden_rons = _overridden_stock_relpaths(args, sweep_specs=sweep_specs, eval_spec=eval_spec)
        binary_info = resolve_walking_binary(args, args.out, env, overridden_stock_rons=overridden_rons)
        manifest.update(
            binary=str(binary_info["binary"]),
            binary_sha256=binary_info["binary_sha256"],
            rust_source_sha256=binary_info["rust_source_sha256"],
            build_seconds=binary_info["build_seconds"],
            recompiled=binary_info["recompiled"],
            provenance=binary_info["provenance"],
        )

        if args.list:
            code, _, output = fast.run([str(binary_info["binary"]), "--list"], args.out / "list.log", 30, env)
            if code:
                raise RuntimeError(f"walking_lab --list failed ({code})")
            print(output.strip(), flush=True)
            manifest["success"] = True
            return 0

        if sweep_specs:
            rc, sweep_report = execute_sweep(args, sweep_specs, binary_info, env)
            manifest.update(
                mode="sweep",
                sweep_json=str(args.out / "sweep.json"),
                points=len(sweep_report["points"]),
                best_point_id=sweep_report["best_point_id"],
                best_label=sweep_report["best_label"],
                best_score=sweep_report["best_score"],
                written_best=sweep_report["written_best"],
                success=True,
            )
            return rc

        if eval_spec is not None:
            rc, eval_report = execute_eval_candidates(args, eval_spec, binary_info, env)
            manifest.update(
                mode="eval-candidates",
                sweep_json=str(args.out / "sweep.json"),
                points=len(eval_report["points"]),
                best_point_id=eval_report["best_point_id"],
                best_label=eval_report["best_label"],
                best_score=eval_report["best_score"],
                written_best=eval_report["written_best"],
                success=True,
            )
            return rc

        run_dir = args.out / "runs" / uuid.uuid4().hex
        run_dir.mkdir(parents=True, exist_ok=True)
        json_out = args.json_out.resolve() if args.json_out else (args.out / "summary.json")
        json_out.parent.mkdir(parents=True, exist_ok=True)

        need_trace = bool(args.trace_out or args.html)
        trace_out = args.trace_out.resolve() if args.trace_out else ((run_dir / "trace.json") if need_trace else None)
        if trace_out:
            trace_out.parent.mkdir(parents=True, exist_ok=True)

        snap_dir = None
        if args.snapshot_dir:
            snap_dir = args.snapshot_dir.resolve()
        elif args.capture_previews:
            snap_dir = run_dir / "snapshots"
        if snap_dir:
            snap_dir.mkdir(parents=True, exist_ok=True)

        cmd = build_sim_command(
            binary_info["binary"], args,
            json_out=json_out, trace_out=trace_out, snapshot_dir=snap_dir,
        )
        code, sim_seconds, _ = fast.run(cmd, args.out / "simulation.log", args.timeout, env)
        manifest["simulation_seconds"] = sim_seconds
        if code:
            raise RuntimeError(f"walking_lab simulation failed ({code}); see simulation.log")
        if fast.digest(binary_info["binary"]) != binary_info["binary_sha256"]:
            raise ValueError("Executable changed during simulation")

        summary = normalize_summary(json.loads(json_out.read_text(encoding="utf-8")))
        findings = diagnose_summary(summary)
        manifest.update(
            mode="run",
            summary_json=str(json_out),
            totals=summary["totals"],
            diagnostics=findings,
        )

        if not args.quiet:
            print(format_summary_report(summary, findings), flush=True)

        if args.save_baseline:
            save_baseline(summary, args.save_baseline)
            manifest["saved_baseline"] = str(Path(args.save_baseline).resolve())

        diff = None
        if args.diff_baseline:
            baseline_data = json.loads(Path(args.diff_baseline).read_text(encoding="utf-8"))
            diff = diff_summaries(baseline_data, summary)
            diff_path = args.out / "diff.json"
            diff_path.write_text(json.dumps(diff, ensure_ascii=False, indent=2), encoding="utf-8")
            manifest["diff_json"] = str(diff_path)
            if not args.quiet:
                print(format_diff_table(diff), flush=True)

        preview_paths = []
        if args.capture_previews:
            preview_paths = capture_snapshot_previews(
                snap_dir, args.out, env, timeout=args.timeout, blast_binary=args.blast_binary, summary=summary,
            )
            manifest["previews"] = [str(p) for p in preview_paths]
            manifest["contact_sheet"] = str(args.out / "previews" / "contact-sheet.html")

        if args.html:
            trace_data = validate_trace(json.loads(trace_out.read_text(encoding="utf-8")))
            compare_trace_data = (
                validate_trace(json.loads(Path(args.compare_trace).read_text(encoding="utf-8")))
                if args.compare_trace else None
            )
            inspector = write_inspector_bundle(
                trace_data,
                args.html.resolve(),
                summary=summary,
                preview_paths=preview_paths,
                compare_trace=compare_trace_data,
            )
            manifest["inspector"] = inspector

        if args.gate:
            gate_ok, gate_failures = evaluate_gate(
                summary,
                diff=diff,
                stall_tol=args.stall_tol,
                pelvis_tol=args.pelvis_tol,
                tilt_tol=args.tilt_tol,
                ignore_twitch_gate=getattr(args, "ignore_twitch_gate", False),
            )
            manifest["gate_passed"] = gate_ok
            manifest["gate_failures"] = gate_failures
            if not gate_ok:
                for failure in gate_failures:
                    print(f"GATE FAILED: {failure}", file=sys.stderr)
                manifest["success"] = False
                exit_code = 2
                return exit_code

        manifest["success"] = True
        exit_code = 0
    except (OSError, ValueError, RuntimeError) as error:
        manifest["success"] = False
        manifest["error"] = str(error)
        print(f"ERROR: {error}", file=sys.stderr)
        exit_code = 1
    finally:
        manifest["total_seconds"] = time.perf_counter() - started
        (args.out / "manifest.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2), encoding="utf-8")
    return exit_code


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--list", action="store_true", help="List available walkers, surfaces, scenarios, and RON targets")
    parser.add_argument("--walkers", help="Comma-separated walker slugs or 'all'")
    parser.add_argument("--surfaces", help="Comma-separated surface slugs/names (overrides --preset)")
    parser.add_argument("--preset", choices=PRESETS, default="quick", help="Surface preset (default: quick)")
    parser.add_argument("--scenario", choices=SCENARIOS, default="solo", help="Traffic/order scenario (default: solo)")
    parser.add_argument("--ticks", type=int, help="Override simulation tick limit")
    parser.add_argument("--jobs", type=int, help="Parallel case worker threads (1..4)")
    parser.add_argument("--profile-cpu", action="store_true", help="Record per-phase CPU µs telemetry")
    parser.add_argument("--replay-check", action="store_true", help="Verify snapshot/restore determinism at tick 45")
    parser.add_argument("--walking-terrain", type=Path, help="Runtime override for data/walking-terrain.ron")
    parser.add_argument("--walking-ml", type=Path, help="Runtime override for data/walking-ml.ron")
    parser.add_argument("--locomotion-mode", choices=LOCOMOTION_MODES, help="Controller mode override: classical | hybrid | ml")
    parser.add_argument("--navigation", type=Path, help="Runtime override for data/range-navigation.ron")
    parser.add_argument("--sim", type=Path, help="Runtime override for data/sim.ron")
    parser.add_argument("--spider", type=Path, help="Runtime override for data/spider.ron")
    parser.add_argument("--walker-rig", type=Path, help="Runtime override for data/walker-rig.ron")
    parser.add_argument("--walking-gate", type=Path, help="Runtime override for data/walking-gate.ron")
    parser.add_argument("--sever-legs", help="Comma-separated leg indices to sever at --fault-tick")
    parser.add_argument("--shove", help="Horizontal impulse 'vx,vz' injected at --fault-tick")
    parser.add_argument("--fault-tick", type=int, help="Tick at which faults (--sever-legs/--shove) apply")
    parser.add_argument("--json-out", type=Path, help="Custom path for summary JSON")
    parser.add_argument("--trace-out", type=Path, help="Custom path for biomechanical trace JSON")
    parser.add_argument("--snapshot-dir", type=Path, help="Directory to emit .bin snapshots")
    parser.add_argument("--capture-previews", action="store_true", help="Render .bin snapshots via blast.exe to .preview.jpg + contact-sheet.html")
    parser.add_argument("--blast-binary", type=Path, help="Optional explicit blast executable for --capture-previews")
    parser.add_argument("--save-baseline", type=Path, help="Save normalized summary JSON as baseline")
    parser.add_argument("--diff-baseline", type=Path, help="Compare against baseline JSON and write diff.json")
    parser.add_argument("--gate", action="store_true", help="Exit with code 2 if any invariant, anti-twitch gate, or baseline metric regresses")
    parser.add_argument("--ignore-twitch-gate", action="store_true", help="Opt out of hard per-run gate_violations check during --gate (for archival diffs)")
    parser.add_argument("--stall-tol", type=int, default=0, help="Allowed stall tick increase for --gate/sweep ranker (default: 0)")
    parser.add_argument("--pelvis-tol", type=float, default=0.0, help="Allowed max_pelvis_dy_u increase for --gate")
    parser.add_argument("--tilt-tol", type=float, default=0.0, help="Allowed max_tilt_step_deg increase for --gate")
    parser.add_argument("--sweep", action="append", help="Zero-recompile RON sweep (repeatable for Cartesian grid): <target>:<field>=<v1,v2,...>")
    parser.add_argument("--eval-candidates", help="Batch-evaluate candidate RON files: <target>:<dir_or_comma_paths>")
    parser.add_argument("--write-best", type=Path, help="Copy winning .ron file(s) from --sweep / --eval-candidates")
    parser.add_argument("--html", type=Path, help="Output directory for standalone HTML + SVG biomechanical inspector")
    parser.add_argument("--from-trace", type=Path, help="Render HTML + SVG inspector offline from an existing trace JSON")
    parser.add_argument("--from-json", type=Path, help="Optional summary JSON companion for --from-trace")
    parser.add_argument("--compare-trace", type=Path, help="Optional baseline trace JSON for Ghost A/B overlay in --html")
    parser.add_argument("--publish-pairs", type=Path, help="Audit and publish A/B locomotion summary from a root directory of *-classical / *-hybrid manifest pairs")
    parser.add_argument("--out", type=Path, default=fast.ROOT / "out/walking-lab", help="Output workspace directory")
    parser.add_argument("--binary", type=Path, help="Explicit walking_lab executable")
    parser.add_argument("--no-build", action="store_true", help="Use cached walking_lab binary without running Cargo")
    parser.add_argument("--force-build", action="store_true", help="Force Cargo build check even if cache stamp matches")
    parser.add_argument("--timeout", type=int, default=300, help="Simulation timeout in seconds")
    parser.add_argument("--build-timeout", type=int, default=600, help="Cargo build timeout in seconds")
    parser.add_argument("--quiet", action="store_true", help="Suppress console tables")
    return parser


def main(argv=None):
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(errors="backslashreplace")
    parser = build_parser()
    args = parser.parse_args(argv)

    if args.timeout < 1 or args.build_timeout < 1:
        parser.error("Timeouts must be positive")
    if args.ticks is not None and args.ticks < 1:
        parser.error("--ticks must be >= 1")
    if args.jobs is not None and not (1 <= args.jobs <= 4):
        parser.error("--jobs must be between 1 and 4")
    if args.fault_tick is not None and args.fault_tick < 0:
        parser.error("--fault-tick must be >= 0")
    if args.stall_tol < 0 or args.pelvis_tol < 0 or args.tilt_tol < 0:
        parser.error("Gate tolerances must be non-negative")
    if args.binary and args.no_build:
        parser.error("Use either --binary or --no-build")
    if args.sweep and args.eval_candidates:
        parser.error("Use either --sweep or --eval-candidates")
    if args.write_best and not (args.sweep or args.eval_candidates):
        parser.error("--write-best requires --sweep or --eval-candidates")

    sweep_specs = None
    eval_spec = None
    try:
        args.walkers = validate_csv_tokens(args.walkers, VALID_WALKER_TOKENS, "--walkers")
        args.surfaces = validate_csv_tokens(args.surfaces, VALID_SURFACE_TOKENS, "--surfaces")
        args.sever_legs = validate_sever_legs(args.sever_legs)
        args.shove = validate_shove(args.shove)
        if args.compare_trace and not Path(args.compare_trace).is_file():
            raise ValueError(f"--compare-trace file does not exist: {args.compare_trace}")
        if args.sweep:
            sweep_specs = [parse_sweep_spec(raw) for raw in args.sweep]
            seen_axes = set()
            by_target = {}
            for sp in sweep_specs:
                axis_id = (sp["target"], sp["field"])
                if axis_id in seen_axes:
                    raise ValueError(f"Duplicate --sweep axis {sp['target']}:{sp['field']}")
                seen_axes.add(axis_id)
                by_target.setdefault(sp["target"], []).append(sp)
            if args.write_best and str(args.write_best).lower().endswith(".ron") and len(by_target) > 1:
                raise ValueError("--write-best must be a directory path (not a .ron file) for multi-target sweeps")
            # Validate field existence & scalar types against base RON before touching Cargo or validation_slot.
            for target, specs_for_target in by_target.items():
                base_ron = _resolve_base_ron_path(args, target)
                base_text = base_ron.read_text(encoding="utf-8")
                chained = base_text
                for sp in specs_for_target:
                    for v in sp["values"]:
                        mutate_ron_text(base_text, target, sp["field"], v)
                    chained = mutate_ron_text(chained, target, sp["field"], sp["values"][0])
        if args.eval_candidates:
            eval_spec = parse_eval_candidates_spec(args.eval_candidates)
    except (OSError, ValueError) as error:
        parser.error(str(error))

    args.out = args.out.resolve()

    # Pure offline paired-manifest audit & publication requires zero binaries and zero validation lock.
    if args.publish_pairs:
        try:
            report = publish_paired_directory(args.publish_pairs.resolve())
            args.out.mkdir(parents=True, exist_ok=True)
            (args.out / "paired-publication.json").write_text(
                json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8"
            )
            md = format_paired_publication_markdown(report)
            (args.out / "paired-publication.md").write_text(md, encoding="utf-8")
            if not args.quiet:
                print(md, flush=True)
            return 0
        except (OSError, ValueError) as error:
            print(f"ERROR: {error}", file=sys.stderr)
            return 1

    # Pure offline inspector rendering requires zero binaries and zero validation lock.
    if args.from_trace:
        try:
            trace_data = validate_trace(json.loads(args.from_trace.read_text(encoding="utf-8")))
            summary_data = json.loads(args.from_json.read_text(encoding="utf-8")) if args.from_json else None
            compare_data = (
                validate_trace(json.loads(args.compare_trace.read_text(encoding="utf-8")))
                if args.compare_trace else None
            )
            target_dir = (args.html or args.out).resolve()
            bundle = write_inspector_bundle(
                trace_data, target_dir, summary=summary_data, compare_trace=compare_data
            )
            if not args.quiet:
                print(json.dumps(bundle, ensure_ascii=False), flush=True)
            return 0
        except (OSError, ValueError) as error:
            print(f"ERROR: {error}", file=sys.stderr)
            return 1

    try:
        with fast.validation_slot():
            return execute(args, sweep_specs=sweep_specs, eval_spec=eval_spec)
    except (OSError, RuntimeError) as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
