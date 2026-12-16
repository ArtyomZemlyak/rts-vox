"""Reproduce the Windows playtest, viewer frames and portable bundle."""

import argparse
import runpy
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

from assemble import EXE, HERE, ROOT, SIZES, TARGET, out

capture = runpy.run_path(str(HERE.parent / "mandarin/demo.py"))["capture"]
ZOOM = {"lyra": 1.28, "atlas": 2.8, "spire": 2.75, "link": 2.86}
GROUP = {"lyra": 2.2, "atlas": 4.1, "spire": 4.2, "link": 4.7}
CLIENT = "voxel-studio.exe"
INFO = """2780 · Четыре проекта будущего

Откройте era.html в браузере для 3D-сравнения или запустите play.cmd.
В браузере «Только полости» показывает замкнутые объёмы воздуха голубым.
«Контуры» сравнивает модели с первым рисунком целиком.
Игра начинается на паузе, пробел запускает или останавливает время.

01-lyra — Лира, шагоход Садовников
02-atlas — Пелагос, подвижный город Земной сети
03-spire — Исток, здание Садовников
04-link — Сдвиг, шарнирный вездеход Вольной дуги

В каждой папке together.cmd открывает три модели слева направо.
a — вся модель задана кодом, b — сборка по проекциям ImageGen,
c — форма агента, материалы и полости из рисунков ImageGen.
Файлы a.cmd, b.cmd и c.cmd открывают одну модель крупным планом.
move — заезд, bend — сохранение в повороте, damage — последствия разрушения.
У Пелагоса ядро уцелело. В остальных сценах показаны обломки после гибели.
Образцы существуют на отдельном полигоне и используют игровые классы прототипа.
"""


def damage(name, key):
    return (
        out
        / (key + ("-survival" if name == "atlas" else "-break"))
        / ("end.bin" if name == "atlas" else "after-180.bin")
    )


def check_damage():
    for name in SIZES:
        for version in "abc":
            key = name + version
            with tempfile.TemporaryDirectory(dir=out) as folder:
                shots = Path(folder) / "shots"
                args = ["--expect-survival"] if name == "atlas" else []
                subprocess.run(
                    [
                        TARGET / "examples" / ("studio-destruction" + EXE),
                        out / (key + ".ron"),
                        shots,
                        *args,
                    ],
                    check=True,
                )
                shutil.copytree(shots, damage(name, key).parent, dirs_exist_ok=True)


def frames(exe):
    for name in SIZES:
        capture(exe, out / (name + ".ron"), out / ("group-" + name), str(GROUP[name]))
        for version in "abc":
            key = name + version
            views = {"live": out / (key + ".ron"), "damage": damage(name, key)}
            if name != "spire":
                views["drive"] = (
                    out / key / ("bend.bin" if name == "link" else "move-12.bin")
                )
            for tag, path in views.items():
                capture(exe, path, out / (tag + "-" + key), str(ZOOM[name]))
    subprocess.run([sys.executable, HERE / "compare.py"], check=True)


def package(exe, include_rooms=False, projections=False):
    path = out / "era-2780-windows.zip"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED, compresslevel=4) as archive:

        def add(src, name):
            archive.write(src, "Era-2780/" + name)

        def note(name, value, encoding="ascii"):
            archive.writestr(
                "Era-2780/" + name, value.replace("\n", "\r\n").encode(encoding)
            )

        add(exe, CLIENT)
        add(ROOT / "docs/voxel-studio/era.html", "era.html")
        extra = ""
        if include_rooms:
            add(ROOT / "docs/voxel-studio/rooms.html", "rooms.html")
            extra = """
Сравните новые планы воздуха в rooms.html. В каждой папке проекта
b-rooms и c-rooms открывают вариант 04 с отфильтрованными полостями.
Суффикс -damage показывает сохранение после повреждений, -move показывает
движение или поворот. Исходные b и c оставлены для сравнения.
"""
        if projections:
            add(ROOT / "docs/voxel-studio/projection.html", "projection.html")
            extra += """
Откройте projection.html для сравнения пяти способов восстановления формы.
В каждой папке проекта p1 — исходная форма с полостями, p2 — грани,
p3 — дополнительная глубина, p4 — совмещение, p5 — с силуэтом концепта.
Для p5 есть отдельные файлы -damage и -move (для подвижных проектов).
"""
        note("README.txt", INFO + extra, "utf-8-sig")
        note("play.cmd", '@echo off\ncall "%~dp0.\\01-lyra\\together.cmd"\n')
        for index, name in enumerate(SIZES, 1):
            folder = f"{index:02}-{name}/"

            def launch(src, cmd, zoom, folder=folder):
                filename = cmd + src.suffix
                add(src, folder + filename)
                mode = "--range" if src.suffix == ".ron" else "--load"
                note(
                    folder + cmd + ".cmd",
                    '@echo off\nsetlocal\ncd /d "%~dp0" || exit /b 1\n'
                    + f"..\\{CLIENT} {mode} {filename} --zoom {zoom} "
                    + "--paused --skip-menu --view exposed --fps-limit 200 "
                    + "--compute-workers 2 --physics-workers 2 --nav-workers 2 --realtime\n",
                )

            if projections:
                from projection import directory, modes

                for index2, mode in enumerate(modes, 1):
                    launch(
                        directory / (name + "-" + mode + ".ron"),
                        f"p{index2}",
                        ZOOM[name],
                    )
                for state in ["damage"] + ([] if name == "spire" else ["move"]):
                    launch(
                        directory / (name + "-oblique-" + state + ".bin"),
                        "p5-" + state,
                        ZOOM[name],
                    )
            launch(out / (name + ".ron"), "together", GROUP[name])
            for v in "abc":
                key = name + v
                launch(out / (key + ".ron"), v, ZOOM[name])
                if name != "spire":
                    launch(out / key / "start.bin", v + "-move", ZOOM[name])
                if name == "link":
                    launch(out / key / "bend.bin", v + "-bend", ZOOM[name])
                launch(damage(name, key), v + "-damage", ZOOM[name])
                if include_rooms and v in "bc":
                    prefix = out / "rooms" / (key + "-rooms")
                    launch(prefix.with_suffix(".ron"), v + "-rooms", ZOOM[name])
                    for phase in ["damage"] + ([] if name == "spire" else ["move"]):
                        launch(
                            prefix.with_name(prefix.name + "-" + phase + ".bin"),
                            v + "-rooms-" + phase,
                            ZOOM[name],
                        )
    with zipfile.ZipFile(path) as archive:
        if archive.testzip() is not None:
            raise ValueError("archive integrity check failed")
    print(path, path.stat().st_size)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--damage", action="store_true")
    parser.add_argument("--capture", action="store_true")
    parser.add_argument("--include-projections", action="store_true")
    parser.add_argument("--include-rooms", action="store_true")
    parser.add_argument("--package", action="store_true")
    parser.add_argument("--exe", type=Path, default=out / CLIENT)
    args = parser.parse_args()
    if not (args.capture or args.package or args.damage):
        parser.error("select an operation")
    if args.damage:
        check_damage()
    if args.capture:
        frames(args.exe.resolve(strict=True))
    if args.package:
        package(
            args.exe.resolve(strict=True), args.include_rooms, args.include_projections
        )
