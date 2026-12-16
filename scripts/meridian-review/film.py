"""Record the actual native player, then edit its 20 Hz frame sequences into a review reel.

Use the output as --media for build.py. The optional recording pass never
uses the browser viewer. Captions and a HUD crop are applied only in the film.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from native import COMMON, ROOT, background, digest, model_digest, native_files, read

# fixture, frames (0 = paused native screen), model, overlay, cell mm, camera zoom
SHOTS = {
    "hero": ("intact", 0, "mesh", 0, 200, 1.18),
    "grid": ("intact", 0, "mesh", 1, 200, 1.18),
    "physical": ("intact", 0, "voxels", 0, 200, 1.18),
    "dense": ("intact", 0, "mesh", 1, 100, 1.18),
    "fine": ("intact", 0, "mesh", 0, 100, 1.18),
    "dent": ("dent", 0, "mesh", 0, 200, 1.18),
    "breach": ("breach", 0, "mesh", 0, 200, 1.18),
    "rim": ("rim", 0, "mesh", 0, 200, 1.18),
    "rim-grid": ("rim", 0, "mesh", 1, 200, 1.18),
    "fine-rim": ("rim", 0, "mesh", 0, 100, 1.18),
    "moved": ("rim-moved", 0, "mesh", 1, 200, 1.18),
    "split": ("split", 0, "mesh", 0, 200, 1.18),
    "wreck": ("remains", 0, "mesh", 0, 200, 1.46),
    "fleet": ("battle", 0, "mesh", 0, 200, 0.55),
    "impact": ("rim-start", 52, "mesh", 0, 200, 1.18),
    "drive": ("rim-drive", 33, "mesh", 0, 200, 1.18),
    "overlay": ("rim-drive", 33, "mesh", 1, 200, 1.18),
    "crash": ("collision", 56, "mesh", 0, 200, 0.55),
    "break": ("wreck-start", 78, "mesh", 0, 200, 1.46),
}

STILLS = [
    ("hero", "Полная модель. Видны спицы, ступицы и светящиеся вставки."),
    ("physical", "Тот же ракурс по F3. Физические ячейки с ребром 20 см."),
    ("grid", "F4 показывает границы корпуса и четырёх подвижных колёс."),
    ("dense", "Сетка с ребром 10 см точнее повторяет спицы и просветы."),
    ("rim-grid", "После удара на переднем колесе осталось 344 ячейки из 438."),
    ("moved", "После проезда вырыв повернулся вместе с колесом."),
    ("split", "Рама раскололась на части. В разрыве видна внутренняя конструкция."),
    ("wreck", "Остывший остов. Арки и обломки сделаны из той же модели."),
]

# A zero length means play the native sequence at its original 20 Hz.
REEL = [
    ("hero", 40, "Меридиан", "Исходная 3D-модель  /  четыре независимых колеса"),
    ("grid", 39, "Физика 20 см", "6 896 ячеек  /  голубой корпус, оранжевые колёса"),
    ("physical", 34, "Только воксели", "По этим ячейкам игра проверяет контакт"),
    ("dense", 39, "Физика 10 см", "50 022 ячейки  /  та же видимая модель"),
    ("breach", 38, "Локальный скол", "Выбито 13 ячеек колеса, ещё 30 получили вмятины"),
    ("impact", 0, "Отрыв обода", "Переднее левое колесо  /  высота удара 20 см"),
    ("rim-grid", 35, "После удара", "Отделилось 94 ячейки из 438  /  вырыв у земли"),
    ("drive", 0, "Проезд", "Повреждение вращается вместе с колесом"),
    ("overlay", 0, "Повтор с сеткой", "Тот же проезд  /  видны границы уцелевших ячеек"),
    ("crash", 0, "Столкновение", "Восемь роверов  /  контроль на игровом полигоне"),
    ("break", 0, "Разрушение", "Корпус распадается на отдельные подвижные части"),
    ("wreck", 38, "Остов", "Сохраняются исходная форма и места разрывов"),
]


def frame(folder, name, n=0):
    return folder / name / f"{n:04d}.png"


def record(game, folder, name, settings=None):
    fixture, count, model, grid, mm, zoom = settings or SHOTS[name]
    sub, model_file = native_files(mm, fixture)
    env = os.environ.copy()
    env.update(
        RTS_VOX_MODEL_PACK=model_file,
        RTS_VOX_MODEL=model,
        RTS_VOX_MODEL_ATLAS="on",
        RTS_VOX_GRID=str(grid),
        RAYON_NUM_THREADS="1",
    )
    destination = folder / name
    destination.mkdir(parents=True, exist_ok=False)
    evidence = {
        "scene": name,
        "settings": [fixture, mm, zoom, model, grid, count],
        "build": digest(game / "RTS-VOX.exe"),
        "fixture": digest(game / sub / (fixture + ".bin")),
        "model": model_digest(game, model_file),
    }
    argv = [
        str(game / "RTS-VOX.exe"),
        "--load",
        f"{sub}/{fixture}.bin",
        "--view",
        "map" if fixture in ("collision", "battle", "convoy") else "exposed",
        "--zoom",
        str(zoom),
        *(v for v in COMMON.replace("1600,1000", "1920,1200").split() if v != "--realtime"),
        "--profile-background",
        "--capture" if count else "--shots",
        str(destination),
        "--frames",
        str(count + 1 if count else 3),
    ]
    if not count:
        argv.append("--paused")
    logfile = destination / "capture.log"
    with logfile.open("wb") as stream:
        subprocess.run(
            argv,
            cwd=game,
            env=env,
            stdout=stream,
            stderr=subprocess.STDOUT,
            startupinfo=background(),
            timeout=170,
            check=True,
        )
    text = logfile.read_text(encoding="utf-8", errors="replace")
    if any(t in text for t in ("panicked", "Validation Error", "ERROR ", "shader failed")):
        raise RuntimeError(f"Native errors in {logfile}")
    indices = range(1, count + 1) if count else [0]
    if not all(frame(folder, name, n).exists() for n in indices):
        raise RuntimeError(f"Capture missing frames, see {logfile}")
    files = (
        [frame(folder, name, i) for i in sorted({1, count // 2, count})]
        if count
        else [frame(folder, name)]
    )
    subprocess.run(
        [
            sys.executable,
            str(ROOT / "scripts/image-preview.py"),
            *map(str, files),
            "--max-dimension",
            "920",
        ],
        check=True,
        stdout=subprocess.DEVNULL,
    )
    (destination / "input.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
    print("Recorded", name, count or 1, flush=True)


def ffmpeg(cwd, args):
    subprocess.run(
        ["ffmpeg", "-v", "error", "-nostdin", "-y", "-threads", "2", "-filter_threads", "1", *args],
        cwd=cwd,
        check=True,
        timeout=240,
    )


def assemble(folder, out, fonts):
    out.mkdir(parents=True, exist_ok=True)
    captures = []
    for scene in sorted({s[0] for s in STILLS + REEL}):
        source = read(folder / scene / "input.json")
        fixture, count, model, grid, mm, zoom = SHOTS[scene]
        if source["scene"] != scene or source["settings"] != [
            fixture,
            mm,
            zoom,
            model,
            grid,
            count,
        ]:
            raise ValueError(f"Re-record {scene} with the current settings")
        captures.append(source)
    if len({s["build"] for s in captures}) != 1:
        raise ValueError("Mixed native executables in the recording")
    (out / "captures.json").write_text(json.dumps(captures, indent=2), encoding="utf-8")
    stills = []
    for name, caption in STILLS:
        source = frame(folder, name)
        subprocess.run(
            [
                sys.executable,
                str(ROOT / "scripts/image-preview.py"),
                str(source),
                "--max-dimension",
                "1600",
                "--quality",
                "2",
            ],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        file = name + ".jpg"
        shutil.copyfile(source.with_suffix(".preview.jpg"), out / file)
        stills.append({"file": file, "caption": caption})
    (out / "shots.json").write_text(
        json.dumps(stills, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    with tempfile.TemporaryDirectory(dir=out) as name:
        work = Path(name)
        # Relative paths avoid the drive-colon ambiguity in FFmpeg filter expressions.
        for font in ["segoeui.ttf", "seguisb.ttf", "consola.ttf"]:
            shutil.copyfile(fonts / font, work / font)
        entries = []
        total = 0
        for i, (tag, hold, title, body) in enumerate(REEL, 1):
            file = f"clip-{i:02}.mp4"
            count = hold or SHOTS[tag][1]
            total += count
            (work / "title.txt").write_text(title, encoding="utf-8")
            (work / "body.txt").write_text(body, encoding="utf-8")
            start = str(frame(folder, tag) if hold else folder / tag / "%04d.png")
            source = ["-loop", "1"] if hold else ["-start_number", "1"]
            vf = (
                "crop=1600:900:160:100,pad=1600:1000:0:0:color=0x101923,"
                "drawbox=x=0:y=900:w=iw:h=3:color=0x27424c:t=fill,"
                f"drawbox=x=0:y=900:w={round(1600 * i / len(REEL))}:h=3:color=0x72e2ef:t=fill,"
                f"drawtext=fontfile=consola.ttf:text='{i:02d}/{len(REEL):02d}':fontcolor=0x72e2ef:fontsize=24:x=36:y=942,"
                "drawtext=fontfile=seguisb.ttf:textfile=title.txt:fontcolor=white:fontsize=30:x=149:y=934,"
                "drawtext=fontfile=segoeui.ttf:textfile=body.txt:fontcolor=0xcedeeb:fontsize=28:x=w-tw-38:y=936"
            )
            ffmpeg(
                work,
                [
                    *source,
                    "-framerate",
                    "20",
                    "-i",
                    start,
                    "-vf",
                    vf,
                    "-frames:v",
                    str(count),
                    "-c:v",
                    "libx264",
                    "-preset",
                    "fast",
                    "-crf",
                    "16",
                    "-pix_fmt",
                    "yuv420p",
                    "-threads",
                    "2",
                    "-g",
                    "40",
                    "-an",
                    file,
                ],
            )
            entries.append("file " + file)
        (work / "list.txt").write_text("\n".join(entries) + "\n", encoding="ascii")
        movie = out / "meridian.mp4"
        ffmpeg(
            work,
            ["-f", "concat", "-i", "list.txt", "-c", "copy", "-movflags", "+faststart", str(movie)],
        )
        # Decode the entire movie and verify the exact frame count.
        ffmpeg(
            work,
            [
                "-xerror",
                "-i",
                str(movie),
                "-progress",
                "stats.txt",
                "-threads",
                "2",
                "-f",
                "null",
                "-",
            ],
        )
        counts = [
            int(s.split("=")[1])
            for s in (work / "stats.txt").read_text().splitlines()
            if s.startswith("frame=")
        ]
        if counts[-1] != total:
            raise RuntimeError(f"Expected {total} frames, decoded {counts[-1]}")
        print("Checked", movie, total, "frames", total / 20, "s", movie.stat().st_size, "bytes")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("game", type=Path)
    parser.add_argument("raw", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--record", nargs="*", choices=sorted(SHOTS))
    parser.add_argument("--fonts", type=Path, default=Path("C:/Windows/Fonts"))
    args = parser.parse_args()
    if args.record is not None:
        for name in args.record or SHOTS:
            record(args.game.resolve(), args.raw.resolve(), name)
    if args.out:
        assemble(args.raw.resolve(), args.out.resolve(), args.fonts)
    elif args.record is None:
        parser.error("Pass --record, --out, or both")


if __name__ == "__main__":
    main()
