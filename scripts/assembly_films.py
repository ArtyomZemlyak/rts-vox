from __future__ import annotations

import argparse
import csv
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

FPS = 10
SIM_TPS = 20
BEFORE_HOLD = 10
AFTER_HOLD = 7
W, H = 1920, 1080
MX, GAP, VY = 32, 16, 204
PANEL_W, PANEL_H = 920, 622
BAR_W, BAR_Y = PANEL_W * 2 + GAP, 984
DEFAULT_CROP = (210, 88, 1020, 690)

INK = "08111A"
CARD = "0F1C29"
BORDER = "1D3042"
TRACK = "1C2E3E"
MINT = "5ADBBF"
MINT_SOFT = "94D8CA"
MINT_NUM = "72E8CE"
ORANGE = "E59A5C"
ORANGE_SOFT = "D7A982"
ORANGE_NUM = "F2B078"
TEXT = "F1F6FA"
MUTED = "90A7BA"
SUB = "B2C4D4"

FFMPEG_TIMEOUT_S = 600
SAFE_ID_RE = re.compile(r"^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$")
SAFE_REEL_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$")

REQUIRED_COLS = (
    "step", "tick", "alive", "live", "cells", "parts",
    "flying", "big", "grams", "source_cells", "hash",
)
METRICS = (
    ("parts", "Фрагменты", True),
    ("flying", "В движении", False),
    ("big", "Крупнейший, яч.", False),
    ("cells", "Отколото ячеек", False),
)


def validate_case_id(cid: str) -> str:
    if not SAFE_ID_RE.fullmatch(cid) or Path(cid).is_absolute() or Path(cid).name != cid:
        raise ValueError(f"Unsafe case id in manifest: {cid!r}")
    return cid


def validate_reel_name(name: str) -> str:
    if (
        not SAFE_REEL_RE.fullmatch(name)
        or name in (".", "..")
        or not name.lower().endswith(".mp4")
        or Path(name).is_absolute()
        or Path(name).name != name
    ):
        raise ValueError(f"Unsafe reel filename in manifest: {name!r}")
    return name


def safe_out_file(out_dir: Path, filename: str) -> Path:
    base = out_dir.resolve()
    target = (base / filename).resolve()
    if target.parent != base:
        raise ValueError(f"Output path escapes {base}: {filename!r}")
    return target


def esc_text(text: str) -> str:
    s = " ".join(text.splitlines()).strip()
    return s.replace("\\", "\\\\").replace(":", "\\:").replace("'", "'\\\\\\''")


def font_spec(name: str) -> str:
    windir = Path(os.environ.get("WINDIR", "C:/Windows"))
    raw = (windir / "Fonts" / f"{name}.ttf").as_posix()
    return esc_text(raw)


def png_size(path: Path) -> tuple[int, int]:
    with path.open("rb") as fh:
        head = fh.read(24)
    if len(head) < 24 or head[:8] != b"\x89PNG\r\n\x1a\n" or head[12:16] != b"IHDR":
        raise ValueError(f"Invalid PNG header: {path}")
    return struct.unpack(">II", head[16:24])


def build_expr(values: list[int]) -> str:
    runs: list[tuple[int, int]] = []
    for idx, val in enumerate(values):
        if not runs or runs[-1][1] != val:
            runs.append((idx, val))

    def tree(chunk: list[tuple[int, int]]) -> str:
        if len(chunk) == 1:
            return str(chunk[0][1])
        mid = len(chunk) // 2
        return f"if(lt(n,{chunk[mid][0]}),{tree(chunk[:mid])},{tree(chunk[mid:])})"

    return tree(runs)


def parse_crop(raw: object, base: tuple[int, int, int, int]) -> tuple[int, int, int, int]:
    if raw is None:
        return base
    if isinstance(raw, (list, tuple)) and len(raw) == 4:
        return tuple(int(v) for v in raw)
    if isinstance(raw, dict):
        return (
            int(raw.get("x", base[0])),
            int(raw.get("y", base[1])),
            int(raw.get("w", base[2])),
            int(raw.get("h", base[3])),
        )
    raise ValueError(f"Unsupported crop specification: {raw!r}")


