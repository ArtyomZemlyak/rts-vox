"""Run one sequential review of an existing release. Run from the repository root.

    python -B scripts/range_session.py --before out/reference
    python -B scripts/range_session.py --stages light scale revisit publish

Use a fresh output directory for each set of timings. Stages are explicit so
a single failed capture never relaunches the game or overwrites a benchmark.
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

if __package__:
    from . import range_review as review
    from .range_film import ffmpeg_binary
    from .range_views import ROOT, EXE, SCENE, VIEWS, check_reference, fingerprint, png_size
    from .proving_ground import solo_scene, frontline_scene
    from .world_files import finish
else:
    import range_review as review
    from range_film import ffmpeg_binary
    from range_views import ROOT, EXE, SCENE, VIEWS, check_reference, fingerprint, png_size
    from proving_ground import solo_scene, frontline_scene
    from world_files import finish

TIMINGS = {f"{key}-{h}": (key, w, h)
           for key in review.SCENES for w, h in review.SIZES.values()}
STAGES = ("maps", *TIMINGS, "battle", "landscape", "views", "large", "scale",
          "light", "revisit", "motion", "proof", "seasons", "materials", "water", "contact",
          "action", "publish")
# Keep the extra full-frame contact and battle sequences opt-in.
DEFAULT_STAGES = tuple(s for s in STAGES if s not in ("action", "contact"))


def environment():
    env = {k: v for k, v in os.environ.items() if not k.startswith("RTS_VOX_")}
    env.update(RAYON_NUM_THREADS="2", OMP_NUM_THREADS="2", OPENBLAS_NUM_THREADS="1",
               RTS_VOX_MODEL="mesh", PYTHONUTF8="1")
    return env


def run(cmd, env):
    subprocess.run(list(map(str, cmd)), env=env, cwd=ROOT, check=True,
                   stdout=sys.stdout, stderr=sys.stderr, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))


def script(name, *args):
    run([sys.executable, "-B", ROOT/"scripts"/(name+".py"), *args], environment())


def measure(name, out, exe):
    key, w, h = TIMINGS[name]
    folder = out/"performance"/name
    scene = SCENE if key == "zone7" else out/"frontline.ron"
    env = environment()
    flags = ["-SceneZone", 7]
    if key == "front":
        pose = VIEWS["live"][1]
        env.update(RTS_VOX_WORLD_CAMERA=",".join(map(str, pose[:7])), RTS_VOX_WORLD_FOV=str(pose[7]))
        flags = []
    run(["pwsh", "-NoLogo", "-File", ROOT/"scripts/profile-range.ps1", "-SkipBuild",
         "-BinaryPath", exe, "-Scenarios", "world-battle", "-ScenePath", scene, "-Output", folder,
         "-Seconds", 26, "-NavigationWorkers", 2, "-PhysicsWorkers", 2, "-ComputeWorkers", 2,
         "-RayonWorkers", 2, "-WindowWidth", w, "-WindowHeight", h, "-TargetFps", 60,
         "-FpsLimit", 200, *flags], env)
    script("analyze-range-profile", folder, "--require-valid")
    review.check_profile(review.read(folder/"world-battle.analysis.json"),
                         review.read(folder/"world-battle.manifest.json"),
                         key, (w,h), fingerprint(exe), fingerprint(scene))


def preflight(stages, out, before):
    if len(set(stages)) != len(stages):
        raise ValueError("A stage may run only once in a session")
    if "views" in stages:
        if before is None:
            raise ValueError("Use --before with historical captures at FOV 75")
        available = [k for k in VIEWS if (before/f"{k}.png").is_file()]
        for key in review.comparison_set(available):
            image = before/f"{key}.png"
            if not image.is_file() or png_size(image) != review.SIZES["gallery"]:
                raise ValueError(f"Expected a baseline at 1920x1080 in {image}")
        check_reference(review.read(before/"baseline.json"), before, available)
    for name in set(stages).intersection(TIMINGS):
        folder = out/"performance"/name
        if folder.exists() and any(folder.iterdir()):
            raise ValueError(f"Refusing to overwrite {folder}. Choose a fresh --out or other --stages")
        if not shutil.which("pwsh"):
            raise ValueError("PowerShell 7 (pwsh) is required for profiling")


def surface_examples(out, exe):
    """Use disposable copies for the clear-water exercise, leaving map sources intact."""
    from io import BytesIO

    import numpy as np
    from PIL import Image

    # One possible brush stroke on the western quarry. Pixel centres are
    # shared by the artist's 625x625 canvas and the simulator's sampling grid.
    folder = out/"proof"
    paint = folder/"example-paint"
    paint.mkdir(parents=True, exist_ok=True)
    z, x = np.mgrid[8:10000:16, 8:10000:16]
    alpha = np.clip((255.-np.hypot(x-3448, z-4328))/74., 0, 1)
    products = []
    for field, value in (("extinction_r",45), ("extinction_g",18), ("extinction_b",13), ("mineral",0)):
        data = np.stack([np.full_like(x, value), np.rint(alpha*255)], axis=2).astype("u1")
        buf = BytesIO()
        Image.fromarray(data).save(buf, format="PNG")
        products.append((paint/f"{field}.png", buf.getvalue()))
    finish(products)
    cmd = ("world_build", SCENE, "--out", folder/"clear", "--paint", paint)
    script(*cmd)
    script(*cmd, "--verify")
    script("world_proof", SCENE, "--exe", exe, "--out", folder/"quarry",
           "--base", out/"maps/proving-ground/survey.bin", "--zone", 7,
           "--survey", folder/"clear/survey.bin")
    script("world_proof", ROOT/"data/range-alpine-pass.ron", "--exe", exe, "--out", folder/"alpine",
           "--survey", out/"maps/alpine/survey.bin")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=review.OUT)
    parser.add_argument("--before", type=Path, help="PNG baseline from the same views at FOV 75")
    parser.add_argument("--exe", type=Path, default=EXE)
    parser.add_argument("--ffmpeg", type=Path)
    parser.add_argument("--stages", nargs="+", choices=STAGES, default=DEFAULT_STAGES)
    args = parser.parse_args()
    out, stages = args.out.resolve(), args.stages
    before = args.before.resolve(strict=True) if args.before else None
    preflight(stages, out, before)
    movies = {"landscape", "battle", "action", "contact"}
    encoder = ffmpeg_binary(args.ffmpeg) if movies.intersection(stages) else None
    exe = args.exe.resolve(strict=not set(stages).issubset({"maps", "water", "materials"}))
    solo, front = out/"solo.ron", out/"frontline.ron"
    out.mkdir(exist_ok=True, parents=True)
    if set(stages) != {"publish"}:
        scene = SCENE.read_bytes()
        finish([(solo, solo_scene(scene)), (front, frontline_scene(scene))])
    common = ["--exe", exe, "--scene", solo]
    for name in STAGES:
        if name not in stages:
            continue
        start = time.monotonic()
        print(f"[{name}] starting", flush=True)
        if name == "maps":
            for key, scene in [("proving-ground", SCENE), ("alpine", ROOT/"data/range-alpine-pass.ron")]:
                cmd = ("world_build", scene, "--out", out/"maps"/key)
                script(*cmd)
                script(*cmd, "--verify")
        elif name in TIMINGS:
            measure(name, out, exe)
        elif name in ("battle", "landscape"):
            scene = front if name == "battle" else solo
            aa = "spatial" if name == "battle" else "temporal"
            script("range_film", "--mode", name, "--scene", scene, "--aa", aa, "--ffmpeg", encoder,
                   "--exe", exe, "--out", out/"film")
            review.check_movie(out/"film", name, {p.name: fingerprint(p) for p in (exe,scene)})
        elif name == "views":
            script("range_views", "--exe", exe, "--out", out/"gallery", "--before", before,
                   "--battle", out/"film/battle")
        elif name == "large":
            script("range_views", "--exe", exe, "--out", out/"4K", "--looks", "golden", "dusk",
                   "--dimensions", "3840,2160")
        elif name == "scale":
            script("range_scale", "--exe", exe, "--out", out/"scale")
        elif name == "light":
            script("world_light_meter", *common, "--out", out/"meter")
        elif name == "revisit":
            script("world_revisit", *common, "--out", out/"revisit")
        elif name == "motion":
            for view in ("steppe", "basin"):
                script("world_motion", *common, "--zone", 7, "--view", view, "--with-reference",
                       "--out", out/"motion"/view)
        elif name == "proof":
            surface_examples(out, exe)
        elif name == "seasons":
            root = out / "seasons"
            for season in ("dry", "spring"):
                cmd = ("world_growth", SCENE, "--season", season, "--out", root/season)
                script(*cmd)
                script(*cmd, "--verify")
            script("world_proof", SCENE, "--exe", exe, "--out", root, "--zone", 7,
                   "--base", root/"dry/survey.bin", "--survey", root/"spring/survey.bin",
                   "--views", *review.SEASON_VIEWS, "--labels", "Засушливо", "После дождей")
        elif name == "materials":
            script("material_lab", "--out", out/"materials/index.html")
        elif name == "water":
            script("water_lab", "--out", out/"water")
        elif name == "contact":
            script("water_contact", "--out", out/"contact", "--exe", exe, "--ffmpeg", encoder)
        elif name == "action":
            inputs = {p.name: fingerprint(p) for p in (exe, front)}
            stock = review.check_movie(out/"film", "battle", inputs)
            if stock["aa"] != "spatial" or stock["frames"] != 180:
                raise ValueError("Recreate the spatial reference first with --stages battle action")
            for key, aa, size in (("history", "temporal", "1920,1080"), ("high", "spatial", "3840,2160")):
                script("range_film", "--mode", "battle", "--scene", front, "--aa", aa,
                       "--dimensions", size, "--ffmpeg", encoder, "--exe", exe,
                       "--out", out/"action"/key)
            script("world_action", "--out", out, "--exe", exe)
        elif name == "publish":
            review.build(out, exe)
            review.build(out, exe, verify=True)
        print(f"[{name}] complete in {time.monotonic()-start:.1f}s", flush=True)


if __name__ == "__main__":
    main()
