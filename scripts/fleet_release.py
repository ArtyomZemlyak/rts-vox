"""Assemble the main Windows client, a playable roster and the offline GLB tool.

The package is made from a whitelist in a NEW directory so it cannot contain a
user's live games, developer caches, credentials, or files from a previous build.
"""

import argparse
import hashlib
import json
import math
import re
import shutil
import struct
import zipfile
from pathlib import Path

import assembly_capture
import fleet_import
import mesh_to_studio

ROOT = Path(__file__).resolve().parents[1]
FLEET = ROOT / "data/asset-studio/fleet"
DRIVES = ("Meridian", "Iris", "Fumarole")
CAMERAS = {
    "Tank": 1.03,
    "EidolonTank": 1.0,
    "LightningTank": 1.48,
    "Artillery": 1.04,
    "ArtilleryT2": 1.4,
    "Strider": 1.08,
    "Spider": 2.24,
    "Commander": 1.6,
    "Walker04": 1.75,
    "Crawler": 2.05,
    "SkobaDrone": 0.79,
    "PryahaT4": 2.25,
    "KupelT4": 1.98,
    "RazlomT3": 2.13,
    "Meridian": 1.29,
    "Iris": 1.48,
    "Fumarole": 1.52,
    "TurretT1": 0.94,
    "TurretT2": 1.18,
    "Base": 1.4,
    "NuclearSilo": 1.53,
    "ArtilleryTurretT2": 1.36,
    "ArtilleryTurretT3": 1.52,
    "GrebenStorage": 2.63,
    "KilFactoryT1": 3.2,
    "KilFactoryT2": 2.7,
    "KilFactoryT3": 2.38,
    "KilFactoryT4": 2.14,
    "PowerPlantT1": 1.56,
    "PowerPlantT2": 1.94,
    "PowerPlantT3": 1.82,
}
LARGE = {
    "Walker04",
    "Crawler",
    "GrebenStorage",
    "KilFactoryT1",
    "KilFactoryT2",
    "KilFactoryT3",
    "KilFactoryT4",
    "PowerPlantT2",
    "PowerPlantT3",
}