def case_crops(case: dict) -> dict[str, tuple[int, int, int, int]]:
    shared = parse_crop(case.get("crop"), DEFAULT_CROP)
    shared = (
        int(case.get("crop_x", case.get("x", shared[0]))),
        int(case.get("crop_y", case.get("y", shared[1]))),
        int(case.get("crop_w", case.get("w", shared[2]))),
        int(case.get("crop_h", case.get("h", shared[3]))),
    )
    out: dict[str, tuple[int, int, int, int]] = {}
    for side in ("legacy", "linked"):
        c = parse_crop(case.get(f"{side}_crop"), shared)
        if f"{side}_x" in case:
            c = (int(case[f"{side}_x"]), c[1], c[2], c[3])
        out[side] = c
    return out


def load_manifest(path: Path) -> tuple[list[dict], str]:
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    reel_name = "reel.mp4"
    if isinstance(data, list):
        items = data
    elif isinstance(data, dict):
        raw_reel = data.get("reel")
        if raw_reel is not None:
            if not isinstance(raw_reel, str):
                raise TypeError(f"Invalid reel name in manifest: {raw_reel!r}")
            reel_name = validate_reel_name(raw_reel.strip())
        items = next(
            (data[k] for k in ("cases", "items", "assemblies", "films", "entries", "units") if k in data),
            None,
        )
    else:
        raise TypeError(f"Manifest root must be a JSON object or list: {path}")
    if items is None:
        raise ValueError(f"Manifest has no film entries: {path}")
    if not isinstance(items, list):
        raise TypeError(f"Manifest film entries must be a list: {path}")
    if not items:
        raise ValueError(f"Manifest has no film entries: {path}")
    cases: list[dict] = []
    seen: set[str] = set()
    for entry in items:
        if not isinstance(entry, dict):
            raise TypeError(f"Invalid manifest entry: {entry!r}")
        cid = str(entry.get("id") or entry.get("name") or entry.get("slug") or "").strip()
        if not cid or cid in seen:
            raise ValueError(f"Missing or duplicate case id in manifest: {cid!r}")
        validate_case_id(cid)
        seen.add(cid)
        item = dict(entry)
        item["id"] = cid
        cases.append(item)
    return cases, reel_name


def resolve_steps_csv(case: dict, side: str, manifest_dir: Path) -> Path:
    cid = case["id"]
    explicit = case.get(f"{side}_steps")
    if isinstance(explicit, str) and explicit.strip():
        p = Path(explicit.strip())
        cand = p if p.is_absolute() else manifest_dir / p
    else:
        raw = case.get(f"{side}_trace_dir")
        if not (isinstance(raw, str) and raw.strip()):
            direct = case.get(side)
            if isinstance(direct, str) and direct.strip():
                raw = direct
            elif isinstance(direct, dict) and isinstance(direct.get("trace_dir"), str):
                raw = direct["trace_dir"]
        if not (isinstance(raw, str) and raw.strip()):
            variants = case.get("variants")
            if isinstance(variants, dict) and isinstance(variants.get(side), dict):
                raw = variants[side].get("trace_dir")
        if not (isinstance(raw, str) and raw.strip()):
            raise ValueError(f"Missing {side} trace directory in manifest for {cid}")
        p = Path(raw.strip())
        cand = (p if p.is_absolute() else manifest_dir / p) / "steps.csv"
    if not cand.is_file():
        raise FileNotFoundError(f"Missing {side} steps.csv for {cid}: {cand}")
    return cand


