#!/usr/bin/env python3
"""Native paired mesh/cell recordings. Both halves share a frame clock and a decoder.

The application writes a lossless PNG per simulation tick. Each moving chapter
also captures the exact *before* state from the same paused save. No generated
intermediate views, no AI interpolation and no simulation in the viewer.
"""

import argparse
import csv
import json
import shutil
import tempfile
from pathlib import Path

from film import ffmpeg, frame, record
from native import digest, model_digest, native_files, read

FPS = 20
RIGS = ("iris", "fumarole", "meridian")
TITLES = {"iris": "Ирис", "fumarole": "Фумарола", "meridian": "Меридиан"}
MODES = ("mesh", "voxels")
# One centred 16:9 image per mode. Keep the same pixels in the poses, clips and film.
CROP = "crop=1536:864:192:136,scale=1440:810:flags=lanczos"
CASES = {
    # scenario, live ticks, game camera zoom
    "iris": {
        "still": ("iris-intact", 0, 1.49),
        "move": ("iris-turn", 64, 1.54),
        "hit": ("iris-tear-start", 52, 1.51),
        "break": ("iris-moving-wreck-start", 76, 1.61),
        "rest": ("iris-moving-remains", 0, 1.61),
    },
    "fumarole": {
        "still": ("fumarole-intact", 0, 1.29),
        "move": ("fumarole-turn", 64, 1.42),
        "hit": ("fumarole-tear-start", 52, 1.31),
        "break": ("fumarole-moving-wreck-start", 76, 1.50),
        "rest": ("fumarole-moving-remains", 0, 1.50),
    },
    "meridian": {
        "still": ("intact", 0, 1.36),
        "move": ("meridian-drive", 33, 1.40),
        "hit": ("rim-start", 52, 1.36),
        "break": ("meridian-moving-wreck-start", 76, 1.45),
        "rest": ("meridian-moving-remains", 0, 1.45),
        "low": ("rim", 0, 1.36),
        "high": ("upper", 0, 1.36),
        "dent": ("meridian-edge", 0, 1.36),
        "roll": ("meridian-rolled", 0, 1.36),
    },
}
STAGES = {f"{rig}-{stage}": row for rig in RIGS for stage, row in CASES[rig].items()}


def sources():
    """Name, settings. Each 0..n pair shares a persistent world and pack."""
    for name, (fixture, ticks, zoom) in STAGES.items():
        for mode in MODES:
            for n in [0, ticks] if ticks else [0]:
                key = name + "-" + mode + ("-run" if n else "")
                yield key, (fixture, n, mode, 0, 200, zoom)


def checked_input(game, raw, key, settings, cache):
    fixture, ticks, mode, grid, mm, zoom = settings
    folder, models = native_files(mm, fixture)
    saved = read(raw / key / "input.json")
    paths = [game / "RTS-VOX.exe", game / folder / (fixture + ".bin")]
    for path in paths:
        if path not in cache:
            cache[path] = digest(path)
    if saved != {
        "scene": key,
        "settings": [fixture, mm, zoom, mode, grid, ticks],
        "build": cache[paths[0]],
        "fixture": cache[paths[1]],
        "model": model_digest(game, models, cache),
    }:
        raise ValueError(f"{key} was recorded from other settings or files")
    for step in range(1, ticks + 1) if ticks else [0]:
        path = frame(raw, key, step)
        if not path.is_file() or path.stat().st_size == 0:
            raise ValueError(f"Missing native frame {path}")
    return saved


def capture(game, raw, selected):
    cache = {}
    for key, settings in sources():
        if selected and not any(key.startswith(prefix + "-") for prefix in selected):
            continue
        if not (raw / key / "input.json").is_file():
            record(game, raw, key, settings)
        checked_input(game, raw, key, settings, cache)


