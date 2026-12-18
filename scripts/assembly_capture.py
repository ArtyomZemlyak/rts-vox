#!/usr/bin/env python3
"""Generate assembly replay manifest, traces, and native offline frames."""
from __future__ import annotations

import argparse
import csv
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
TICK_RATE = 20
WINDOW = (1440, 1000)
VIEW_MODE = "exposed"
VARIANTS = ("legacy", "linked")
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
SAFE_ID_RE = re.compile(r"^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$")
SAFE_KIND_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
SAFE_SEG_RE = re.compile(r"^[A-Za-z0-9._+~@-]+$")
SAFE_EVENT_PART_RE = re.compile(
    r"^(?:core|at-\d+-\d+-\d+|[A-Za-z0-9._-]+(?:\+[A-Za-z0-9._-]+)?(?:@\d+)?)$"
)
LOG_ERROR_RE = re.compile(r"Validation Error|ERROR |panicked|shader failed")
SUBPROCESS_TIMEOUT_S = 600
GAME_ENV = {
    "RTS_VOX_SURFACE": "off",
    "RTS_VOX_GEOMETRY": "off",
    "RTS_VOX_MODEL_ATLAS": "on",
    "RTS_VOX_GRID": "0",
    "RTS_VOX_MODEL": "mesh",
}
UI_DEFAULTS = {
    "legacy_label": "Без узлов",
    "linked_label": "Связанные узлы",
    "replay_hint": "Физический повтор 20 тиков/с",
    "controls": {
        "play": "Старт",
        "pause": "Пауза",
        "step_prev": "Тик назад",
        "step_next": "Тик вперёд",
        "reset": "Сначала",
    },
}


@dataclass(frozen=True)
class Case:
    id: str
    kind: str
    event: str
    power: int
    steps: int
    mode: str
    zoom: float
    title: str
    sub: str


CASES: tuple[Case, ...] = (
    Case("tank", "Tank", "core", 8400, 90, "both", 1.58,
         "Броня и гусеницы Т1", "Взрыв в центре срывает броню и гусеницы по швам сборки"),
    Case("tracks", "Fumarole", "fore.L.bogie+fore", 4000, 80, "both", 1.6,
         "Передняя тележка", "Удар по стыку передней тележки срывает ходовую секцию целиком"),
    Case("wheels", "Meridian", "aft.L.rim", 420, 75, "both", 1.50,
         "Колесо «Меридиана»", "Заряд на заднем ободе отделяет колесо от оси «Меридиана»"),
    Case("knee", "Iris", "aft.L.lower", 2100, 94, "both", 1.59,
         "Колено «Ириса»", "Заряд в нижней секции ноги ломает опору «Ириса» по шву колена"),
    Case("hinge", "Fumarole", "core", 9800, 84, "both", 1.96,
         "Две секции «Фумаролы»", "Взрыв в ядре «Фумаролы» разделяет раму на две секции по шарниру"),
    Case("turret", "TurretT1", "core", 2900, 80, "both", 1.15,
         "Башня турели Т1", "Подрыв ядра срывает башню турели с опоры и разносит бронещитки"),
    Case("factory", "KilFactoryT1",
         "at-354-147-306~at-250-147-306~at-250-147-210~at-354-147-210", 82000, 120, "both", 3.6,
         "Перекрытие завода", "Четыре заряда сбивают опоры и обрушивают перекрытие на завал"),
)
CASE_MAP = {c.id: c for c in CASES}

