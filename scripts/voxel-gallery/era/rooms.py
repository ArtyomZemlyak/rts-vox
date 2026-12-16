"""Rebuild interior variants from unmodified A/B/C comparison scenes."""

import argparse
import json
import re
import subprocess
import tempfile
from pathlib import Path

from assemble import CHECK, DRIVE, EXE, SIZES, TARGET, out, paths, read, studio, unit

rooms = studio["rooms"]
folder = out / "rooms"
modes = ("base", "direct", "decks", "rooms")


def generate(name, tag):
    key = name + tag
    source = (out / (key + ".ron")).read_text()
    vol = bytes.fromhex(re.search(r'voxels:Some\("([a-f0-9]+)"', source)[1])
    stats = json.loads((out / (key + ".json")).read_text())
    size = stats["grid"]
    masks = unit.read_sheet(paths(name)[0], read, register=size)[1]
    art = paths(name)[0]
    guide = art.with_stem(art.stem + "-rooms")
    planes, quality = rooms.read_rooms(guide, read, size, masks["top"])
    cuts = re.search(r'cuts:"([a-f0-9]+)"', source)[1]
    micro = re.search(r'micro:"([a-f0-9]+)"', source)[1]
    results = {}
    for mode in modes:
        dest = folder / (key + "-" + mode + ".ron")
        if mode == "base":
            body = vol
            summary = rooms.measure(size, vol)
        else:
            body, summary = rooms.refine(
                size,
                vol,
                planes,
                cuts=cuts,
                micro=micro,
                mobility=DRIVE[name],
                method=mode,
            )
        assert all(
            b == a or not b and a & 15 == 1 for a, b in zip(vol, body, strict=True)
        )
        assert summary["closed"] == results.get("base", summary)[
            "closed"
        ] + summary.get("removed", 0)
        scene = source.replace(vol.hex(), body.hex())
        results[mode] = summary
        print(
            key,
            mode,
            *(summary[k] for k in ("closed", "clear3", "clear5", "regions", "largest")),
            flush=True,
        )
        studio["publish"](dest, scene, CHECK)
    results["plans"] = quality
    (folder / (key + ".json")).write_text(json.dumps(results, indent=2))


def exercise(name, tag, mode, folder=folder):
    key = name + tag + "-" + mode
    drives = ["--drive"] if DRIVE[name] else []
    if name == "link":
        drives.append("--drive-mirrored")
    drives.append("--expect-survival" if name == "atlas" else "")
    for flag in drives:
        log = folder / (key + (flag or "-wreck") + ".log")
        with tempfile.TemporaryDirectory(dir=folder) as temp, log.open("wb") as stream:
            target = Path(temp) / "states"
            args = [
                TARGET / "examples" / ("studio-destruction" + EXE),
                folder / (key + ".ron"),
                target,
            ]
            if flag:
                args.append(flag)
            subprocess.run(args, stdout=stream, stderr=subprocess.STDOUT, check=True)
            if flag in ("", "--expect-survival"):
                state = "end.bin" if name == "atlas" else "after-180.bin"
                (folder / (key + "-damage.bin")).write_bytes(
                    (target / state).read_bytes()
                )
            elif flag == "--drive":
                state = "bend.bin" if name == "link" else "move-12.bin"
                (folder / (key + "-move.bin")).write_bytes(
                    (target / state).read_bytes()
                )
        print(key, flag or "wreck", "OK", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--test", action="store_true")
    parser.add_argument("--models", nargs="+", default=list(SIZES), choices=list(SIZES))
    parser.add_argument("--modes", nargs="+", default=list(modes[1:]), choices=modes)
    args = parser.parse_args()
    folder.mkdir(exist_ok=True)
    failed = []
    for name in args.models:
        for tag in "bc":
            for mode in args.modes if args.test else ("build",):
                try:
                    if args.test:
                        exercise(name, tag, mode)
                    else:
                        generate(name, tag)
                except (subprocess.CalledProcessError, ValueError) as err:
                    failed.append(name + tag + "-" + mode)
                    print("FAIL", failed[-1], str(err)[:160], flush=True)
    if failed:
        raise SystemExit("Failed: " + ", ".join(failed))