def encode_pair(raw, out, name):
    """Use a single video for both views so dragging the wipe never causes drift."""
    _, ticks, _ = STAGES[name]
    dest = name + (".mp4" if ticks else ".jpg")
    inputs = []
    filters = []
    streams = []
    for mode in MODES:
        key = name + "-" + mode
        stream = len(streams)
        inputs += ["-framerate", str(FPS), "-i", str(frame(raw, key))]
        filters.append(f"[{stream}:v]{CROP},format=yuv420p[s{stream}]")
        streams.append(f"s{stream}")
        if ticks:
            inputs += [
                "-threads",
                "2",
                "-framerate",
                str(FPS),
                "-start_number",
                "1",
                "-i",
                str(raw / (key + "-run") / "%04d.png"),
            ]
            filters.append(f"[{stream + 1}:v]{CROP},format=yuv420p[r{stream}]")
            filters.append(f"[s{stream}][r{stream}]concat=n=2:v=1:a=0[v{stream}]")
            streams[-1] = f"v{stream}"
            streams.append(None)
    links = "".join(f"[{s}]" for s in streams if s)
    filters.append(links + "hstack=inputs=2:shortest=1,settb=expr=1/20,setpts=N[out]")
    if ticks:
        codec = [
            "-r",
            str(FPS),
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-crf",
            "15",
            "-g",
            "12",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ]
    else:
        codec = ["-q:v", "2", "-pix_fmt", "yuvj444p", "-update", "1"]
    ffmpeg(
        out,
        [
            *inputs,
            "-filter_complex_threads",
            "1",
            "-filter_complex",
            ";".join(filters),
            "-map",
            "[out]",
            "-an",
            "-frames:v",
            str(ticks + 1),
            *codec,
            "-threads",
            "2",
            dest,
        ],
    )
    return {"file": dest, "ticks": ticks, "sha256": digest(out / dest)}


def verify_movie(movie, expected):
    with tempfile.TemporaryDirectory(dir=movie.parent) as temp:
        work = Path(temp)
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
            int(line.split("=")[1])
            for line in (work / "stats.txt").read_text().splitlines()
            if line.startswith("frame=")
        ]
        if not counts or counts[-1] != expected:
            raise ValueError(f"{movie} has {counts[-1:]}, expected {expected} frames")


def wipe_chapter(work, media, tag, duration, number, label, caption):
    title = TITLES[tag.partition("-")[0]]
    (work / "title.txt").write_text(title + "   /   " + label, encoding="utf-8")
    (work / "body.txt").write_text(caption, encoding="utf-8")
    ticks = STAGES[tag][1]
    source = (
        ["-i", str(media / (tag + ".mp4"))]
        if ticks
        else ["-loop", "1", "-framerate", str(FPS), "-i", str(media / (tag + ".jpg"))]
    )
    # Reveal the right part of the second camera in place. Move the crop
    # and its destination by exactly the same even number of pixels.
    amount = 0.53 if tag.endswith(("-hit", "-break")) else 1.0
    sweep = f"max(0,min(1,(t*{FPS}/{duration}-0.15)/0.70))"
    x = f"2*floor(720*(1-{amount}*sin(PI*{sweep})*sin(PI*{sweep})))"
    before = max(0, duration - ticks - 1) if ticks else 0
    graph = (
        f"[0:v]fps=20,format=yuv420p,tpad=start={before}:start_mode=clone,split=2[a][b];"
        "[a]crop=1440:810:0:0[model];"
        f"[b]crop=1440:810:1440:0,pad=2880:810:0:0,crop=1440:810:'{x}':0,"
        "drawbox=x=0:y=0:w=3:h=810:color=0xc4f0e2:t=fill[grid];"
        f"[model][grid]overlay=x='{x}':y=0:eval=frame,"
        "pad=1440:900:0:0:color=0x101e23,"
        "drawbox=x=0:y=810:w=iw:h=3:color=0x294449:t=fill,"
        f"drawbox=x=0:y=810:w={round(1440 * number / 15)}:h=3:color=0x9fe0cd:t=fill,"
        f"drawtext=fontfile=consola.ttf:text='{number:02d}/15':fontcolor=0x9fe0cd:fontsize=23:x=28:y=846,"
        "drawtext=fontfile=seguisb.ttf:textfile=title.txt:fontcolor=white:fontsize=28:x=122:y=838,"
        "drawtext=fontfile=segoeui.ttf:textfile=body.txt:fontcolor=0xc6d8d9:fontsize=25:x=w-tw-31:y=840[out]"
    )
    name = f"part-{number:02}.mp4"
    ffmpeg(
        work,
        [
            *source,
            "-filter_complex_threads",
            "1",
            "-filter_complex",
            graph,
            "-map",
            "[out]",
            "-frames:v",
            str(duration),
            "-an",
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
            name,
        ],
    )
    return name