def load_steps(path: Path) -> list[dict[str, int]]:
    with path.open("r", encoding="utf-8-sig", newline="") as fh:
        reader = csv.DictReader(fh)
        if not reader.fieldnames or any(col not in reader.fieldnames for col in REQUIRED_COLS):
            raise ValueError(f"Unexpected columns in {path}: {reader.fieldnames}")
        rows: list[dict[str, int]] = []
        for idx, row in enumerate(reader):
            step = int(row["step"])
            if step != idx:
                raise ValueError(f"Non-contiguous step {step} (expected {idx}) in {path}")
            rows.append({k: int(row[k]) for k in REQUIRED_COLS if k != "hash"})
    if not rows:
        raise ValueError(f"Empty steps.csv: {path}")
    return rows


def validate_inputs(
    case: dict, frames_dir: Path, manifest_dir: Path
) -> tuple[dict[str, Path], dict[str, list[dict[str, int]]], dict[str, tuple[int, int, int, int]]]:
    cid = case["id"]
    crops = case_crops(case)
    dirs = {side: frames_dir / cid / side for side in ("legacy", "linked")}
    steps = {
        side: load_steps(resolve_steps_csv(case, side, manifest_dir))
        for side in ("legacy", "linked")
    }
    count = len(steps["legacy"])
    if count < 2:
        raise ValueError(f"{cid}: expected at least 2 rows in steps.csv, got {count}")
    if len(steps["linked"]) != count:
        raise ValueError(f"{cid}: step count mismatch legacy={count} linked={len(steps['linked'])}")
    expected_pngs = [f"{i:04d}.png" for i in range(count)]
    for side in ("legacy", "linked"):
        sdir = dirs[side]
        if not sdir.is_dir():
            raise FileNotFoundError(f"Missing frame directory: {sdir}")
        actual = sorted(p.name for p in sdir.glob("*.png"))
        if actual != expected_pngs:
            raise ValueError(
                f"{cid}/{side}: expected {len(expected_pngs)} frames 0000..{count - 1:04d}.png, "
                f"found {len(actual)}"
            )
        for name in actual:
            if (sdir / name).stat().st_size <= 24:
                raise ValueError(f"Corrupt or empty PNG: {sdir / name}")
        iw, ih = png_size(sdir / "0000.png")
        if png_size(sdir / expected_pngs[-1]) != (iw, ih):
            raise ValueError(f"{cid}/{side}: frame dimensions changed across capture")
        cx, cy, cw, ch = crops[side]
        if cx < 0 or cy < 0 or cw <= 0 or ch <= 0 or cx + cw > iw or cy + ch > ih:
            raise ValueError(f"{cid}/{side}: crop {(cx, cy, cw, ch)} out of bounds for {iw}x{ih}")
    return dirs, steps, crops


def panel_chain(idx: int, crop: tuple[int, int, int, int], pad_right: int, label: str) -> str:
    x, y, w, h = crop
    if abs((w / h) - (PANEL_W / PANEL_H)) <= 0.02:
        scaled = f"scale={PANEL_W}:{PANEL_H}:flags=lanczos"
    else:
        scaled = (
            f"scale={PANEL_W}:{PANEL_H}:force_original_aspect_ratio=decrease:flags=lanczos,"
            f"pad={PANEL_W}:{PANEL_H}:(ow-iw)/2:(oh-ih)/2:0x{INK}"
        )
    tail = f",pad={PANEL_W + pad_right}:{PANEL_H}:0:0:0x{INK}" if pad_right else ""
    return f"[{idx}:v]crop={w}:{h}:{x}:{y},{scaled}{tail}[{label}]"


