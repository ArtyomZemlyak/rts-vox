"""Record actual camera paths or combat ticks from the native renderer.

All frames come from the game. FFmpeg only encodes and decodes the fixed
sequence, with no interpolation. Neither mode is a performance benchmark.
"""
import argparse
from hashlib import sha256
import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

if __package__:
    from .world_capture import EXE, ROOT, capture_scene, png_size
    from .range_views import EVENTS, VIEWS
else:
    from world_capture import EXE, ROOT, capture_scene, png_size
    from range_views import EVENTS, VIEWS

OUT = ROOT / "out" / "proving-ground-v2"
# name, light, seconds, eye and aim in decimetres, vertical FOV
RAILS = {
    "quarry": ("golden", 6, (4180,979,3340,3430,323,4135,38),
               (3953,723,3640,3420,325,4200,38)),
    "spillway": ("golden", 5, (3795,526,4045,3310,346,4360,42),
                 (3660,443,4137,3385,343,4330,42)),
    "bank": ("golden", 4, (4871,317,3740,4968,277,3822,52),
             (4901,309,3708,4972,277,3822,52)),
    "dusk": ("dusk", 6, (4009,615,3666,3480,339,4225,42),
             (4160,710,3751,3440,337,4238,42)),
}


def path(start, end, samples):
    if (samples < 2 or len(start) != 7 or len(end) != 7 or
            not all(math.isfinite(x) for x in (*start, *end))):
        raise ValueError("A rail needs two finite poses and at least two frames")
    result = {}
    for i in range(samples):
        t = i/(samples-1)
        # Keep moving into and out of each cut. Ease the ends a little.
        u = .65*t + .35*t*t*(3.-2.*t)
        pose = tuple(round(a+(b-a)*u, 3) for a,b in zip(start,end))
        result[f"{i:04}"] = (*pose[:6],0,pose[6])
    return result


def ffmpeg_binary(explicit):
    if explicit:
        return explicit.resolve(strict=True)
    found = shutil.which("ffmpeg")
    if found:
        return Path(found)
    import imageio_ffmpeg
    return Path(imageio_ffmpeg.get_ffmpeg_exe()).resolve(strict=True)


def process(cmd):
    proc = subprocess.run(list(map(str, cmd)), capture_output=True, text=True,
                          creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0), timeout=900)
    if proc.returncode:
        raise RuntimeError(f"Encoder/decoder exited {proc.returncode}.\n{proc.stderr[-900:]}")
    return proc.stdout


def encode(binary, dest, files, rate, dimensions):
    if not files or any(png_size(frame) != dimensions for frame in files):
        raise ValueError("Expected complete frames at one resolution")
    with tempfile.TemporaryDirectory(dir=dest.parent) as temp:
        home = Path(temp)
        for i, frame in enumerate(files):
            link = home / f"{i:05}.png"
            try:
                os.link(frame, link)
            except OSError:
                shutil.copyfile(frame, link)
        temp_video = home / "native.mp4"
        cmd = [binary, "-nostdin", "-hide_banner", "-loglevel", "error", "-xerror",
               "-threads", "2", "-filter_threads", "1"]
        process([*cmd, "-framerate", rate, "-start_number", "0", "-i", home/"%05d.png",
                 "-an", "-c:v", "libx264", "-threads", "3", "-pix_fmt", "yuv420p",
                 "-preset", "fast", "-crf", "15", "-movflags", "+faststart", temp_video])
        status = process([*cmd, "-progress", "pipe:1", "-i", temp_video, "-map", "0:v:0",
                          "-threads", "2", "-f", "null", "-"])
        counts = re.findall(r"^frame=(\d+)", status, re.M)
        if not counts or int(counts[-1]) != len(files):
            raise ValueError("The decoded video frame count does not match the capture")
        temp_video.replace(dest)


def events(log):
    marks = re.findall(r"^FX_SHOT (\S+) frame=(\d+) tick=(\d+)", log, re.M)
    return {name: int(frame) for name,frame,tick in marks if name in EVENTS and frame == tick}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=OUT/"film")
    parser.add_argument("--exe", type=Path, default=EXE)
    parser.add_argument("--ffmpeg", type=Path)
    parser.add_argument("--dimensions", default="1920,1080")
    parser.add_argument("--aa", choices=["spatial","temporal"], default="spatial")
    parser.add_argument("--mode", choices=["landscape","battle"], default="landscape")
    parser.add_argument("--shots", choices=list(RAILS), nargs="+", default=list(RAILS))
    parser.add_argument("--samples", type=int, help="Override the frame count per rail for tests")
    parser.add_argument("--ticks", type=int, default=180, help="Consecutive battle ticks at 20 Hz")
    parser.add_argument("--scene", type=Path, help="Override solo.ron or frontline.ron")
    args = parser.parse_args()
    size = tuple(map(int, args.dimensions.split(",")))
    if len(size)!=2 or not all(180<=v<=8192 and v%2==0 for v in size):
        parser.error("Use two even dimensions in 180..8192")
    if args.samples is not None and not 2<=args.samples<=300:
        parser.error("Expected 2..300 camera samples")
    if len(set(args.shots)) != len(args.shots):
        parser.error("Duplicate shot")
    encoder = ffmpeg_binary(args.ffmpeg)
    battle = args.mode=="battle"
    rate = 20 if battle else 30
    scene = (args.scene or OUT/("frontline.ron" if battle else "solo.ron")).resolve(strict=True)
    exe = args.exe.resolve(strict=True)
    home = args.out.resolve()
    home.mkdir(parents=True, exist_ok=True)
    frames = []
    timeline = []
    if battle:
        folder = home/"battle"
        camera = VIEWS["live"][1]
        capture_scene(scene, exe, folder, "golden", {"live":camera}, args.dimensions,
                      zone=7, aa=args.aa, battle_frames=args.ticks)
        frames = [folder / f"{n:04}.png" for n in range(1,args.ticks+1)]
        marks = events((folder/"capture.log").read_text(encoding="utf-8", errors="replace"))
        if args.scene is None and args.ticks>=150 and not EVENTS.keys()<=marks.keys():
            raise ValueError(f"Incomplete battle timeline: {marks}")
        for event, tick in marks.items():
            shutil.copyfile(frames[tick-1], folder/f"{event}.png")
        timeline.append(dict(look="golden", camera=camera, event_ticks=marks))
    else:
        for name in args.shots:
            look, seconds, start, end = RAILS[name]
            folder = home/name
            route = path(start, end, args.samples or seconds*rate)
            capture_scene(scene, exe, folder, look, route, args.dimensions, zone=7,
                          aa=args.aa, interval=1)
            timeline.append(dict(name=name, look=look, first=len(frames), cameras=list(route.values())))
            frames.extend(folder/f"{key}.png" for key in route)
    dest = home / f"{args.mode}.mp4"
    encode(encoder, dest, frames, rate, size)
    hashes = {p.name: sha256(p.read_bytes()).hexdigest() for p in (exe,scene,dest)}
    report = dict(sha256=hashes, rate=rate, count=len(frames), dimensions=size, aa=args.aa,
                  simulation="ai-vs-ai" if battle else "paused", frames=timeline)
    dest.with_suffix(".json").write_text(json.dumps(report,indent=2)+"\n", encoding="utf-8")
    print(dest, len(frames), "frames decoded", flush=True)


if __name__ == "__main__":
    main()
