"""Show normal-sized units next to the forest, without changing the shipped roster."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

if __package__:
    from .proving_ground import GROUND, OUTPUT
    from .range_views import EXE, ROOT, SCENE, fingerprint
    from .world_capture import capture_scene
    from .world_files import publish
else:
    from proving_ground import GROUND, OUTPUT
    from range_views import EXE, ROOT, SCENE, fingerprint
    from world_capture import capture_scene
    from world_files import publish

VIEWS = {
    "fp": (4150,570,3350,3720,309,3800,0,41),
    "trees": (3810,310,3490,3720,332,3720,0,46),
    "road": (3940,342,3500,3710,304,3710,0,45),
}

# The road is level at these four points. Only the allied deployment changes.
DEPLOYMENT = (
    ("Commander", (1200,1500), "Commander", (3720,3720)),
    ("Tank", (1500,1900), "Tank", (3610,3610)),
    ("Tank", (1600,1900), "EclipseT1", (3850,3850)),
    ("Strider", (1800,2100), "Strider", (3500,3500)),
)


def column_scene(battle):
    def unit(name, at):
        x, z = at
        return f"(kind: {name}, allied: true, at: ({x},{GROUND},{z}))".encode()

    prefix, marker, roster = battle.partition(b"    units: [")
    if not marker:
        raise ValueError("Missing range roster")
    for kind, at, other, target in DEPLOYMENT:
        before, after = unit(kind, at), unit(other, target)
        if roster.count(before) != 1 or after in roster:
            raise ValueError(f"Opening deployment changed for {kind} at {at}")
        roster = roster.replace(before, after)
    return prefix + marker + roster


def manifest(out, exe):
    return dict(inputs={p.name: fingerprint(p) for p in (exe, SCENE, out/"column.ron")},
                cameras={k: list(v) for k, v in VIEWS.items()},
                images={k: fingerprint(out/f"{k}.png") for k in VIEWS})


def build(out, exe):
    out.mkdir(exist_ok=True, parents=True)
    scene = out / "column.ron"
    publish(scene, column_scene(SCENE.read_bytes()))
    sources = {p: fingerprint(p) for p in (exe, SCENE, scene)}
    capture_scene(scene, exe, out, "golden", VIEWS, "3840,2160", zone=7)
    if any(fingerprint(p) != old for p, old in sources.items()):
        raise ValueError("Scale inputs changed during capture")
    subprocess.run([sys.executable, "-B", str(ROOT/"scripts/image-preview.py"),
                    *(str(out/f"{key}.png") for key in VIEWS), "--max-dimension", "1440"],
                   check=True, stdout=subprocess.DEVNULL)
    publish(out/"build.json", (json.dumps(manifest(out, exe), indent=2)+"\n").encode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=OUTPUT/"scale")
    parser.add_argument("--exe", type=Path, default=EXE)
    args = parser.parse_args()
    build(args.out.resolve(), args.exe.resolve(strict=True))