def inventory(game, rig, state):
    with (game / "source/physics" / rig / (state + ".csv")).open(
        newline="", encoding="utf-8"
    ) as file:
        rows = list(csv.DictReader(file))
    if (
        not rows
        or len({p["id"] for p in rows}) != len(rows)
        or any(int(p["count"]) <= 0 for p in rows)
    ):
        raise ValueError(f"Invalid {rig}/{state} inventory")
    return len(rows), sum(int(p["count"]) for p in rows), all(p["settled"] == "true" for p in rows)


def overview(out, fonts, game):
    def rest(rig):
        parts, cells, settled = inventory(game, rig, "moving-remains")
        if not settled or cells != read(game / "data/asset-studio" / rig / "binding.json")["cells"]:
            raise ValueError(f"Incomplete moving-wreck inventory for {rig}")
        return f"Ячеек {cells:,}  /  Обломков {parts}".replace(",", " ")

    captions = {
        "iris": [
            "Четыре опоры  /  13 групп",
            "Поворот и перенос ноги",
            "Удар по голени",
            "Разрушение на ходу",
            rest("iris"),
        ],
        "fumarole": [
            "Четыре гусеницы  /  два корпуса",
            "Поворот вокруг шарнира",
            "Удар по задней тележке",
            "Разрыв переднего корпуса",
            rest("fumarole"),
        ],
        "meridian": [
            "Четыре колеса  /  пять групп",
            "Скол внизу поднимается с колесом",
            "Удар по ободу на высоте 20 см",
            "Разрушение на ходу",
            rest("meridian"),
        ],
    }
    with tempfile.TemporaryDirectory(dir=out) as temp:
        work = Path(temp)
        for font in ["segoeui.ttf", "seguisb.ttf", "consola.ttf"]:
            shutil.copyfile(fonts / font, work / font)
        entries = []
        total = 0
        for rig in RIGS:
            for (stage, (_, ticks, _)), text, label, hold in zip(
                CASES[rig].items(),
                captions[rig],
                ["3D и F3", "Движение", "Попадание", "Разрушение", "Остов"],
                [46, 4, 10, 10, 39],
            ):
                tag = rig + "-" + stage
                duration = ticks + 1 + hold
                name = wipe_chapter(work, out, tag, duration, len(entries) + 1, label, text)
                entries.append("file " + name)
                total += duration
        (work / "chapters.txt").write_text("\n".join(entries) + "\n", encoding="ascii")
        movie = out / "foundry.mp4"
        ffmpeg(
            work,
            [
                "-f",
                "concat",
                "-i",
                "chapters.txt",
                "-c",
                "copy",
                "-movflags",
                "+faststart",
                str(movie),
            ],
        )
        verify_movie(movie, total)
        print("Verified", total, "frames", total / FPS, "s", flush=True)
        return {"file": movie.name, "frames": total, "sha256": digest(movie)}


def assemble(game, raw, out, fonts, only_movie=False):
    out.mkdir(parents=True, exist_ok=True)
    cache = {}
    rows = [checked_input(game, raw, key, settings, cache) for key, settings in sources()]
    if only_movie:
        index = read(out / "field.json")
        if rows != index["inputs"]:
            raise ValueError("Stale field recordings")
        for item in index["stages"].values():
            if digest(out / item["file"]) != item["sha256"]:
                raise ValueError("Stale clip")
    else:
        stages = {}
        for tag in STAGES:
            stages[tag] = encode_pair(raw, out, tag)
            item = stages[tag]
            if item["ticks"]:
                verify_movie(out / item["file"], item["ticks"] + 1)
            print("Paired", tag, flush=True)
        index = {"fps": FPS, "inputs": rows, "stages": stages}
        (out / "field.json").write_text(json.dumps(index, indent=2), encoding="utf-8")
    index["film"] = overview(out, fonts, game)
    (out / "field.json").write_text(json.dumps(index, indent=2), encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("game", type=Path)
    parser.add_argument("raw", type=Path)
    parser.add_argument("--record", nargs="*", help="Capture all stages or a subset")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--fonts", type=Path, default=Path("C:/Windows/Fonts"))
    parser.add_argument("--only-movie", action="store_true")
    args = parser.parse_args()
    if args.record is not None:
        if set(args.record).difference(RIGS).difference(STAGES):
            parser.error("Unknown recording name")
        capture(args.game.resolve(), args.raw.resolve(), args.record)
    if args.out:
        assemble(
            args.game.resolve(),
            args.raw.resolve(),
            args.out.resolve(),
            args.fonts.resolve(),
            args.only_movie,
        )
    elif args.record is None:
        parser.error("Pass --record or --out")


if __name__ == "__main__":
    main()