def build_filter(
    case: dict, steps: dict[str, list[dict[str, int]]], crops: dict[str, tuple[int, int, int, int]]
) -> tuple[str, int]:
    m = len(steps["legacy"]) - 1
    total = BEFORE_HOLD + m + AFTER_HOLD
    reg = font_spec("segoeui")
    bold = font_spec("segoeuib")
    ops: list[str] = []

    def box(x: int, y: int, w: int, h: int, color: str, thick: str = "fill") -> None:
        ops.append(f"drawbox=x={x}:y={y}:w={w}:h={h}:c=0x{color}:t={thick}")

    def label(x: str | int, y: int, text: str, size: int, color: str = TEXT, is_bold: bool = False,
              enable: str | None = None) -> None:
        if not text:
            return
        ff = bold if is_bold else reg
        en = f":enable='{enable}'" if enable else ""
        ops.append(
            f"drawtext=fontfile='{ff}':expansion=none:text='{esc_text(text)}':"
            f"x={x}:y={y}:fontcolor=0x{color}:fontsize={size}{en}"
        )

    def dyn(x: str | int, y: int, text: str, size: int, color: str = TEXT, is_bold: bool = False,
            enable: str | None = None) -> None:
        ff = bold if is_bold else reg
        en = f":enable='{enable}'" if enable else ""
        ops.append(
            f"drawtext=fontfile='{ff}':text='{text}':"
            f"x={x}:y={y}:fontcolor=0x{color}:fontsize={size}{en}"
        )

    title = str(case.get("title") or case.get("label") or case["id"]).strip()
    sub = str(case.get("sub") or case.get("subtitle") or case.get("caption") or "").strip()
    if not sub:
        sub = f"Запись {m} тактов симуляции, два режима разрушения"
    if len(sub) > 80:
        sub = sub[:77].rstrip() + "..."

    label(MX, 18, "ПЕРИМЕТР   /   УЗЛЫ РАЗЛОМА", 18, MINT, True)
    label(MX, 42, title, 36, TEXT, True)
    label(MX, 88, sub, 20, SUB, False)
    label(f"w-text_w-{MX}", 22, "Замедлено в 2 раза", 19, MUTED, False)

    k_expr = f"min(max(n-{BEFORE_HOLD - 1},1),{m})"
    end_t = f"{m / SIM_TPS:.2f}"
    label(f"w-text_w-{MX}", 54, "До подрыва", 28, SUB, True, f"lt(n,{BEFORE_HOLD})")
    dyn(
        f"w-text_w-{MX}", 54,
        f"Подрыв   %{{eif\\:floor({k_expr}/{SIM_TPS})\\:d}}.%{{eif\\:mod({k_expr},{SIM_TPS})*5\\:d\\:2}} с",
        28, MINT, True, f"between(n,{BEFORE_HOLD},{BEFORE_HOLD + m - 1})",
    )
    label(f"w-text_w-{MX}", 54, f"Итог   {end_t} с", 28, TEXT, True, f"gte(n,{BEFORE_HOLD + m})")
    box(MX, 124, BAR_W, 2, BORDER)

    sides = (
        ("legacy", MX, "Общий корпус", "Обычные связи ячеек", ORANGE, ORANGE_SOFT, ORANGE_NUM),
        ("linked", MX + PANEL_W + GAP, "Связанные детали", "Разлом по узлам сборки", MINT, MINT_SOFT, MINT_NUM),
    )
    for side, x0, head, tag, accent, soft, hi in sides:
        box(x0, 140, 6, 48, accent)
        label(x0 + 18, 138, head, 30, TEXT, True)
        label(x0 + 18, 171, tag, 18, soft, False)
        box(x0 - 2, VY - 2, PANEL_W + 4, PANEL_H + 4, BORDER, "2")
        box(x0 - 2, VY - 2, PANEL_W + 4, 2, accent)

        box(x0, 842, PANEL_W, 116, CARD)
        box(x0, 842, PANEL_W, 116, BORDER, "1")
        box(x0, 842, 4, 116, accent)
        sim_rows = steps[side][1:]
        for ci, (col, cap, primary) in enumerate(METRICS):
            cx = x0 + 24 + ci * 226
            if ci > 0:
                box(x0 + ci * 226 + 8, 864, 1, 72, BORDER)
            series = [0] * BEFORE_HOLD + [r[col] for r in sim_rows] + [sim_rows[-1][col]] * AFTER_HOLD
            label(cx, 858, cap, 18, MUTED, False)
            dyn(cx, 888, f"%{{eif\\:{build_expr(series)}\\:d}}", 38, hi if primary else TEXT, True)

    box(MX, BAR_Y, BAR_W, 6, TRACK)
    label(MX, 1012, "Кадр до подрыва", 20, SUB, False, f"lt(n,{BEFORE_HOLD})")
    dyn(MX, 1012, f"Такт %{{eif\\:{k_expr}\\:d}} из {m}", 20, SUB, False, f"gte(n,{BEFORE_HOLD})")

    leg_tot = steps["legacy"][0]["live"] + steps["legacy"][0]["cells"]
    lnk_tot = steps["linked"][0]["live"] + steps["linked"][0]["cells"]
    hull_txt = f"Исходных ячеек   {leg_tot}" if leg_tot == lnk_tot else f"Исходных ячеек   {leg_tot} / {lnk_tot}"
    label("(w-text_w)/2", 1012, hull_txt, 20, MUTED, False)
    label(f"w-text_w-{MX}", 1012, f"Симуляция {SIM_TPS} такт/с   показ {FPS} кадр/с", 20, MUTED, False)

    blast_x = MX + round(BAR_W * BEFORE_HOLD / max(total - 1, 1))
    bar_dur = (total + 5) / FPS
    graph = ";".join([
        panel_chain(0, crops["legacy"], GAP, "l"),
        panel_chain(1, crops["linked"], 0, "r"),
        (
            f"[l][r]hstack=inputs=2,"
            f"tpad=start={BEFORE_HOLD - 1}:start_mode=clone:stop={AFTER_HOLD}:stop_mode=clone,"
            f"pad={W}:{H}:{MX}:{VY}:0x{INK},"
            + ",".join(ops)
            + "[stage]"
        ),
        f"color=c=0x{MINT}:s={BAR_W}x6:r={FPS}:d={bar_dur:.2f}[bar]",
        (
            f"[stage][bar]overlay=x='{MX}-{BAR_W}+({BAR_W}*(n+1)/{total})':y={BAR_Y}:shortest=1,"
            f"drawbox=x=0:y={BAR_Y}:w={MX}:h=6:c=0x{INK}:t=fill,"
            f"drawbox=x={blast_x}:y={BAR_Y - 5}:w=2:h=16:c=0x{ORANGE}:t=fill,"
            f"setsar=1,format=yuv420p[out]"
        ),
    ])
    return graph, total


