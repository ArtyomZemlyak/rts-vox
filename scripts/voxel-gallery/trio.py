"""Reproduce the Windows test range from the gallery cache and a built game."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
ART = ROOT / "data/asset-studio/image-units/trio.json"
DOC = ROOT / "docs/voxel-studio"
ZOOM = {"kite": (0.96, 1.12), "loom": (1.12, 1.28), "tide": (1.86, 1.96)}


def rows(scene):
    # Compare the complete body, including roles, cuts, micro paint and drive.
    bodies = scene.read_text(encoding="utf-8").split("unit_bodies:")[1].split("}")[0]
    return {int(i): row for i, row in re.findall(r"(?m)^\s*(\d+): (\(size:.*\)),?$", bodies)}


def launcher(path, content):
    path.write_text("@echo off\n" + content + "\n", encoding="ascii", newline="\r\n")


def package(game, dest):
    dest.mkdir(parents=True, exist_ok=True)
    scenes = dest / "scenes"
    scenes.mkdir(exist_ok=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "sim-test"
    subprocess.run(["cargo", "build", "--locked", "--profile", "sim-test", "-j", "2",
                    "-p", "sim-cli", "--bin", "asset-studio-check",
                    "--example", "studio-destruction"], check=True)
    lineup = dest / "showcase.ron"
    subprocess.run([sys.executable, "scripts/asset-studio.py", "build", ART, "--out", lineup,
                    "--checker", target / "asset-studio-check.exe"], check=True)
    combined = rows(lineup)
    order = [item["id"] for item in json.loads(ART.read_text(encoding="utf-8"))["assets"]]
    if set(order) != set(ZOOM) or len(combined) != len(ZOOM):
        raise ValueError("unexpected lineup")
    cache, _ = json.loads(Path("out/gallery/contents.json").read_text(encoding="utf-8"))
    html = (DOC / "atlas.html").read_bytes()
    options = ['set "scene=--range showcase.ron --zoom 3.55"']
    for i, name in enumerate(order):
        scene = scenes / (name + ".ron")
        encoded = cache[name + "-d-v-l"]["scene"]
        scene.write_bytes(base64.b64decode(encoded, validate=True))
        tag = hashlib.sha256(scene.read_bytes()).hexdigest()[:16]
        if rows(scene) != {0: combined[i]} or encoded.encode("ascii") not in html:
            raise ValueError(f"{name}: mismatch with atlas. Rebuild the gallery.")
        modes = [("move", ZOOM[name][0], "--drive", ""),
                 ("break", ZOOM[name][1], None, "-break")]
        if name == "tide":
            modes.append(("course", 1.76, "--course", "-course"))
        for mode, zoom, flag, suffix in modes:
            movie = DOC / "shots" / f"{name}-{tag}{suffix}.mp4"
            if not movie.is_file() or base64.b64encode(movie.read_bytes()) not in html:
                raise ValueError(f"{name}: missing recording {movie.name} in atlas")
            key = name + "-" + mode
            with tempfile.TemporaryDirectory() as tmp:
                work = Path(tmp) / "snapshots"
                arg = [flag] if flag else []
                result = subprocess.run(
                    [target / "examples/studio-destruction.exe", scene, work, *arg],
                    check=True, stdout=subprocess.PIPE, text=True,
                )
                print(result.stdout, end="")
                if mode == "course":
                    notes = json.loads(movie.with_suffix(".json").read_text(encoding="utf-8"))
                    expected = [(tick, kind) for tick, kind, _ in notes["chapters"]]
                    observed = [(int(tick), kind) for tick, kind in re.findall(
                        r"(?m)^tick (\d+) x=-?\d+ (walk|roll) ", result.stdout)]
                    if observed != expected:
                        raise ValueError(f"{name}: course timing changed to {observed}")
                # The test replays this exact snapshot up to the expected hash.
                snap = "start" if arg else "resume"
                shutil.copyfile(work / (snap + ".bin"), scenes / (key + ".bin"))
            options.append(f'if "%~1"=="{key}" set "scene=--load scenes\\{key}.bin --zoom {zoom}"')
            launcher(dest / (key + ".cmd"), f'call "%~dp0play.cmd" {key}')
    launcher(dest / "play.cmd", 'setlocal\ncd /d "%~dp0" || exit /b 1\n' + "\n".join(options) +
             "\nvoxel-studio.exe %scene% --paused --skip-menu --view exposed --realtime "
             "--fps-limit 200 --compute-workers 2 --physics-workers 2 --nav-workers 2")
    shutil.copyfile(game, dest / "voxel-studio.exe")
    shutil.copyfile(DOC / "atlas.html", dest / "atlas.html")
    (dest / "README.txt").write_text(
        "Полигон Т1–Т3 для Windows\n\n"
        "Распакуйте папку целиком. Запустите play.cmd, чтобы увидеть все три машины.\n"
        "В отдельных сценах нажмите пробел для старта. Повторное нажатие ставит игру на паузу.\n"
        "kite — Чиж, loom — Орхидея, tide — Прилив.\n"
        "Файлы *-move.cmd запускают заезд, *-break.cmd — эпизод перед разрушением.\n"
        "В tide-course.cmd Прилив переходит с колёс на шаг и обратно.\n"
        "В tide-break.cmd первое повреждение уже нанесено. Повторно откройте файл для нового прогона.\n"
        "Откройте atlas.html в Edge для просмотра разрезов и видео в разделе «Исходники».\n"
        "Машины доступны на полигоне. В меню производства схватки их нет.\n",
        encoding="utf-8-sig")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("game", type=Path)
    parser.add_argument("dest", type=Path)
    args = parser.parse_args()
    game, dest = args.game.resolve(strict=True), args.dest.resolve()
    os.chdir(ROOT)
    package(game, dest)