FOUNDRY_CASES: tuple[Case, ...] = (
    Case("tank", "Tank", "chassis+turret", 1600, 72, "both", 1.30,
         "Башня и корпус Т1", "Заряд на стыке башни и корпуса Т1"),
    Case("tracks", "Fumarole", "chassis+fore_L_pod", 46000, 80, "both", 1.75,
         "Передний блок гусениц", "Удар в шов между корпусом и передним левым блоком «Фумаролы»"),
    Case("wheels", "Meridian", "rear_port_wheel~rear_port_wheel", 185, 67, "both", 1.45,
         "Колесо «Меридиана»", "Два заряда по заднему левому колесу «Меридиана»"),
    Case("knee", "Iris", "shin_front_left", 2450, 76, "both", 1.85,
         "Колено «Ириса»", "Удар в переднюю левую голень шагохода «Ирис»"),
    Case("hinge", "Fumarole", "trailer~trailer", 8200, 84, "both", 1.85,
         "Прицеп «Фумаролы»", "Два заряда по заднему прицепу «Фумаролы»"),
    Case("turret", "TurretT1", "core", 1520, 66, "both", 1.05,
         "Ядро турели Т1", "Заряд в центральном ядре турели Т1"),
    Case("spider", "Spider", "shin_2~shin_2", 24500, 85, "both", 2.85,
         "Лапа паука", "Два заряда по второй голени паука"),
    Case("arm", "Commander", "gun_lower", 19200, 81, "both", 1.8,
         "Орудие командира", "Удар в нижний узел орудийной руки командира"),
    Case("mill", "Crawler",
         "cutting_drive+milling_head~collector_arm+milling_head@2~collector_arm+milling_head@9",
         3200, 88, "both", 2.1,
         "Фреза добытчика", "Три заряда по стыкам привода, рычага и фрезы добытчика"),
    Case("factory", "KilFactoryT1",
         "port+crown@8~port+crown@11~port+crown@14~starboard+crown@11~starboard+crown@14~starboard+crown@16",
         48000, 125, "both", 4.65,
         "Кровля завода", "Шесть зарядов по стыкам бортов и верхнего пояса завода"),
    Case("blast", "Tank", "core", 4300, 78, "both", 1.48,
         "Ядро танка Т1", "Мощный заряд в ядре корпуса танка Т1"),
)
FOUNDRY_CASE_MAP = {c.id: c for c in FOUNDRY_CASES}

DEFAULT_CATALOG = "classic"
FOUNDRY_CATALOG = "foundry"
CATALOGS: dict[str, tuple[Case, ...]] = {
    DEFAULT_CATALOG: CASES,
    FOUNDRY_CATALOG: FOUNDRY_CASES,
}
CATALOG_MAPS: dict[str, dict[str, Case]] = {
    DEFAULT_CATALOG: CASE_MAP,
    FOUNDRY_CATALOG: FOUNDRY_CASE_MAP,
}


def get_catalog(name: str = DEFAULT_CATALOG) -> tuple[tuple[Case, ...], dict[str, Case]]:
    if name not in CATALOGS:
        raise ValueError(f"Unknown assembly catalog: {name!r}")
    return CATALOGS[name], CATALOG_MAPS[name]


def final_event_snap(case: Case) -> str:
    hits = case.event.count("~")
    return f"start-{hits}.bin" if hits else "start.bin"


def is_safe_event(event: str) -> bool:
    if not event or ".." in event or not SAFE_SEG_RE.fullmatch(event):
        return False
    return all(
        part not in (".", "..") and bool(SAFE_EVENT_PART_RE.fullmatch(part))
        for part in event.split("~")
    )


def verify_catalog(cases: tuple[Case, ...] | None = None) -> None:
    groups = (cases,) if cases is not None else tuple(CATALOGS.values())
    for group in groups:
        if len({c.id for c in group}) != len(group):
            raise RuntimeError("Duplicate case id in catalog")
        for c in group:
            assert len(c.title) <= 24, f"Title too long: {c.id}"
            assert len(c.sub) <= 65, f"Subtitle too long: {c.id}"
            assert ":" not in c.title and ";" not in c.title and ":" not in c.sub and ";" not in c.sub
            assert SAFE_ID_RE.fullmatch(c.id), f"Unsafe case id: {c.id}"
            assert SAFE_KIND_RE.fullmatch(c.kind) and ".." not in c.kind, f"Unsafe case kind: {c.kind}"
            assert is_safe_event(c.event), f"Unsafe catalog event: {c.event}"


def check_root(raw: str) -> Path:
    p = Path(raw)
    if not p.is_absolute():
        raise SystemExit(f"--root must be an absolute path: {raw}")
    root = p.resolve()
    if any(ch.isspace() for ch in str(root)):
        raise SystemExit(f"--root must not contain spaces: {root}")
    root.mkdir(parents=True, exist_ok=True)
    return root