def run_ffmpeg(cmd: list[str], timeout: int = FFMPEG_TIMEOUT_S) -> subprocess.CompletedProcess[str]:
    try:
        proc = subprocess.run(
            cmd, capture_output=True, text=True, encoding="utf-8", errors="replace",
            check=False, timeout=timeout,
        )
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError(f"ffmpeg timed out after {timeout}s") from exc
    if proc.returncode != 0:
        raise RuntimeError(f"ffmpeg failed ({proc.returncode}): {proc.stderr.strip()}")
    return proc


def verify_decode(video: Path, expected_frames: int) -> int:
    if not video.is_file() or video.stat().st_size == 0:
        raise RuntimeError(f"Missing or empty output video: {video}")
    proc = run_ffmpeg([
        "ffmpeg", "-hide_banner", "-loglevel", "error", "-xerror", "-threads", "2",
        "-i", str(video), "-progress", "pipe:1", "-nostats", "-f", "null", os.devnull,
    ])
    counts = re.findall(r"^frame=\s*(\d+)$", proc.stdout, re.M)
    decoded = int(counts[-1]) if counts else 0
    if decoded != expected_frames:
        raise RuntimeError(f"Decode count mismatch for {video}: got {decoded}, expected {expected_frames}")
    return decoded


def render_case(
    case: dict, frames_dir: Path, out_dir: Path, manifest_dir: Path, force: bool
) -> tuple[Path, int]:
    dirs, steps, crops = validate_inputs(case, frames_dir, manifest_dir)
    graph, total = build_filter(case, steps, crops)
    target = safe_out_file(out_dir, f"{case['id']}.mp4")
    if target.exists() and not force:
        verify_decode(target, total)
        print(f"SKIP {case['id']}: {target} ({total} frames verified)")
        return target, total

    tmp_out = safe_out_file(out_dir, f".tmp-{case['id']}.mp4")
    try:
        with tempfile.TemporaryDirectory() as td:
            script = Path(td) / "filter.txt"
            script.write_text(graph, encoding="utf-8")
            cmd = [
                "ffmpeg", "-hide_banner", "-loglevel", "error", "-xerror", "-y",
                "-filter_complex_threads", "2",
                "-threads", "2", "-framerate", str(FPS), "-start_number", "0",
                "-i", str(dirs["legacy"] / "%04d.png"),
                "-threads", "2", "-framerate", str(FPS), "-start_number", "0",
                "-i", str(dirs["linked"] / "%04d.png"),
                "-/filter_complex", str(script),
                "-map", "[out]", "-an", "-r", str(FPS), "-video_track_timescale", "10000",
                "-c:v", "libx264", "-profile:v", "high", "-level:v", "4.1",
                "-preset", "fast", "-crf", "15", "-threads", "2",
                "-movflags", "+faststart", str(tmp_out),
            ]
            run_ffmpeg(cmd)
        verify_decode(tmp_out, total)
        tmp_out.replace(target)
    finally:
        if tmp_out.exists():
            tmp_out.unlink()
    print(f"OK   {case['id']}: {target} ({total} frames, {target.stat().st_size} bytes)")
    return target, total


