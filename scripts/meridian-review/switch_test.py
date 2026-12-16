"""Exercise hot switches inside our own background instance of blast-candidate."""

import argparse
import ctypes
import json
import os
import subprocess as sub
import time
from ctypes import wintypes as W
from pathlib import Path

from native import background, digest, model_digest, native_files

user = ctypes.WinDLL("user32", use_last_error=True)
cb = ctypes.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)
user.EnumWindows.argtypes = (cb, W.LPARAM)
user.GetWindowThreadProcessId.argtypes = (W.HWND, ctypes.POINTER(W.DWORD))
user.GetWindowTextW.argtypes = (W.HWND, W.LPWSTR, ctypes.c_int)
user.PostMessageW.argtypes = (W.HWND, W.UINT, W.WPARAM, W.LPARAM)


def windows(pid):
    choices = []

    @cb
    def add(hwnd, ctx):
        proc = W.DWORD()
        user.GetWindowThreadProcessId(hwnd, ctypes.byref(proc))
        if proc.value == pid:
            title = ctypes.create_unicode_buffer(255)
            user.GetWindowTextW(hwnd, title, 255)
            client = W.RECT()
            if (
                title.value.startswith("RTS VOX")
                and user.GetClientRect(W.HWND(hwnd), ctypes.byref(client))
                and client.right > 300
                and client.bottom > 200
            ):
                choices.append((hwnd, title.value))
        return True

    user.EnumWindows(add, 0)
    return choices


def send(hwnd, pid, code, up):
    proc = W.DWORD()
    user.GetWindowThreadProcessId(hwnd, ctypes.byref(proc))
    if proc.value != pid or code not in (0x72, 0x73):
        raise RuntimeError("Only F3 and F4 in the test window are permitted")
    scan = user.MapVirtualKeyW(code, 0)
    if not user.PostMessageW(
        hwnd, 257 if up else 256, code, (scan << 16) | 1 | (0xC0000000 if up else 0)
    ):
        raise ctypes.WinError(ctypes.get_last_error())


def record(game, fixture, output, mode):
    root = Path(game).resolve()
    out = Path(output).resolve()
    out.mkdir(parents=True, exist_ok=False)
    folder, model = native_files(200, fixture)
    argv = [
        str(root / "RTS-VOX.exe"),
        "--load",
        folder + "/" + fixture + ".bin",
        "--view",
        "map" if fixture in ("convoy", "column", "traffic") else "exposed",
        "--zoom",
        "0.44"
        if fixture in ("convoy", "column", "traffic")
        else ("2.55" if fixture == "showcase" or fixture.startswith("cascade-") else "1.45"),
        "--skip-menu",
        "--compute-workers",
        "2",
        "--physics-workers",
        "2",
        "--nav-workers",
        "2",
        "--fps-limit",
        "12",
        "--window",
        "1000,628",
        "--profile-background",
        "--capture",
        str(out),
        "--frames",
        "59",
    ]
    env = os.environ.copy()
    env.update(
        RTS_VOX_MODEL_PACK=model,
        RTS_VOX_MODEL_ATLAS="on",
        RTS_VOX_MODEL="mesh" if mode == "live" else mode,
        RTS_VOX_GRID="0",
        RAYON_NUM_THREADS="1",
    )
    keys = {7: 0x72, 23: 0x72, 37: 0x73, 47: 0x73} if mode == "live" else {}
    events = []
    t = time.monotonic()
    with (
        (out / "game.log").open("wb") as stream,
        sub.Popen(
            argv, cwd=root, env=env, stdout=stream, stderr=sub.STDOUT, startupinfo=background()
        ) as p,
    ):
        previous = None
        last = 0
        while p.poll() is None:
            if time.monotonic() - t > 90:
                p.terminate()
                raise RuntimeError("our background capture timed out")
            if keys or previous:
                while (out / f"{last + 1:04d}.png").exists():
                    last += 1
                if previous is not None and last > previous[0] + 1:
                    send(previous[2], p.pid, previous[1], True)
                    previous = None
                if keys and last >= min(keys) and previous is None:
                    hwnd = windows(p.pid)

                    if len(hwnd) != 1:
                        keys.clear()
                        raise RuntimeError(hwnd)
                    key = keys.pop(min(keys))
                    send(hwnd[0][0], p.pid, key, False)
                    events.append((last, key))
                    previous = (last, key, hwnd[0][0])
            time.sleep(0.007)
        if p.returncode:
            raise RuntimeError(f"Native return code {p.returncode}")
    (out / "events.json").write_text(json.dumps(events))

    if len(list(out.glob("*.png"))) != 58:
        raise RuntimeError("Not all frames reached disk")
    if mode == "live" and [v for i, v in events] != [0x72, 0x72, 0x73, 0x73]:
        raise RuntimeError("Missed events")
    folder, models = native_files(200, fixture)
    return {
        "scene": fixture,
        "mode": mode,
        "events": events,
        "build": digest(root / "RTS-VOX.exe"),
        "fixture": digest(root / folder / (fixture + ".bin")),
        "model": model_digest(root, models),
    }


