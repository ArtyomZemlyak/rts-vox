"""Assemble the main Windows client, a playable roster and the offline GLB tool.

The package is made from a whitelist in a NEW directory so it cannot contain a
user's live games, developer caches, credentials, or files from a previous build.
"""

import argparse
import hashlib
import json
import shutil
import zipfile
from pathlib import Path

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


def launcher(path, options, *, nested=False):
    fleet_import.write_launcher(path, options, int(nested))


def build(out, binary, grid=None):
    report = json.loads((FLEET / "series/report.json").read_bytes())
    if set(CAMERAS) != set(report).union(DRIVES):
        raise ValueError("Gallery is out of sync with the game catalogue")
    out.mkdir(parents=True, exist_ok=False)

    def copy(src, dest=None):
        target = out / (dest or src.relative_to(ROOT))
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, target)

    copy(binary, "RTS-VOX.exe")
    if grid is not None:
        import fleet_gallery

        fleet_gallery.build(grid, out / "Gallery.html")
    copy(ROOT / "docs/voxel-studio/glb.md", "GLB.txt")
    for path in sorted((ROOT / "data").glob("range-*.ron")):
        copy(path)
    for kind in DRIVES:
        original = ROOT / "data/asset-studio" / kind.lower()
        for name in ("model.vxp", "scene.ron"):
            copy(original / name)
        for name in ("model.glb", "model.vxp", "scene.ron", "binding.json"):
            copy(FLEET / kind.lower() / name)
    for name in report:
        copy(FLEET / "registered" / (name + ".glb"))
    copy(FLEET / "series/report.json")
    for script in ("mesh_to_studio.py", "studio_contact.py", "fleet_import.py"):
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
    write(out / "scenes/Line32.ron", line_battle())
    launcher(
        out / "07-Line32.cmd",
        "--skip-menu --start-battle --range scenes/Line32.ron --view exposed --zoom 9.6",
    )
    write(out / "scenes/Wreck.ron", wreck_demo())
    launcher(
        out / "08-Wreck.cmd",
        "--skip-menu --start-battle --range scenes/Wreck.ron --view exposed --zoom 1.02",
    )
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
        write(out / scene, text)
        target = "Gallery/" + name if name in CAMERAS else f"{i:02}-{name}"
        options = f"--skip-menu --range {scene} --view exposed --zoom {zoom}"
        if name in ("Battle", "Mirror"):
            options += " --start-battle"
        launcher(out / (target + ".cmd"), options, nested=name in CAMERAS)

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
    note = "Gallery.html  Вращение всех моделей и разрезы в браузере с WebGL 2.\n"
    readme = (
        README.replace("Gallery       ", note + "Gallery       ") if grid is not None else README
    )
    write(out / "README.txt", readme, "utf-8-sig")
    checks = []
    for path in sorted(out.rglob("*")):
        if path.is_file():
            with path.open("rb") as stream:
                sha = hashlib.file_digest(stream, "sha256").hexdigest()
            checks.append(f"{sha}  {path.relative_to(out).as_posix()}")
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument(
        "--grid", type=Path, help="studio-volume --fleet directory for Gallery.html"
    )
    parser.add_argument(
        "--out", type=Path, required=True, help="New directory for the portable game"
    )
    parser.add_argument("--zip", action="store_true", help="Also write a ZIP beside the directory")
    args = parser.parse_args()
    if not args.binary.is_file():
        parser.error("build the release blast executable first")
    if args.out.exists() or (args.zip and args.out.with_name(args.out.name + ".zip").exists()):
        parser.error("choose a new destination")
    build(args.out, args.binary, args.grid)
    if args.zip:
        archive(args.out)


if __name__ == "__main__":
    main()
