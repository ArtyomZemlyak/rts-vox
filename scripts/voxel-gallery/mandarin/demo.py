"""Capture the Windows range and package a standalone comparison."""

import argparse
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
OUT = ROOT / "out/three"
FLAGS = (
    "--paused --skip-menu --view exposed --fps-limit 200 --compute-workers 2 "
    "--physics-workers 2 --nav-workers 2"
)
EXE = "voxel-studio.exe"
INFO = """Мандарин · Три способа собрать один юнит

Распакуйте папку целиком. Откройте mandarin.html в браузере для синхронного просмотра.
Запустите play.cmd для общего полигона. Слева направо идут A, B и C.
A — агент. B — объём из проекций Nano Banana. C — корпус A с рисунками Nano Banana.
a.cmd, b.cmd и c.cmd открывают одну машину крупно.
Файлы *-move.cmd запускают заезд, *-break.cmd — сцену перед разрушением.
Начало на паузе. Пробел запускает или останавливает время.
Эти образцы для сравнения внешнего вида работают на базе игрового класса Tank.
"""


def shots(exe):
    """Keep the live frames, movement and aftermath on exactly the same camera."""
    for k in "abc":
        for tag, src in (
            ("live", OUT / k / "scene.ron"),
            ("drive", OUT / f"{k}-drive/move-12.bin"),
            ("damage", OUT / f"{k}-break/after-180.bin"),
        ):
            capture(exe, src, OUT / f"{tag}-{k}", "0.96")
    subprocess.run([sys.executable, HERE / "compare.py"], check=True)


def capture(exe, src, dst, zoom):
    startup = subprocess.STARTUPINFO()
    startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
    startup.wShowWindow = subprocess.SW_HIDE
    dst.mkdir(parents=True, exist_ok=True)
    with (
        tempfile.TemporaryDirectory(dir=dst) as td,
        (dst / "check.log").open("wb") as log,
    ):
        subprocess.run(
            [
                exe,
                "--range" if src.suffix == ".ron" else "--load",
                src,
                *FLAGS.split(),
                "--zoom",
                zoom,
                "--profile-background",
                "--window",
                "1440,900",
                "--shots",
                td,
                "--frames",
                "3",
            ],
            cwd=exe.parent,
            check=True,
            stdout=log,
            stderr=subprocess.STDOUT,
            startupinfo=startup,
            timeout=70,
        )
        shutil.copyfile(Path(td) / "0000.png", dst / "0000.png")


def package(exe):
    dest = OUT / "demo"
    dest.mkdir(parents=True, exist_ok=True)
    entries = []

    def add(name, src):
        file = dest / name
        shutil.copyfile(src, file)
        entries.append(file)

    def write(name, text, encoding="ascii"):
        file = dest / name
        file.write_text(text, encoding=encoding, newline="\r\n")
        entries.append(file)

    add(EXE, exe)
    add("mandarin.html", ROOT / "docs/voxel-studio/mandarin.html")
    add("all.ron", OUT / "all.ron")
    write("README.txt", INFO, "utf-8-sig")

    def launcher(name, args):
        write(
            name + ".cmd",
            '@echo off\nsetlocal\ncd /d "%~dp0" || exit /b 1\n'
            + f"{EXE} {args} {FLAGS} --realtime\n",
        )

    launcher("play", "--range all.ron --zoom 2.04")
    for k in "abc":
        add(k + ".ron", OUT / k / "scene.ron")
        launcher(k, f"--range {k}.ron --zoom 0.96")
        for mode, src in (("move", "drive/start"), ("break", "break/resume")):
            name = k + "-" + mode
            add(name + ".bin", OUT / (k + "-" + src + ".bin"))
            launcher(name, f"--load {name}.bin --zoom 1.12")
    with zipfile.ZipFile(
        OUT / "mandarin-windows.zip", "w", zipfile.ZIP_DEFLATED, compresslevel=5
    ) as archive:
        for f in entries:
            archive.write(f, "Mandarin/" + f.name)
    with zipfile.ZipFile(OUT / "mandarin-windows.zip") as archive:
        if archive.testzip() is not None:
            raise ValueError("archive integrity check failed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--capture", action="store_true")
    parser.add_argument("--package", action="store_true")
    parser.add_argument("--exe", type=Path, default=OUT / EXE)
    args = parser.parse_args()
    if not (args.capture or args.package):
        parser.error("select --capture and/or --package")
    if args.capture:
        shots(args.exe.resolve(strict=True))
    if args.package:
        package(args.exe.resolve(strict=True))
