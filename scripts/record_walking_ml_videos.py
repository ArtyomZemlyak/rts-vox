#!/usr/bin/env python3
"""Records genuine in-game 3D gameplay videos (`blast.exe`) comparing:
  LEFT : Plain procedural locomotion algorithm (`--disable-walking-ml`, `Tuning::disabled_zero()`)
  RIGHT: Universal INT8 ML locomotion model `v4` (`data/walking-ml.ron`, 2,185 int8 weights)

Outputs under `out/walking-ml-videos/`:
  - `<slug>-algo.mp4`          (1280x720, 30 FPS, real-time 1x)
  - `<slug>-ml-v4.mp4`         (1280x720, 30 FPS, real-time 1x)
  - `<slug>-compare.mp4`       (1920x636, 30 FPS, synchronized side-by-side with Russian HUD banner)
  - `all-walkers-algo-vs-ml-v4.mp4` (combined highlight reel of all 4 walker classes)
  - `stills/<slug>-mid.preview.jpg` (downscaled preview stills via `scripts/image-preview.py`)
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import time
from dataclasses import dataclass
from pathlib import Path

import imageio_ffmpeg
from PIL import Image, ImageDraw, ImageFont


@dataclass(frozen=True)
class ShowcaseScene:
    slug: str
    fixture_bin: str
    seconds: float
    sample_sec: float
    zoom: float
    title_ru: str
    algo_stats_ru: str
    ml_stats_ru: str


SCENES: list[ShowcaseScene] = [
    ShowcaseScene(
        slug="01-commander-boulders",
        fixture_bin="out/walking-ml-videos/fixtures/01-commander-boulders.bin",
        seconds=21.0,
        sample_sec=17.5,
        zoom=0.90,
        title_ru="СЦЕНА 1 · COMMANDER (двуногий мех) · Поле острых валунов и скальных столбов",
        algo_stats_ru="НЕ ДОШЁЛ · застрял в валунах (175 тиков стопора, 665 отказов окна)",
        ml_stats_ru="ДОШЁЛ ПЛАВНО за 20.1 с · всего 4 тика стопора (−97.7%), 62 отказа (−90.7%)",
    ),
    ShowcaseScene(
        slug="02-strider-limp-craters",
        fixture_bin="out/walking-ml-videos/fixtures/02-strider-limp-craters.bin",
        seconds=6.0,
        sample_sec=2.8,
        zoom=0.72,
        title_ru="СЦЕНА 2 · STRIDER (4 ноги → оторвана передняя левая нога) · Воронки от взрывов и уступы",
        algo_stats_ru="Тяжёлый провал носом на каждом шаге · средний крен корпуса 20.35°",
        ml_stats_ru="Горизонтальный ход с 3D-обломком ноги · средний крен 2.01° (в 10.1× ровнее)",
    ),
    ShowcaseScene(
        slug="03-walker04-hills-turn",
        fixture_bin="out/walking-ml-videos/fixtures/03-walker04-hills-turn.bin",
        seconds=11.5,
        sample_sec=5.5,
        zoom=2.15,
        title_ru="СЦЕНА 3 · WALKER-04 (гигантский двуногий титан) · Диагональные террасные холмы",
        algo_stats_ru="Частые отказы шагового окна на уклоне · 261 отказ переходов",
        ml_stats_ru="Уверенный подъём по ступеням рельефа · 177 отказов переходов (−32.2%)",
    ),
    ShowcaseScene(
        slug="04-spider-limp-hills",
        fixture_bin="out/walking-ml-videos/fixtures/04-spider-limp-hills.bin",
        seconds=17.0,
        sample_sec=13.5,
        zoom=1.65,
        title_ru="СЦЕНА 4 · SPIDER (8 ног → оторваны 2 правые ноги) · Подъём на скальный холм и кратер",
        algo_stats_ru="НЕ ДОШЁЛ · сел брюхом на склоне холма (185 стопоров, крен 11.37°)",
        ml_stats_ru="ДОШЁЛ ЧЕРЕЗ ХОЛМ И КРАТЕР за 15.8 с · крен 6.12°, стопоров в 3.6× меньше",
    ),
]


def load_font(bold: bool, size: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    candidates = (
        [
            r"C:\Windows\Fonts\segoeuib.ttf",
            r"C:\Windows\Fonts\arialbd.ttf",
            r"C:\Windows\Fonts\calibrib.ttf",
        ]
        if bold
        else [
            r"C:\Windows\Fonts\segoeui.ttf",
            r"C:\Windows\Fonts\arial.ttf",
            r"C:\Windows\Fonts\calibri.ttf",
        ]
    )
    for path in candidates:
        if os.path.exists(path):
            return ImageFont.truetype(path, size=size)
    return ImageFont.load_default()


def render_banner_png(scene: ShowcaseScene, out_png: Path) -> None:
    width, height = 1920, 96
    img = Image.new("RGB", (width, height), (14, 18, 25))
    draw = ImageDraw.Draw(img)

    # Top title bar
    draw.rectangle([0, 0, width, 34], fill=(22, 28, 38))
    draw.line([(0, 34), (width, 34)], fill=(48, 60, 80), width=1)
    # Left/right accent strips & center divider
    draw.rectangle([0, 35, 6, height], fill=(224, 79, 79))
    draw.rectangle([962, 35, 968, height], fill=(64, 192, 87))
    draw.rectangle([958, 35, 962, height], fill=(38, 46, 62))
    draw.line([(0, height - 1), (width, height - 1)], fill=(48, 60, 80), width=1)

    font_title = load_font(bold=True, size=18)
    font_side = load_font(bold=True, size=17)
    font_stats = load_font(bold=False, size=15)

    draw.text((18, 6), scene.title_ru, fill=(235, 241, 250), font=font_title)

    # Left half: Plain Algorithm
    draw.text(
        (18, 40),
        "СЛЕВА: ЧИСТЫЙ АЛГОРИТМ  (--disable-walking-ml)",
        fill=(255, 135, 135),
        font=font_side,
    )
    draw.text((18, 65), scene.algo_stats_ru, fill=(206, 214, 226), font=font_stats)

    # Right half: ML v4
    draw.text(
        (978, 40),
        "СПРАВА: УНИВЕРСАЛЬНАЯ ML-МОДЕЛЬ v4  (INT8 · 2 185 весов · 0 потерь FPS)",
        fill=(116, 232, 138),
        font=font_side,
    )
    draw.text((978, 65), scene.ml_stats_ru, fill=(206, 214, 226), font=font_stats)

    out_png.parent.mkdir(parents=True, exist_ok=True)
    img.save(out_png)


def run_checked(cmd: list[str], cwd: Path, env: dict[str, str] | None = None) -> None:
    creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    res = subprocess.run(
        cmd,
        cwd=str(cwd),
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        creationflags=creationflags,
    )
    if res.returncode != 0:
        tail_err = "\n".join(res.stderr.splitlines()[-30:])
        tail_out = "\n".join(res.stdout.splitlines()[-20:])
        raise RuntimeError(
            f"Command failed (exit {res.returncode}): {' '.join(cmd)}\nSTDOUT:\n{tail_out}\nSTDERR:\n{tail_err}"
        )


def record_single_run(
    repo: Path,
    blast_exe: Path,
    ffmpeg_exe: str,
    scene: ShowcaseScene,
    disable_ml: bool,
    out_mp4: Path,
    work_dir: Path,
    keep_frames: bool,
) -> None:
    tag = "algo" if disable_ml else "ml-v4"
    frames_dir = work_dir / f"{scene.slug}-{tag}-frames"
    if frames_dir.exists():
        shutil.rmtree(frames_dir)
    frames_dir.mkdir(parents=True, exist_ok=True)

    cmd = [
        str(blast_exe),
        "--load",
        str(repo / scene.fixture_bin),
        "--view",
        "target",
        "--patrol",
        "1",
        "--zoom",
        f"{scene.zoom:.3f}",
        "--window",
        "1280,720",
        "--profile-background",
        "--fps-limit",
        "200",
        "--compute-workers",
        "4",
        "--physics-workers",
        "4",
        "--nav-workers",
        "4",
        "--record",
        str(frames_dir),
        "--record-seconds",
        f"{scene.seconds:.2f}",
    ]
    if disable_ml:
        cmd.append("--disable-walking-ml")

    env = os.environ.copy()
    env["WGPU_BACKEND"] = "vulkan"

    t0 = time.perf_counter()
    print(f"  -> Capturing [{scene.slug} | {tag}] ({scene.seconds:.1f}s)...", flush=True)
    run_checked(cmd, cwd=repo, env=env)
    dt = time.perf_counter() - t0

    timeline = frames_dir / "timeline.ffconcat"
    if not timeline.exists():
        raise RuntimeError(f"Missing timeline.ffconcat in {frames_dir}")

    out_mp4.parent.mkdir(parents=True, exist_ok=True)
    if out_mp4.exists():
        out_mp4.unlink()

    encode_cmd = [
        ffmpeg_exe,
        "-y",
        "-hide_banner",
        "-loglevel",
        "warning",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
        str(timeline),
        "-t",
        f"{scene.seconds:.2f}",
        "-vf",
        "fps=30:round=up",
        "-fps_mode",
        "cfr",
        "-c:v",
        "libx264",
        "-preset",
        "medium",
        "-crf",
        "18",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
        str(out_mp4),
    ]
    run_checked(encode_cmd, cwd=repo)
    if not keep_frames:
        shutil.rmtree(frames_dir, ignore_errors=True)
    print(f"     Saved {out_mp4.name} ({out_mp4.stat().st_size // 1024} KB, wall={dt:.1f}s)", flush=True)


def build_side_by_side(
    repo: Path,
    ffmpeg_exe: str,
    scene: ShowcaseScene,
    algo_mp4: Path,
    ml_mp4: Path,
    banner_png: Path,
    compare_mp4: Path,
    still_png: Path,
) -> None:
    render_banner_png(scene, banner_png)
    if compare_mp4.exists():
        compare_mp4.unlink()

    filter_complex = (
        "[0:v]scale=958:540:flags=lanczos[left];"
        "[1:v]scale=958:540:flags=lanczos[right];"
        "color=c=#262e3e:s=4x540:r=30[div];"
        "[left][div][right]hstack=inputs=3:shortest=1[row];"
        "[2:v][row]vstack=inputs=2[out]"
    )
    cmd = [
        ffmpeg_exe,
        "-y",
        "-hide_banner",
        "-loglevel",
        "warning",
        "-i",
        str(algo_mp4),
        "-i",
        str(ml_mp4),
        "-loop",
        "1",
        "-t",
        f"{scene.seconds:.2f}",
        "-i",
        str(banner_png),
        "-filter_complex",
        filter_complex,
        "-map",
        "[out]",
        "-t",
        f"{scene.seconds:.2f}",
        "-r",
        "30",
        "-c:v",
        "libx264",
        "-preset",
        "medium",
        "-crf",
        "18",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
        str(compare_mp4),
    ]
    run_checked(cmd, cwd=repo)
    print(f"     Side-by-side {compare_mp4.name} ({compare_mp4.stat().st_size // 1024} KB)", flush=True)

    # Extract representative mid-action comparison frame & run scripts/image-preview.py
    still_png.parent.mkdir(parents=True, exist_ok=True)
    if still_png.exists():
        still_png.unlink()
    still_cmd = [
        ffmpeg_exe,
        "-y",
        "-hide_banner",
        "-loglevel",
        "warning",
        "-ss",
        f"{min(scene.sample_sec, max(0.2, scene.seconds - 0.3)):.2f}",
        "-i",
        str(compare_mp4),
        "-frames:v",
        "1",
        str(still_png),
    ]
    run_checked(still_cmd, cwd=repo)
    run_checked(
        [sys.executable, str(repo / "scripts" / "image-preview.py"), str(still_png)],
        cwd=repo,
    )


def concat_all_comparisons(
    repo: Path,
    ffmpeg_exe: str,
    compare_files: list[Path],
    master_mp4: Path,
    work_dir: Path,
) -> None:
    list_file = work_dir / "concat-all.txt"
    lines = [f"file '{p.resolve().as_posix()}'" for p in compare_files]
    list_file.write_text("\n".join(lines) + "\n", encoding="utf-8")
    if master_mp4.exists():
        master_mp4.unlink()
    cmd = [
        ffmpeg_exe,
        "-y",
        "-hide_banner",
        "-loglevel",
        "warning",
        "-f",
        "concat",
        "-safe",
        "0",
        "-i",
        str(list_file),
        "-c",
        "copy",
        "-movflags",
        "+faststart",
        str(master_mp4),
    ]
    run_checked(cmd, cwd=repo)
    print(f"  => Master showcase reel: {master_mp4} ({master_mp4.stat().st_size // 1024} KB)", flush=True)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--only", type=str, default="", help="Substring filter for scene slug")
    parser.add_argument("--skip-existing", action="store_true", help="Reuse already recorded compare.mp4")
    parser.add_argument("--keep-frames", action="store_true")
    args = parser.parse_args()

    repo = Path(__file__).resolve().parent.parent
    blast_exe = repo / "target" / "release" / "blast.exe"
    if not blast_exe.exists():
        raise SystemExit(f"Missing {blast_exe}; build release blast first.")

    ffmpeg_exe = imageio_ffmpeg.get_ffmpeg_exe()
    out_root = repo / "out" / "walking-ml-videos"
    work_dir = out_root / "_work"
    stills_dir = out_root / "stills"
    work_dir.mkdir(parents=True, exist_ok=True)
    stills_dir.mkdir(parents=True, exist_ok=True)

    selected = [s for s in SCENES if args.only in s.slug]
    if not selected:
        raise SystemExit(f"No scenes matched --only={args.only!r}")

    compare_paths: list[Path] = []
    for scene in selected:
        print(f"\n=== Scene: {scene.slug} ===", flush=True)
        algo_mp4 = out_root / f"{scene.slug}-algo.mp4"
        ml_mp4 = out_root / f"{scene.slug}-ml-v4.mp4"
        compare_mp4 = out_root / f"{scene.slug}-compare.mp4"
        banner_png = work_dir / f"{scene.slug}-banner.png"
        still_png = stills_dir / f"{scene.slug}-mid.png"

        if args.skip_existing and compare_mp4.exists() and algo_mp4.exists() and ml_mp4.exists():
            print(f"  -> Reusing existing {compare_mp4.name}", flush=True)
            compare_paths.append(compare_mp4)
            continue

        record_single_run(repo, blast_exe, ffmpeg_exe, scene, True, algo_mp4, work_dir, args.keep_frames)
        record_single_run(repo, blast_exe, ffmpeg_exe, scene, False, ml_mp4, work_dir, args.keep_frames)
        build_side_by_side(repo, ffmpeg_exe, scene, algo_mp4, ml_mp4, banner_png, compare_mp4, still_png)
        compare_paths.append(compare_mp4)

    if len(selected) == len(SCENES):
        master_mp4 = out_root / "all-walkers-algo-vs-ml-v4.mp4"
        concat_all_comparisons(repo, ffmpeg_exe, compare_paths, master_mp4, work_dir)


if __name__ == "__main__":
    main()