def build_reel(clips: list[tuple[Path, int]], reel_path: Path, force: bool) -> None:
    expected = sum(frames for _, frames in clips)
    if reel_path.exists() and not force:
        verify_decode(reel_path, expected)
        print(f"SKIP reel: {reel_path} ({expected} frames verified)")
        return
    tmp_reel = safe_out_file(reel_path.parent, f".tmp-{reel_path.name}")
    try:
        with tempfile.TemporaryDirectory() as td:
            listing = Path(td) / "concat.txt"
            lines = [
                "file '" + clip.resolve().as_posix().replace("'", "'\\''") + "'\n"
                for clip, _ in clips
            ]
            listing.write_text("".join(lines), encoding="utf-8")
            run_ffmpeg([
                "ffmpeg", "-hide_banner", "-loglevel", "error", "-xerror", "-y", "-threads", "2",
                "-f", "concat", "-safe", "0", "-i", str(listing),
                "-c", "copy", "-movflags", "+faststart", str(tmp_reel),
            ])
        verify_decode(tmp_reel, expected)
        tmp_reel.replace(reel_path)
    finally:
        if tmp_reel.exists():
            tmp_reel.unlink()
    print(f"OK   reel: {reel_path} ({len(clips)} clips, {expected} frames, {reel_path.stat().st_size} bytes)")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Render side-by-side assembly fracture films.")
    parser.add_argument("--manifest", required=True, type=Path, help="Path to JSON film manifest")
    parser.add_argument("--frames", required=True, type=Path, help="Root directory with id/{legacy,linked} PNGs")
    parser.add_argument("--out", required=True, type=Path, help="Output directory for MP4 films")
    parser.add_argument("--only", default=None, help="Render only this case id")
    parser.add_argument("--reel", action="store_true", help="Concatenate rendered films without reencode")
    parser.add_argument("--force", action="store_true", help="Overwrite existing output videos")
    args = parser.parse_args(argv)

    cases, reel_name = load_manifest(args.manifest)
    if args.only:
        only_id = validate_case_id(args.only.strip())
        cases = [c for c in cases if c["id"] == only_id]
        if not cases:
            raise ValueError(f"Case id not found in manifest: {only_id}")

    args.out.mkdir(parents=True, exist_ok=True)
    manifest_dir = args.manifest.resolve().parent
    clips = [
        render_case(case, args.frames, args.out, manifest_dir, args.force)
        for case in cases
    ]
    if args.reel:
        build_reel(clips, safe_out_file(args.out, reel_name), args.force)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, TypeError, RuntimeError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        raise SystemExit(1) from None