def luma(folder):
    stream = sub.check_output(
        [
            "ffmpeg",
            "-v",
            "error",
            "-nostdin",
            "-threads",
            "2",
            "-filter_threads",
            "1",
            "-start_number",
            "7",
            "-i",
            str(folder / "%04d.png"),
            "-frames:v",
            "26",
            "-pix_fmt",
            "gray",
            "-f",
            "rawvideo",
            "-",
        ]
    )
    size = 1000 * 628
    if len(stream) != 26 * size:
        raise ValueError(f"{folder} incomplete")
    return [stream[i * size : (i + 1) * size] for i in range(26)]


def crop(img, x0, y0, x1, y1):
    return b"".join(img[y * 1000 + x0 : y * 1000 + x1] for y in range(y0, y1))


def compare(folders):
    frames, meshes, voxels = map(luma, folders)
    result = []
    for step, (frame, mesh, vox) in enumerate(zip(frames, meshes, voxels), 7):
        a, b = (crop(j, 847, 86, 973, 110) for j in (frame, mesh))
        badge = sum(1 for x, y in zip(a, b) if abs(x - y) > 26)
        a, b, c = (crop(j, 42, 118, 957, 458) for j in (frame, mesh, vox))
        dif = sum(1 for x, y in zip(b, c) if abs(x - y) > 12)
        exact = "3D" if a == b else ("F3" if a == c else "partial")
        result.append({"frame": step, "label": badge, "mode": exact, "contrast": dif})
    # No mixed frame, no untested silent input, no false badge. A button can be
    # delivered between different submissions depending on the graphics card.
    if min(row["contrast"] for row in result) < 500:
        raise AssertionError("no distinguishable views")
    first = next(r for r in result if r["label"] > 550)
    if first["mode"] != "F3":
        raise AssertionError(f"badge is ahead of the geometry at {first}")
    import itertools

    spans = [(k, len(list(g))) for k, g in itertools.groupby(result, key=lambda r: r["mode"])]
    if [v for v, n in spans] != ["3D", "F3", "3D"]:
        raise AssertionError(f"partial/absent view swap {spans}")
    if first["frame"] != 7 + spans[0][1]:
        raise AssertionError(f"badge delivered late {first}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("game", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument(
        "--cases",
        nargs="+",
        default=[
            "showcase",
            "rim",
            "iris-moving-remains",
            "fumarole-moving-remains",
            "convoy",
            "cascade-remains",
            "column",
            "cascade-start",
        ],
    )
    args = parser.parse_args()
    args.out.mkdir(exist_ok=True, parents=True)
    evidence = {}
    for scene in args.cases:
        if not scene.replace("-", "").isalnum():
            parser.error("Pass a plain fixture name")
        folders = []
        recordings = []
        for mode in ("live", "mesh", "voxels"):
            folder = args.out / (scene + "-" + mode)
            folders.append(folder)
            recordings.append(record(args.game, scene, folder, mode))
        result = compare(folders)
        evidence[scene] = {"records": recordings, "frames": result}
        (args.out / "switches.json").write_text(json.dumps(evidence, indent=2), encoding="utf-8")
        print(scene, len(result), "frames match their direct launches", flush=True)


if __name__ == "__main__":
    main()