def layout(units, side=832, height=384, *, allies=None, active=False):
    """Fixed flat ground keeps comparisons independent of world seeds."""
    heights = ",".join(["80"] * (side // 32) ** 2)
    materials = ",".join(["10"] * (side // 32) ** 2)
    if allies is None:
        allies = len(units)
    if active and not 0 < allies < len(units):
        raise ValueError("A battle requires both sides")
    definitions = ",\n      ".join(
        f"(kind:{name}, at:({x},80,{z}), allied:{str(i < allies).lower()})"
        for i, (name, x, z, _) in enumerate(units)
    )
    yaws = ",".join(str(yaw) for *_, yaw in units)
    return f"""(
    size:({side},{height},{side}),ground_level:80,
    battle:true,endless_battle:true,idle_enemies:{str(not active).lower()},
    gun_point:true,gun:(128,80,170),target:(208,80,256),
    airburst_on_target:false,clear_min:(32,32),clear_max:(80,80),
    procedural_relief:false,authored_surface:true,forest_regions:Some([]),
    heightfield:Some((origin:(0,0),cell:32,size:({side // 32},{side // 32}),heights:[{heights}],materials:[{materials}])),
    units:[{definitions}],
    unit_yaws:[{yaws}],
    blocks:[],power_milli:[1000],unit_resistance:180,
)
"""


def line_battle():
    """Two equal formations. Open grass leaves a clear sight line for each pair."""
    units = []
    order = ("Meridian", "Iris", "Fumarole", "Iris", "Meridian", "Fumarole", "Iris", "Meridian")
    for team in (0, 1):
        for row in (0, 1):
            z = 544 + (1 if team else -1) * (89 + row * 122)
            for col in (3, 4, 2, 5, 1, 6, 0, 7):
                kind = order[(col + row * 2) % len(order)]
                units.append((kind, 117 + col * 122, z, 3 if team else 1))
    return layout(units, side=1088, allies=16, active=True)


def wreck_demo():
    """Close-up on the T1 template that used to change shape on destruction."""
    return layout(
        [("TurretT1", 256, 274, 1), ("Fumarole", 175, 368, 3), ("Meridian", 152, 241, 0)],
        side=576,
        height=352,
        allies=1,
        active=True,
    )


def scenes():
    yield (
        "Fleet",
        4.55,
        layout(
            [
                ("Fumarole", 384, 436, 2),
                ("Iris", 490, 520, 2),
                ("Meridian", 278, 352, 2),
                ("Tank", 321, 160, 2),
                ("Strider", 472, 277, 2),
                ("Spider", 623, 394, 2),
                ("TurretT1", 216, 467, 2),
                ("TurretT2", 324, 550, 2),
            ]
        ),
    )
    yield (
        "Battle",
        4.15,
        layout(
            [
                ("Fumarole", 336, 444, 2),
                ("Iris", 460, 548, 2),
                ("Meridian", 212, 340, 2),
                ("LightningTank", 200, 586, 0),
                ("Tank", 332, 706, 0),
                ("Tank", 112, 475, 0),
            ],
            allies=3,
            active=True,
        ),
    )
    yield (
        "Turrets",
        1.26,
        layout(
            [
                ("TurretT1", 212, 272, 0),
                ("TurretT2", 260, 292, 1),
                ("Tank", 219, 214, 0),
            ],
            side=512,
            height=320,
            allies=0,
        ),
    )
    yield (
        "New",
        2.49,
        layout(
            [
                ("Fumarole", 246, 250, 2),
                ("Iris", 335, 342, 2),
                ("Meridian", 156, 166, 2),
            ],
            side=512,
            height=320,
        ),
    )
    yield (
        "Mirror",
        4.15,
        layout(
            [
                ("Fumarole", 336, 444, 2),
                ("Iris", 460, 548, 2),
                ("Meridian", 212, 340, 2),
                ("Fumarole", 200, 586, 0),
                ("Iris", 332, 706, 0),
                ("Meridian", 112, 475, 0),
            ],
            allies=3,
            active=True,
        ),
    )
    for name, zoom in CAMERAS.items():
        side = 1088 if name in LARGE else 640
        yield (
            name,
            zoom,
            layout([(name, side // 2, side // 2, 2)], side, 768 if name == "Walker04" else 384),
        )


def write(path, data, encoding="utf-8"):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(data, encoding=encoding, newline="\r\n" if path.suffix == ".cmd" else "\n")


CASE_IDS = frozenset(assembly_capture.CASE_MAP)
FOUNDRY_CASE_IDS = frozenset(assembly_capture.FOUNDRY_CASE_MAP)
RECIPE_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}\.json$")
SHA256_HEX = re.compile(r"^[0-9a-f]{64}$")


def _sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def _safe_child(root, *parts, is_dir=False):
    cur = root
    for part in parts:
        if (
            not isinstance(part, str)
            or part in ("", ".", "..")
            or "\x00" in part
            or Path(part).name != part
        ):
            raise ValueError(f"invalid proof path: {'/'.join(map(str, parts))}")
        cur = cur / part
        if cur.is_symlink():
            raise ValueError(f"symlink proof path: {'/'.join(parts)}")
    target = cur.resolve()
    ok = target.is_dir() if is_dir else target.is_file()
    if not target.is_relative_to(root) or not ok:
        raise ValueError(f"invalid proof path: {'/'.join(parts)}")
    return target


def _resolve_abs_dir(raw, label):
    if not isinstance(raw, str):
        raise TypeError(f"{label} must be a path string: {raw!r}")
    path = Path(raw)
    if "\x00" in raw or not path.is_absolute() or ".." in path.parts:
        raise ValueError(f"unsafe {label}: {raw!r}")
    if path.is_symlink():
        raise ValueError(f"symlink {label}: {raw!r}")
    resolved = path.resolve()
    if not resolved.is_dir():
        raise ValueError(f"missing {label}: {raw!r}")
    return path, resolved


def _case_dir(raw, traces_root, variant, expected_dir=None):
    path, base = _resolve_abs_dir(raw, f"{variant} case path")
    if path.parent.is_symlink():
        raise ValueError(f"symlink parent in {variant} case path: {raw!r}")
    if not base.is_relative_to(traces_root) or base.parent != traces_root:
        raise ValueError(f"{variant} case path outside proof traces: {raw!r}")
    if not base.name.endswith(f"-{variant}"):
        raise ValueError(f"{variant} case path has wrong variant suffix: {raw!r}")
    if expected_dir is not None and (expected_dir.is_symlink() or base != expected_dir):
        raise ValueError(f"unexpected {variant} case path: {raw!r}")
    return base


def _case_snap(raw, name, traces_root, variant, expected_dir=None):
    if (
        not isinstance(name, str)
        or name in ("", ".", "..")
        or "\x00" in name
        or Path(name).name != name
    ):
        raise ValueError(f"unsafe snapshot name: {name!r}")
    base = _case_dir(raw, traces_root, variant, expected_dir)
    snap_path = base / name
    if snap_path.is_symlink():
        raise ValueError(f"symlink {name} in {raw}")
    snap = snap_path.resolve()
    if (
        snap.parent != base
        or not snap.is_relative_to(traces_root)
        or not snap.is_file()
        or snap.stat().st_size == 0
    ):
        raise ValueError(f"missing or empty {name} in {raw}")
    return snap


def _variant_hash(cid, variant, meta, expected_hash):
    if not isinstance(meta, dict):
        raise TypeError(f"manifest case {cid} missing '{variant}' variant metadata")
    if meta.get("trace_valid") is not True or meta.get("frames_valid") is not True:
        raise ValueError(f"stale or invalid receipt for {cid}/{variant}")
    game_hash = meta.get("game_exe_hash")
    if not isinstance(game_hash, str) or not SHA256_HEX.fullmatch(game_hash):
        raise ValueError(f"invalid game_exe_hash for {cid}/{variant}: {game_hash!r}")
    if expected_hash is not None and game_hash != expected_hash:
        raise ValueError(f"game_exe_hash mismatch for {cid}/{variant}")
    return game_hash


def _manifest_catalog(manifest):
    catalog = manifest.get("catalog", assembly_capture.DEFAULT_CATALOG)
    if not isinstance(catalog, str):
        raise TypeError(f"manifest catalog must be a string: {catalog!r}")
    if catalog not in assembly_capture.CATALOG_MAPS:
        raise ValueError(f"unknown manifest catalog: {catalog!r}")
    return catalog, assembly_capture.CATALOG_MAPS[catalog]


def _load_case(proof, traces_root, item, expected_hash, case_map=assembly_capture.CASE_MAP):
    if not isinstance(item, dict):
        raise TypeError(f"manifest case entry must be an object: {item!r}")
    cid, zoom = item.get("id"), item.get("zoom")
    if not isinstance(cid, str) or cid not in case_map:
        raise ValueError(f"invalid case id: {cid!r}")
    if (
        isinstance(zoom, bool)
        or not isinstance(zoom, (int, float))
        or not math.isfinite(zoom)
        or not 0.001 <= zoom <= 100
    ):
        raise ValueError(f"invalid zoom for {cid}: {zoom!r}")
    spec = case_map[cid]
    if "kind" in item and item["kind"] != spec.kind:
        raise ValueError(f"unexpected kind for {cid}: {item['kind']!r}")
    if "event" in item and item["event"] != spec.event:
        raise ValueError(f"unexpected event for {cid}: {item['event']!r}")
    if "power" in item and (isinstance(item["power"], bool) or item["power"] != spec.power):
        raise ValueError(f"unexpected power for {cid}: {item['power']!r}")
    if "steps" in item and (isinstance(item["steps"], bool) or item["steps"] != spec.steps):
        raise ValueError(f"unexpected steps for {cid}: {item['steps']!r}")
    variants = item.get("variants")
    if not isinstance(variants, dict):
        raise TypeError(f"manifest case {cid} missing 'variants' object")
    _safe_child(proof, "video", f"{cid}.mp4")
    # Multi-hit cases launch at their final event snapshot (e.g. start-3.bin, start-5.bin).
    snap = assembly_capture.final_event_snap(spec)
    snaps, hashes = {}, set()
    for variant in assembly_capture.VARIANTS:
        meta = variants.get(variant)
        hashes.add(_variant_hash(cid, variant, meta, expected_hash))
        expected_dir = traces_root / f"{spec.kind}-{spec.event}-{variant}"
        snaps[variant] = _case_snap(item.get(variant), snap, traces_root, variant, expected_dir)
        _case_dir(meta.get("trace_dir"), traces_root, variant, expected_dir)
        if f"{variant}_trace_dir" in item:
            _case_dir(item[f"{variant}_trace_dir"], traces_root, variant, expected_dir)
    z = f"{float(zoom):.4f}".rstrip("0").rstrip(".")
    return cid, z, snaps["legacy"], snaps["linked"], hashes


def _load_recipes(proof):
    recipes = []
    recipes_path = proof / "recipes"
    if not (recipes_path.exists() or recipes_path.is_symlink()):
        return recipes
    rdir = _safe_child(proof, "recipes", is_dir=True)
    for p in sorted(rdir.iterdir()):
        if p.suffix.lower() != ".json":
            continue
        if not RECIPE_NAME.fullmatch(p.name) or ".." in p.name:
            raise ValueError(f"unsafe recipe filename: {p.name}")
        recipes.append(_safe_child(rdir, p.name))
    return recipes


def load_assemblies(root, binary=None):
    proof = Path(root).resolve()
    if not proof.is_dir():
        raise ValueError("missing assemblies proof directory")
    expected_hash = None
    if binary is not None:
        binary_path = Path(binary)
        if not binary_path.is_file():
            raise ValueError(f"missing binary: {binary}")
        expected_hash = _sha256(binary_path)
    traces_root = _safe_child(proof, "traces", is_dir=True)
    manifest = json.loads(_safe_child(proof, "manifest.json").read_text(encoding="utf-8"))
    if not isinstance(manifest, dict):
        raise TypeError("manifest.json must be a JSON object")
    if "root" in manifest:
        _, manifest_root = _resolve_abs_dir(manifest["root"], "manifest root")
        if manifest_root != proof:
            raise ValueError(f"manifest root mismatch: {manifest['root']!r}")
    if "traces_root" in manifest:
        _, manifest_traces = _resolve_abs_dir(manifest["traces_root"], "manifest traces_root")
        if manifest_traces != traces_root:
            raise ValueError(f"manifest traces_root mismatch: {manifest['traces_root']!r}")
    catalog, case_map = _manifest_catalog(manifest)
    fleet_ron = None
    if catalog != assembly_capture.FOUNDRY_CATALOG:
        fleet_ron = ROOT / "data/asset-studio/assemblies/fleet.ron"
        if not fleet_ron.is_file():
            raise ValueError("missing assemblies fleet.ron")
    expected_ids = frozenset(case_map)
    raw_cases = manifest.get("cases")
    if not isinstance(raw_cases, list):
        raise TypeError("manifest.json must contain a 'cases' list")
    cases, seen, seen_hashes = [], set(), set()
    for item in raw_cases:
        cid, z, legacy_snap, linked_snap, case_hashes = _load_case(
            proof, traces_root, item, expected_hash, case_map
        )
        if cid in seen:
            raise ValueError(f"duplicate case id: {cid!r}")
        cases.append((cid, z, legacy_snap, linked_snap))
        seen.add(cid)
        seen_hashes.update(case_hashes)
    if seen != expected_ids:
        raise ValueError(f"manifest missing cases: {sorted(expected_ids - seen)}")
    if len(seen_hashes) != 1:
        raise ValueError(f"mixed game_exe_hash values in manifest: {sorted(seen_hashes)}")
    return {
        "catalog": catalog,
        "fleet_ron": fleet_ron,
        "parts_html": _safe_child(proof, "Parts.html"),
        "refit_html": _safe_child(proof, "Refit.html"),
        "reel": _safe_child(proof, "video", "reel.mp4"),
        "cases": cases,
        "recipes": _load_recipes(proof),
    }


FOUNDRY_FILES = ("model.glb", "body.json", "model.vxm", "stats.json")
FOUNDRY_SUBDIRS = {"SkobaDrone": ("compact", "cargo")}


def with_linked_parts(text, enabled=True):
    if not text.endswith("\n)\n"):
        raise ValueError("unexpected RON scene layout")
    flag = "true" if enabled else "false"
    return text[:-3] + f"\n    linked_parts:{flag},\n)\n"


def _glb_external_uris(glb_path):
    data = glb_path.read_bytes()
    if len(data) < 20 or data[:4] != b"glTF":
        return ()
    chunk_len, chunk_type = struct.unpack_from("<II", data, 12)
    if chunk_type != 0x4E4F534A or 20 + chunk_len > len(data):
        return ()
    header = json.loads(data[20 : 20 + chunk_len].decode("utf-8"))
    uris = []
    for section in ("images", "buffers"):
        for entry in header.get(section, ()):
            if isinstance(entry, dict):
                uri = entry.get("uri")
                if isinstance(uri, str) and uri and not uri.startswith("data:"):
                    uris.append(uri)
    return tuple(uris)


def _collect_foundry_dir(src_dir, dest_rel, required):
    items, seen = [], set()
    for fname in FOUNDRY_FILES:
        cand = src_dir / fname
        if fname not in required and not (cand.exists() or cand.is_symlink()):
            continue
        src = _safe_child(src_dir, fname)
        if src.stat().st_size == 0:
            raise ValueError(f"empty foundry asset: {src}")
        dest = dest_rel / fname
        items.append((src, dest))
        seen.add(dest)
    glb = src_dir / "model.glb"
    if glb.is_file():
        for uri in _glb_external_uris(glb):
            if uri.startswith("/") or "\\" in uri or ":" in uri:
                raise ValueError(f"unsafe GLB external uri: {uri!r}")
            parts = tuple(p for p in uri.split("/") if p != ".")
            if not parts:
                raise ValueError(f"unsafe GLB external uri: {uri!r}")
            src = _safe_child(src_dir, *parts)
            dest = dest_rel.joinpath(*parts)
            if dest not in seen:
                items.append((src, dest))
                seen.add(dest)
    return items


def _collect_foundry(foundry):
    raw = Path(foundry)
    if raw.is_symlink():
        raise ValueError(f"symlink foundry directory: {foundry}")
    root = raw.resolve()
    if not root.is_dir():
        raise ValueError(f"missing foundry directory: {foundry}")
    items = []
    base = Path("data/asset-studio/foundry")
    for kind in sorted(CAMERAS):
        kind_dir = _safe_child(root, kind, is_dir=True)
        items.extend(_collect_foundry_dir(kind_dir, base / kind, FOUNDRY_FILES))
        for sub in FOUNDRY_SUBDIRS.get(kind, ()):
            sub_dir = _safe_child(kind_dir, sub, is_dir=True)
            items.extend(_collect_foundry_dir(sub_dir, base / kind / sub, ("model.glb",)))
    return root, items


def _validate_proof_catalog(assemblies, foundry):
    proof_dir = Path(assemblies).resolve()
    manifest = json.loads(_safe_child(proof_dir, "manifest.json").read_text(encoding="utf-8"))
    catalog = manifest.get("catalog")
    if foundry is not None:
        if catalog != "foundry":
            raise ValueError(f"assemblies proof catalog {catalog!r} does not match --foundry")
    elif catalog == "foundry":
        raise ValueError("foundry assemblies proof requires --foundry")


def launcher(path, options, *, nested=False):
    fleet_import.write_launcher(path, options, int(nested))


def build(out, binary, grid=None, assemblies=None, foundry=None):
    foundry_root, foundry_files = _collect_foundry(foundry) if foundry is not None else (None, None)
    report = None
    if foundry_root is None:
        report = json.loads((FLEET / "series/report.json").read_bytes())
        if set(CAMERAS) != set(report).union(DRIVES):
            raise ValueError("Gallery is out of sync with the game catalogue")
    proof = load_assemblies(assemblies, binary) if assemblies is not None else None
    if proof is not None:
        _validate_proof_catalog(assemblies, foundry_root)
    out.mkdir(parents=True, exist_ok=False)

    def copy(src, dest=None):
        target = out / (dest or src.relative_to(ROOT))
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, target)

    copy(binary, "RTS-VOX.exe")
    if grid is not None:
        import fleet_gallery

        if foundry_root is not None:
            fleet_gallery.build(grid, out / "Gallery.html", foundry=foundry_root)
        else:
            fleet_gallery.build(grid, out / "Gallery.html")
    copy(ROOT / "docs/voxel-studio/glb.md", "GLB.txt")
    for path in sorted((ROOT / "data").glob("range-*.ron")):
        copy(path)
    if foundry_files is not None:
        for src, dest in foundry_files:
            copy(src, dest)
    else:
        for kind in DRIVES:
            original = ROOT / "data/asset-studio" / kind.lower()
            for name in ("model.vxp", "scene.ron"):
                copy(original / name)
            for name in ("model.glb", "model.vxp", "scene.ron", "binding.json"):
                copy(FLEET / kind.lower() / name)
        for name in report:
            copy(FLEET / "registered" / (name + ".glb"))
        copy(FLEET / "series/report.json")
    for script in (
        "mesh_to_studio.py",
        "studio_contact.py",
        "fleet_import.py",
        "assembly_bake.py",
        "assembly_catalog.py",
        "assembly_tracked.py",
        "assembly_legs.py",
        "assembly_exotic.py",
        "assembly_utilities.py",
        "assembly_power.py",
    ):
        copy(ROOT / "scripts" / script)
    # Compile a visual variant from an actual GLB outside the embedded
    # catalogue. A player can try the external path without installing Python.
    import fleet_sample

    example = out / "Examples" / "Aurora"
    example.mkdir(parents=True)
    source = example / "Aurora.glb"
    fleet_sample.build(source)
    if fleet_import.compile_model(source, example):
        raise ValueError("could not compile external Aurora example")
    fleet_import.import_launchers(example)
    launcher(
        out / "06-Aurora.cmd",
        "--studio Examples/Aurora --range Examples/Aurora/duel.ron "
        "--skip-menu --start-battle --view exposed --zoom 2.9",
    )
    linked = bool(proof or foundry_root)
    write(out / "scenes/Line32.ron", with_linked_parts(line_battle()) if linked else line_battle())
    launcher(
        out / "07-Line32.cmd",
        "--skip-menu --start-battle --range scenes/Line32.ron --view exposed --zoom 9.6",
    )
    write(out / "scenes/Wreck.ron", with_linked_parts(wreck_demo()) if linked else wreck_demo())
    launcher(
        out / "08-Wreck.cmd",
        "--skip-menu --start-battle --range scenes/Wreck.ron --view exposed --zoom 1.02",
    )
    if foundry_root is None:
        # The same GLB is registered twice in this scene. The sample on the
        # left has its own 100 mm pack. The one on the right is stock at 200 mm.
        pitch = out / "Examples" / "Pitch"
        mesh_to_studio.build_pack(
            FLEET / "meridian" / "model.glb", pitch, mm=100, stock_peers=[(283, 324, True, 2)]
        )
        fleet_import.write_launcher(
            out / "09-Pitch.cmd",
            "--studio Examples/Pitch --range Examples/Pitch/scene.ron --skip-menu --view exposed --zoom 2.38",
            0,
            grid=True,
        )
    launcher(out / "00-Main.cmd", "--main-menu")
    for i, (name, zoom, text) in enumerate(scenes(), 1):
        scene = f"scenes/{name}.ron"
        if linked and name == "Battle":
            legacy_text = with_linked_parts(text, False) if foundry_root is not None else text
            legacy_cmd = "09-Battle-Legacy.cmd" if foundry_root is not None else "10-Battle-Legacy.cmd"
            write(out / "scenes/Battle-Legacy.ron", legacy_text)
            launcher(
                out / legacy_cmd,
                f"--skip-menu --range scenes/Battle-Legacy.ron --view exposed --zoom {zoom} --start-battle",
            )
        write(out / scene, with_linked_parts(text) if linked else text)
        target = "Gallery/" + name if name in CAMERAS else f"{i:02}-{name}"
        options = f"--skip-menu --range {scene} --view exposed --zoom {zoom}"
        if name in ("Battle", "Mirror"):
            options += " --start-battle"
        launcher(out / (target + ".cmd"), options, nested=name in CAMERAS)
    if proof is not None:
        fleet_ron = None if foundry_root is not None else proof.get("fleet_ron")
        if fleet_ron is not None:
            fleet_ron = Path(fleet_ron)
            dest = (
                None
                if fleet_ron.is_relative_to(ROOT)
                else Path("data/asset-studio/assemblies") / fleet_ron.name
            )
            copy(fleet_ron, dest)
        recipes = (
            {
                p.name: p
                for p in sorted((ROOT / "data/asset-studio/assemblies").glob("*.json"))
                if p.is_file()
            }
            if foundry_root is None
            else {}
        )
        recipes.update({p.name: p for p in proof["recipes"]})
        for name, path in sorted(recipes.items()):
            copy(path, Path("data/asset-studio/assemblies") / name)
        copy(proof["parts_html"], "Parts.html")
        copy(proof["refit_html"], "Refit.html")
        copy(proof["reel"], "Explosions.mp4")
        for cid, z, legacy_bin, linked_bin in proof["cases"]:
            for variant, src in (("legacy", legacy_bin), ("linked", linked_bin)):
                rel = f"Parts/{cid}-{variant}.bin"
                copy(src, rel)
                launcher(out / f"Parts/{cid}-{variant}.cmd", f"--load {rel} --skip-menu --view exposed --zoom {z}", nested=True)

    write(
        out / "Import-GLB.cmd",
        r"""@echo off
setlocal DisableDelayedExpansion
set "model=%~f1"
cd /d "%~dp0" || exit /b 1
python scripts\fleet_import.py "%model%"
if errorlevel 1 (
  echo Failed to import. See instructions in README.txt.
  pause
  exit /b 1
)
""",
        "ascii",
    )
    if foundry_root is not None:
        foundry_note = (
            "Gallery.html      Осмотр каталога из 31 модели, графа узлов и разрезов в браузере с WebGL 2.\n"
        )
        readme = (
            FOUNDRY_README.replace("Gallery           ", foundry_note + "Gallery           ")
            if grid is not None
            else FOUNDRY_README
        )
        if proof is not None:
            readme = readme.replace("Своя модель\n", FOUNDRY_PROOF_DOC + "\nСвоя модель\n", 1)
    else:
        note = "Gallery.html  Вращение всех моделей и разрезы в браузере с WebGL 2.\n"
        readme = (
            README.replace("Gallery       ", note + "Gallery       ")
            if grid is not None
            else README
        )
        if proof is not None:
            readme = readme.replace(
                "ПЕРИМЕТР   /   3D\n\n", "ПЕРИМЕТР   /   3D\n\n" + ASSEMBLIES_DOC + "\n", 1
            )
    write(out / "README.txt", readme, "utf-8-sig")
    checks = [
        f"{_sha256(path)}  {path.relative_to(out).as_posix()}"
        for path in sorted(out.rglob("*"))
        if path.is_file()
    ]
    write(out / "SHA256SUMS.txt", "\n".join(checks) + "\n")
    print(f"{len(checks)} files, {len(CAMERAS)} models in {out}")


def archive(root):
    target = root.with_name(root.name + ".zip")
    with zipfile.ZipFile(target, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=5) as z:
        for path in sorted(root.rglob("*")):
            if path.is_file():
                z.write(path, path.relative_to(root.parent))
    print(target, target.stat().st_size)


README = """ПЕРИМЕТР   /   3D

Распакуйте папку целиком. Для игры достаточно Windows и видеокарты.
Все модели уже входят в игру.

00-Main       Главное меню, карты, схватки и лаборатория.
01-Fleet      Три новые машины рядом с техникой и турелями из каталога.
02-Battle     Шесть машин в бою. Вы управляете синей тройкой.
03-Turrets    Две турели и танк крупным планом.
04-New        Меридиан, Фумарола и Ирис.
05-Mirror     На обеих сторонах по три новых машины. Бой начнётся сразу.
06-Aurora     Дуэль машин из внешнего файла Examples/Aurora/Aurora.glb.
07-Line32     Бой 16 на 16. Одинаковый состав и расстояния до противника.
08-Wreck      Разрушение Т1 крупно. Через 17 секунд осмотрите остов с F3 и F4.
09-Pitch      Два одинаковых Меридиана. Слева сетка 10 см, справа 20 см.
              F4 убирает сетку, F3 показывает сами ячейки.
Gallery       Отдельный запуск любого из 31 образца.

В свободной сцене можно ставить новые машины через нижнюю панель.
F3 меняет 3D и физические ячейки. F4 показывает сетку. F10 открывает меню.
В схватках Меридиан заказывается на заводе «Киль» Т1, Ирис на Т2 и
Фумарола на Т3. Возможность заказа зависит от правил выбранной карты.

Своя модель
Для импорта потребуется Python 3.11 или новее в PATH.
Перетащите GLB на Import-GLB.cmd. Примеры в data/asset-studio/fleet,
в папках meridian, iris и fumarole. Результат сохранится в imports.
Модель должна соблюдать формат Studio. Правила описаны в GLB.txt.
В каждой новой папке импорта 01-Inspect.cmd открывает одну машину,
02-Group.cmd ставит восемь. Для боевой модели 03-Duel.cmd сразу запускает
бой двух копий за разные стороны. У каждой своё состояние повреждений.
Папка registered содержит 28 моделей, привязанных к игровым корпусам.
Эти GLB правят и пересобирают в проекте через stock_fleet.py.
"""

ASSEMBLIES_DOC = """Связанные сборки включены в официальных демонстрационных сценах этой поставки
флагом linked_parts:true. Прежние карты из data/range-*.ron, внешние примеры и
любые сцены без этого флага сохраняют старую схему разрушений. Для сравнения
через командную строку добавлен контрольный бой 10-Battle-Legacy.cmd со сценой
scenes/Battle-Legacy.ron без linked_parts:true.

Граф связей охватывает весь каталог из 31 типа. В него входят 28
зарегистрированных штатных корпусов и 3 прямые GLB-модели (Meridian, Fumarole,
Iris). В каждой сборке заданы опорные роли узлов. Заземлённые базы (шасси,
подиумы, полы цехов, опоры) и ходовые или шагающие рамки держат навесные части
(башни, стены, крыши, тележки, щиты и понтоны). Стыки между частями работают
через запечённые контактные площадки и шарнирные крепления рамок. Когда взрыв
разрушает крепёжные площадки или обрывает путь опоры, узел отделяется по стыку
цельным жёстким фрагментом и держит исходную форму.

Движок проверяет связность узлов и целостность креплений. Решателей упругого
изгиба и опрокидывания в модели нет. 3D-схема в отчётах строится напрямую по
запечённым данным из fleet.ron и JSON-рецептов, поэтому состав частей и стыков
полностью совпадает с игровыми файлами. Из 3D-схемы исключены материалы,
текстуры, боевые характеристики, анимация, динамика взрывов, упругий изгиб и
расчёт опрокидывания.

В корень поставки добавлены автономный отчёт Parts.html без внешних файлов,
страница Refit.html и ролик Explosions.mp4. В папке Parts лежат пары запусков
legacy и linked для сравнения в игре. Для завода factory серия из четырёх
последовательных попаданий требует снимка перед каждым ударом, поэтому
Parts/factory-legacy.cmd и Parts/factory-linked.cmd открывают завершающий
четвёртый удар из start-3.bin. Полную цепочку удобно смотреть в Parts.html и
Explosions.mp4. Таблица сборок лежит в data/asset-studio/assemblies/fleet.ron
вместе с JSON-рецептами для флага --assembly в scripts/fleet_import.py и всеми
модулями каталога в папке scripts.
"""


FOUNDRY_README = """ПЕРИМЕТР   /   3D   /   FOUNDRY

Распакуйте папку целиком. Для игры достаточно Windows и видеокарты.
Сборка рассчитана на клиент с --features foundry. Геометрия, меши и узлы всего
каталога из 31 модели Foundry встроены в исполняемый файл при компиляции и
работают сразу. Упакованные файлы в data/asset-studio/foundry добавлены для
осмотра и импорта.

00-Main           Главное меню, карты, схватки и свободная сцена.
01-Fleet          Восемь обновлённых машин и турелей на одной площадке.
02-Battle         Шесть машин в бою со связанными частями. Вы управляете синей тройкой.
03-Turrets        Две турели и танк крупным планом.
04-New            Меридиан, Фумарола и Ирис.
05-Mirror         По три машины на каждой стороне. Бой начнётся сразу.
06-Aurora         Дуэль машин из внешнего файла Examples/Aurora/Aurora.glb.
07-Line32         Бой 16 на 16 на ровной площадке.
08-Wreck          Разрушение Т1 крупно. Через 17 секунд осмотрите остов с F3 и F4.
09-Battle-Legacy  Тот же бой со сценой scenes/Battle-Legacy.ron и явным linked_parts:false.
Gallery           Отдельный запуск любой из 31 модели на собственной сцене.

По умолчанию игра показывает 3D-меш. Клавиша F3 переключает 3D-меш и физические
ячейки. Клавиша F4 показывает сетку ячеек. Клавиша F10 открывает меню.
В свободной сцене через нижнюю панель можно поставить каждую из 31 модели.
В схватках Меридиан заказывается на заводе «Киль» Т1, Ирис на Т2, Фумарола на Т3.
Доступность заказа зависит от правил выбранной карты.

Граф связей и разрушения
В сборке с --features foundry граф связанных частей включён по умолчанию для
всего каталога из 31 модели. Геометрия, узлы, контактные площадки и шарниры
встроены в клиент на этапе сборки. Файлы model.glb, body.json, model.vxm и
stats.json в data/asset-studio/foundry упакованы в архив для осмотра и импорта.
При разрушении креплений или пути опоры часть отделяется цельным фрагментом.
В любой сцене .ron режим задаётся флагом linked_parts:true или
linked_parts:false. Для сравнения в поставке есть scenes/Battle-Legacy.ron с
linked_parts:false и запуск 09-Battle-Legacy.cmd. Клиент с --features foundry
полноценно работает и без пакета отчётов.

Своя модель
Для импорта нужен Python 3.11 или новее в PATH.
Перетащите GLB на Import-GLB.cmd. Готовый внешний пример лежит в
Examples/Aurora/Aurora.glb. Правила формата описаны в GLB.txt. Результат
импорта сохраняется в imports с запусками 01-Inspect.cmd, 02-Group.cmd и
03-Duel.cmd. Внешние скрипты в папке scripts по-прежнему работают с
классическим набором моделей.
"""

FOUNDRY_PROOF_DOC = """Отчёты и управление графом
В корень поставки добавлены автономные страницы Parts.html, Refit.html и ролик
Explosions.mp4. В папке Parts лежат парные запуски legacy и linked для проверки
разрушений прямо в игре. Для многоударных сцен запуск открывает завершающий
удар. Для завода factory это шестой удар из start-5.bin, для добытчика Crawler
(mill) это третий удар из start-2.bin, для сцен wheels, hinge и spider это
второй удар из start-1.bin. Всю серию удобно смотреть в Parts.html и
Explosions.mp4.

В Parts.html показан 3D-граф узлов и креплений. Схему можно вращать мышью,
приближать, переключать слои графа и листать кадры сравнения legacy и linked.
В Refit.html сделан слайдер сравнения исходных моделей и 31 новой модели
каталога Foundry.
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument(
        "--grid", type=Path, help="studio-volume --fleet directory for Gallery.html"
    )
    parser.add_argument(
        "--assemblies",
        type=Path,
        metavar="ABS_DIRECTORY",
        help="Validated proof directory with manifest.json, HTML reports, and video",
    )
    parser.add_argument(
        "--foundry",
        type=Path,
        metavar="DIRECTORY",
        help="Foundry assets directory (e.g. data/asset-studio/foundry) for --features foundry builds",
    )
    parser.add_argument(
        "--out", type=Path, required=True, help="New directory for the portable game"
    )
    parser.add_argument("--zip", action="store_true", help="Also write a ZIP beside the directory")
    args = parser.parse_args()
    if not args.binary.is_file():
        parser.error("build the release blast executable first")
    if args.assemblies is not None and not args.assemblies.is_dir():
        parser.error("assemblies directory does not exist")
    if args.foundry is not None and not args.foundry.is_dir():
        parser.error("foundry directory does not exist")
    if args.out.exists() or (args.zip and args.out.with_name(args.out.name + ".zip").exists()):
        parser.error("choose a new destination")
    build(args.out, args.binary, args.grid, args.assemblies, args.foundry)
    if args.zip:
        archive(args.out)


if __name__ == "__main__":
    main()