def safe_child(base: Path, *parts: str) -> Path:
    for part in parts:
        if part in ("", ".", "..") or ".." in part or not SAFE_SEG_RE.fullmatch(part):
            raise ValueError(f"Unsafe path segment: {part!r}")
    base_resolved = base.resolve()
    target = base_resolved.joinpath(*parts).resolve()
    if not target.is_relative_to(base_resolved):
        raise ValueError(f"Path escapes base {base_resolved}: {target}")
    return target


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        while chunk := fh.read(65536):
            h.update(chunk)
    return h.hexdigest()


def sha256_json(obj: Any) -> str:
    raw = json.dumps(obj, sort_keys=True, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(raw).hexdigest()


def case_data_hash(case: Case) -> str:
    base = REPO_ROOT / "data" / "asset-studio" / "fleet"
    paths = (base / "series" / f"{case.kind}.vxf", base / case.kind.lower() / "model.vxp")
    files = {p.relative_to(REPO_ROOT).as_posix(): sha256_file(p) for p in paths if p.is_file()}
    return sha256_json({"kind": case.kind, "files": files})


def read_json(path: Path) -> dict[str, Any]:
    return json.loads(path.read_text(encoding="utf-8-sig"))


def write_json(path: Path, data: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}.tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    os.replace(tmp, path)


def validate_png(path: Path) -> None:
    if not path.is_file() or path.stat().st_size < 64:
        raise RuntimeError(f"Missing or empty PNG: {path}")
    with path.open("rb") as fh:
        if fh.read(len(PNG_MAGIC)) != PNG_MAGIC:
            raise RuntimeError(f"Invalid PNG signature: {path}")


def link_or_copy(src: Path, dst: Path) -> None:
    tmp = dst.with_name(f".{dst.name}.{os.getpid()}.tmp")
    if tmp.exists():
        tmp.unlink()
    try:
        os.link(src, tmp)
    except OSError:
        shutil.copy2(src, tmp)
    os.replace(tmp, dst)


def run_hidden(
    cmd: list[str], cwd: Path, env: dict[str, str], log_dir: Path, tag: str,
    timeout: int = SUBPROCESS_TIMEOUT_S,
) -> Path:
    log_dir.mkdir(parents=True, exist_ok=True)
    extra: dict[str, Any] = {}
    if os.name == "nt":
        si = subprocess.STARTUPINFO()
        si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        si.wShowWindow = subprocess.SW_HIDE
        extra = {"creationflags": subprocess.CREATE_NO_WINDOW, "startupinfo": si}
    with tempfile.NamedTemporaryFile(
        mode="w+b", prefix=f"{tag}-", suffix=".log", dir=log_dir, delete=False
    ) as fh:
        log_path = Path(fh.name)
        try:
            proc = subprocess.run(
                cmd, cwd=cwd, env=env, stdout=fh, stderr=subprocess.STDOUT,
                check=False, timeout=timeout, **extra,
            )
        except subprocess.TimeoutExpired as exc:
            raise RuntimeError(f"Subprocess timed out after {timeout}s (log={log_path}): {cmd[0]}") from exc
        fh.flush()
        fh.seek(0)
        text = fh.read().decode("utf-8", errors="replace")
    bad = [line.strip() for line in text.splitlines() if LOG_ERROR_RE.search(line)]
    if proc.returncode != 0 or bad:
        detail = bad[0] if bad else (text.splitlines()[-1].strip() if text.splitlines() else "no output")
        raise RuntimeError(f"Subprocess failed (rc={proc.returncode}, log={log_path}): {detail}")
    return log_path


def trace_dir_for(case: Case, variant: str, root: Path) -> Path:
    return safe_child(root, "traces", f"{case.kind}-{case.event}-{variant}")


def parse_events(
    path: Path, expected_count: int, power: int, steps: int,
) -> list[tuple[int, int, int, int, int]]:
    if not path.is_file():
        raise RuntimeError(f"Missing events file: {path}")
    events: list[tuple[int, int, int, int, int]] = []
    with path.open("r", encoding="utf-8", newline="") as fh:
        for lineno, row in enumerate(csv.reader(fh), 1):
            if not row:
                continue
            if len(row) != 5:
                raise RuntimeError(f"Malformed events row {lineno} in {path}")
            tick, x, y, z, row_power = (int(v.strip()) for v in row)
            if row_power != power or tick < 0 or tick >= steps or (events and tick <= events[-1][0]):
                raise RuntimeError(f"Invalid event in {path} line {lineno}: tick={tick}, power={row_power}")
            events.append((tick, x, y, z, row_power))
    if len(events) != expected_count or not events or events[0][0] != 0:
        ticks = [ev[0] for ev in events]
        raise RuntimeError(f"Unexpected events in {path}: {ticks} (expected {expected_count} from tick 0)")
    return events


def validate_trace(case: Case, variant: str, root: Path) -> dict[str, Any]:
    tdir = trace_dir_for(case, variant, root)
    events_path = safe_child(tdir, "events.csv")
    events = parse_events(events_path, case.event.count("~") + 1, case.power, case.steps)
    ticks = [ev[0] for ev in events]
    steps_path = safe_child(tdir, "steps.csv")
    if not steps_path.is_file():
        raise RuntimeError(f"Missing steps file: {steps_path}")
    with steps_path.open("r", encoding="utf-8", newline="") as fh:
        reader = csv.reader(fh)
        header = next(reader, None)
        if not header or header[0] != "step":
            raise RuntimeError(f"Invalid steps.csv header: {steps_path}")
        seen = [int(row[0]) for row in reader if row]
    if seen != list(range(case.steps + 1)):
        raise RuntimeError(f"Incomplete steps.csv in {tdir}: {len(seen)} rows for 0..{case.steps}")
    req = ["before.bin", "start.bin", "scene.ron", "events.csv", "steps.csv", "cells.csv", "frames.csv"]
    req.extend(f"start-{idx}.bin" for idx in range(1, len(ticks)))
    file_hashes: dict[str, str] = {}
    for name in req:
        fp = safe_child(tdir, name)
        if not fp.is_file() or fp.stat().st_size == 0:
            raise RuntimeError(f"Missing or empty trace artifact: {fp}")
        file_hashes[name] = sha256_file(fp)
    trace_hash = sha256_json({
        "case": case.id, "kind": case.kind, "event": case.event,
        "power": case.power, "steps": case.steps, "variant": variant,
        "event_ticks": ticks, "files": file_hashes,
    })
    return {
        "trace_dir": tdir,
        "event_ticks": ticks,
        "events": events,
        "events_csv": events_path.read_text(encoding="utf-8"),
        "trace_hash": trace_hash,
    }


def validate_case_traces(case: Case, root: Path) -> dict[str, dict[str, Any]]:
    pair = {v: validate_trace(case, v, root) for v in VARIANTS}
    if (
        pair["legacy"]["events"] != pair["linked"]["events"]
        or pair["legacy"]["events_csv"] != pair["linked"]["events_csv"]
    ):
        raise RuntimeError(
            f"Events mismatch for {case.id}: "
            f"legacy={pair['legacy']['events']} linked={pair['linked']['events']}"
        )
    return pair


def run_sim_case(
    case: Case, root: Path, sim_exe: Path, sim_hash: str, data_hash: str, resume: bool,
) -> dict[str, dict[str, Any]]:
    receipt_path = safe_child(root, "staging", case.id, "trace.receipt.json")
    sim_input_hash = sha256_json({
        "sim_exe_hash": sim_hash, "data_hash": data_hash, "case": case.id,
        "kind": case.kind, "event": case.event, "power": case.power,
        "steps": case.steps, "mode": case.mode,
    })
    if resume and receipt_path.is_file():
        try:
            prev = read_json(receipt_path)
        except (OSError, ValueError):
            prev = None
        if (
            isinstance(prev, dict)
            and prev.get("sim_exe_hash") == sim_hash
            and prev.get("data_hash") == data_hash
            and prev.get("sim_input_hash") == sim_input_hash
        ):
            try:
                pair = validate_case_traces(case, root)
                if all(prev.get("trace_hashes", {}).get(v) == pair[v]["trace_hash"] for v in VARIANTS):
                    print(f"[resume] traces {case.id} verified")
                    return pair
            except RuntimeError:
                pass
    traces_dir = safe_child(root, "traces")
    traces_dir.mkdir(parents=True, exist_ok=True)
    cmd = [str(sim_exe), str(traces_dir), case.kind, case.event, str(case.power), str(case.steps), case.mode]
    run_hidden(cmd, REPO_ROOT, os.environ.copy(), safe_child(root, "logs"), f"sim-{case.id}")
    pair = validate_case_traces(case, root)
    write_json(receipt_path, {
        "case": case.id, "sim_exe_hash": sim_hash, "data_hash": data_hash,
        "sim_input_hash": sim_input_hash, "event_ticks": pair["linked"]["event_ticks"],
        "trace_hashes": {v: pair[v]["trace_hash"] for v in VARIANTS},
    })
    print(f"[ok] traces {case.id} ticks={pair['linked']['event_ticks']}")
    return pair


def game_cmd(game_exe: Path, snap: Path, zoom: float, out_dir: Path, frames: int, paused: bool) -> list[str]:
    cmd = [
        str(game_exe), "--load", str(snap), "--view", VIEW_MODE, "--zoom", f"{zoom:g}",
        "--skip-menu", "--compute-workers", "2", "--physics-workers", "2", "--nav-workers", "2",
        "--fps-limit", "200", "--window", f"{WINDOW[0]},{WINDOW[1]}", "--profile-background",
        "--capture", str(out_dir), "--frames", str(frames),
    ]
    if paused:
        cmd.append("--paused")
    return cmd


def collect_pngs(capture_dir: Path, start: int, count: int) -> list[Path]:
    if count <= 0 or start < 0:
        raise ValueError(f"Invalid PNG sequence spec: start={start}, count={count}")
    expected_names = [f"{i:04d}.png" for i in range(start, start + count)]
    actual_names = sorted(
        p.name for p in capture_dir.iterdir() if p.is_file() and p.suffix.lower() == ".png"
    )
    if actual_names != expected_names:
        sample = actual_names[:5] if len(actual_names) <= 6 else actual_names[:3] + ["..."] + actual_names[-2:]
        raise RuntimeError(
            f"Expected exact PNGs {expected_names[0]}..{expected_names[-1]} ({count}) in {capture_dir}, "
            f"got {len(actual_names)}: {sample}"
        )
    pngs = [capture_dir / name for name in expected_names]
    for p in pngs:
        validate_png(p)
    return pngs


def validate_frames(frames_dir: Path, total: int) -> bool:
    if not frames_dir.is_dir():
        return False
    expected = {f"{i:04d}.png" for i in range(total)}
    actual = {p.name for p in frames_dir.iterdir() if p.is_file() and p.suffix.lower() == ".png"}
    if actual != expected:
        return False
    try:
        for i in range(total):
            validate_png(frames_dir / f"{i:04d}.png")
    except RuntimeError:
        return False
    return True


def capture_variant(
    case: Case, variant: str, trace: dict[str, Any], root: Path,
    game_exe: Path, game_hash: str, data_hash: str, resume: bool,
) -> dict[str, Any]:
    total = case.steps + 1
    fdir = safe_child(root, "frames", case.id, variant)
    sdir = safe_child(root, "staging", case.id, variant)
    ldir = safe_child(root, "logs")
    fdir.mkdir(parents=True, exist_ok=True)
    sdir.mkdir(parents=True, exist_ok=True)
    ticks: list[int] = trace["event_ticks"]
    cap_hash = sha256_json({
        "capture_schema": 2,
        "trace_hash": trace["trace_hash"], "game_exe_hash": game_hash, "data_hash": data_hash,
        "zoom": case.zoom, "window": list(WINDOW), "view": VIEW_MODE,
        "env": GAME_ENV, "steps": case.steps, "event_ticks": ticks,
    })
    receipt_path = safe_child(root, "staging", case.id, f"{variant}.capture.json")
    if resume and receipt_path.is_file():
        try:
            prev = read_json(receipt_path)
        except (OSError, ValueError):
            prev = None
        if (
            isinstance(prev, dict)
            and prev.get("capture_hash") == cap_hash
            and prev.get("data_hash") == data_hash
            and validate_frames(fdir, total)
        ):
            print(f"[resume] frames {case.id}/{variant} verified ({total} frames)")
            return prev
    env = os.environ.copy()
    env.update(GAME_ENV)
    tdir: Path = trace["trace_dir"]
    before_stage = Path(tempfile.mkdtemp(prefix="before-", dir=sdir))
    run_hidden(game_cmd(game_exe, tdir / "before.bin", case.zoom, before_stage, 2, True),
               REPO_ROOT, env, ldir, f"game-{case.id}-{variant}-before")
    link_or_copy(collect_pngs(before_stage, 0, 1)[0], safe_child(fdir, "0000.png"))
    for idx, t_start in enumerate(ticks):
        t_end = ticks[idx + 1] if idx + 1 < len(ticks) else case.steps
        seg_len = t_end - t_start
        snap = tdir / ("start.bin" if idx == 0 else f"start-{idx}.bin")
        seg_stage = Path(tempfile.mkdtemp(prefix=f"seg{idx:02d}-", dir=sdir))
        run_hidden(game_cmd(game_exe, snap, case.zoom, seg_stage, seg_len + 1, False),
                   REPO_ROOT, env, ldir, f"game-{case.id}-{variant}-seg{idx:02d}")
        seg_pngs = collect_pngs(seg_stage, 1, seg_len)
        for offset, src_png in enumerate(seg_pngs, start=1):
            link_or_copy(src_png, safe_child(fdir, f"{t_start + offset:04d}.png"))
    expected_names = {f"{i:04d}.png" for i in range(total)}
    for stale in fdir.iterdir():
        if stale.is_file() and stale.suffix.lower() == ".png" and stale.name not in expected_names:
            stale.unlink()
    if not validate_frames(fdir, total):
        raise RuntimeError(f"Frame set validation failed in {fdir} (expected 0000..{case.steps:04d}.png)")
    receipt = {
        "case": case.id, "variant": variant, "frame_count": total, "event_ticks": ticks,
        "trace_hash": trace["trace_hash"], "game_exe_hash": game_hash,
        "data_hash": data_hash, "capture_hash": cap_hash,
    }
    write_json(receipt_path, receipt)
    print(f"[ok] frames {case.id}/{variant} ({total} frames)")
    return receipt


def build_manifest(
    root: Path,
    selected_ids: set[str],
    strict_game: bool,
    catalog: str = DEFAULT_CATALOG,
) -> Path:
    cases, _ = get_catalog(catalog)
    entries: list[dict[str, Any]] = []
    for order, c in enumerate(cases):
        strict = c.id in selected_ids
        try:
            traces = validate_case_traces(c, root)
        except RuntimeError:
            if strict:
                raise
            continue
        total = c.steps + 1
        d_hash = case_data_hash(c)
        variants_meta: dict[str, Any] = {}
        game_hashes: dict[str, str | None] = {}
        for v in VARIANTS:
            fdir = safe_child(root, "frames", c.id, v)
            tdir = trace_dir_for(c, v, root)
            rpath = safe_child(root, "staging", c.id, f"{v}.capture.json")
            t_hash = traces[v]["trace_hash"]
            receipt = None
            if rpath.is_file():
                try:
                    receipt = read_json(rpath)
                except (OSError, ValueError):
                    receipt = None
            f_ok = bool(
                isinstance(receipt, dict)
                and receipt.get("trace_hash") == t_hash
                and receipt.get("data_hash") == d_hash
                and validate_frames(fdir, total)
            )
            game_hashes[v] = receipt.get("game_exe_hash") if f_ok and receipt else None
            variants_meta[v] = {
                "trace_dir": tdir.as_posix(),
                "frames_dir": fdir.as_posix(),
                "trace_valid": True,
                "frames_valid": f_ok,
                "frame_count": total,
                "event_ticks": traces[v]["event_ticks"],
                "trace_hash": t_hash,
                "capture_hash": receipt.get("capture_hash") if f_ok and receipt else None,
                "game_exe_hash": game_hashes[v],
                "data_hash": d_hash,
            }
        if all(variants_meta[v]["frames_valid"] for v in VARIANTS) and game_hashes["legacy"] != game_hashes["linked"]:
            if strict and strict_game:
                raise RuntimeError(f"Mismatched game_exe_hash between variants for {c.id}")
            for v in VARIANTS:
                variants_meta[v]["frames_valid"] = False
        pair_hash = sha256_json({v: variants_meta[v]["trace_hash"] for v in VARIANTS})
        entries.append({
            "id": c.id, "order": order, "kind": c.kind, "event": c.event, "power": c.power,
            "steps": c.steps, "frame_count": total, "mode": c.mode, "zoom": c.zoom, "tick_rate": TICK_RATE,
            "title": c.title, "sub": c.sub,
            "linked": variants_meta["linked"]["trace_dir"],
            "legacy": variants_meta["legacy"]["trace_dir"],
            "ui": {
                "id": f"{c.id}-replay", "title": c.title, "sub": c.sub,
                "legacy_label": UI_DEFAULTS["legacy_label"],
                "linked_label": UI_DEFAULTS["linked_label"],
                "replay_hint": UI_DEFAULTS["replay_hint"],
            },
            "event_ticks": traces["linked"]["event_ticks"],
            "linked_dir": variants_meta["linked"]["frames_dir"],
            "legacy_dir": variants_meta["legacy"]["frames_dir"],
            "linked_trace_dir": variants_meta["linked"]["trace_dir"],
            "legacy_trace_dir": variants_meta["legacy"]["trace_dir"],
            "variants": variants_meta,
            "source_hashes": {
                "legacy": variants_meta["legacy"]["trace_hash"],
                "linked": variants_meta["linked"]["trace_hash"],
                "pair": pair_hash,
                "data": d_hash,
            },
        })
    manifest_path = safe_child(root, "manifest.json")
    write_json(manifest_path, {
        "schema_version": 1, "catalog": catalog, "tick_rate": TICK_RATE, "window": list(WINDOW),
        "view": VIEW_MODE, "root": root.as_posix(),
        "traces_root": safe_child(root, "traces").as_posix(),
        "frames_root": safe_child(root, "frames").as_posix(), "render_env": GAME_ENV,
        "ui": UI_DEFAULTS, "cases": entries,
    })
    print(f"[ok] manifest written: {manifest_path}")
    return manifest_path


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(description="Generate assembly traces, native offline frames, and manifest.")
    ap.add_argument("--root", required=True, help="Absolute artifact directory without spaces (e.g. D:/ABS)")
    ap.add_argument("--sim", help="Path to studio-assemblies executable")
    ap.add_argument("--game", help="Path to native blast executable")
    ap.add_argument("--only", help="Run a single case id (or comma-separated ids)")
    ap.add_argument("--foundry", action="store_true", help="Use the Foundry assembly case catalog")
    ap.add_argument("--resume", action="store_true", help="Reuse validated matching traces and frame sets")
    return ap.parse_args(argv)


def main() -> None:
    verify_catalog()
    args = parse_args()
    root = check_root(args.root)
    catalog = FOUNDRY_CATALOG if args.foundry else DEFAULT_CATALOG
    cases, case_map = get_catalog(catalog)
    if args.only:
        want = [tok.strip() for tok in args.only.split(",") if tok.strip()]
        bad = [w for w in want if w not in case_map]
        if bad:
            raise SystemExit(f"Unknown --only id(s): {', '.join(bad)}. Valid: {', '.join(case_map)}")
        selected = [case_map[w] for w in want]
    else:
        selected = list(cases)

    sim_exe = Path(args.sim).resolve() if args.sim else None
    game_exe = Path(args.game).resolve() if args.game else None
    for flag, exe in (("--sim", sim_exe), ("--game", game_exe)):
        if exe is not None and not exe.is_file():
            raise SystemExit(f"{flag} executable not found: {exe}")

    sim_hash = sha256_file(sim_exe) if sim_exe else None
    game_hash = sha256_file(game_exe) if game_exe else None

    for c in selected:
        data_hash = case_data_hash(c)
        traces = (
            run_sim_case(c, root, sim_exe, sim_hash, data_hash, args.resume)
            if sim_exe and sim_hash
            else validate_case_traces(c, root)
        )
        if game_exe and game_hash:
            for v in VARIANTS:
                capture_variant(c, v, traces[v], root, game_exe, game_hash, data_hash, args.resume)

    build_manifest(root, {c.id for c in selected}, strict_game=bool(game_exe), catalog=catalog)


if __name__ == "__main__":
    main()
