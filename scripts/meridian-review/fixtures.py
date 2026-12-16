#!/usr/bin/env python3
"""Reproduce the three rigs, artwork and paired saves in an isolated output directory.

Run from the root with FFmpeg on PATH. The tool stops before publishing on
any difference from the source assets. Standard gameplay data remain untouched.
"""

import argparse
import os
import subprocess
import sys
from pathlib import Path

from native import HERE, ROOT, background, digest

ASSETS = ROOT / "data" / "asset-studio"
SCRIPTS = HERE.parent
EXAMPLES = ("studio-field-demo", "studio-model-demo", "studio-convoy")


def run(log, *cmd):
    print(log.name, flush=True)
    with log.open("wb") as stream:
        subprocess.run(
            list(map(str, cmd)),
            cwd=ROOT,
            stdout=stream,
            stderr=subprocess.STDOUT,
            env={**os.environ, "RAYON_NUM_THREADS": "1"},
            startupinfo=background(),
            check=True,
        )


def verify(out, src, files):
    for name in files:
        a, b = out / name, src / name
        # A Git checkout can use CRLF for a RON definition. Keep geometry,
        # palettes and the binary owner tables byte-exact.
        if a.suffix in (".ron", ".json"):
            same = a.read_text(encoding="utf-8") == b.read_text(encoding="utf-8")
        else:
            same = digest(a) == digest(b)
        if not same:
            raise ValueError(f"{a} differs from {b}")


def verify_art(base):
    stage = base / "models"
    run(base / "field-art.log", sys.executable, SCRIPTS / "field_studio.py", "both", "--out", stage)
    for rig in ("iris", "fumarole"):
        verify(stage / rig, ASSETS / rig, ["model.glb", "scene.ron", "model.vxp", "binding.json"])
        # Independent controls for the angled check. Same GLB, ordinary
        # volume threshold, no fit against the six cardinal directions.
        run(
            base / f"volume-{rig}.log",
            sys.executable,
            SCRIPTS / "mesh_to_studio.py",
            stage / rig / "model.glb",
            "--out",
            base / "volume" / rig,
        )
    verify(stage / "foundry", ASSETS / "foundry", ["ceramic.tile", "livery.tile"])
    glb = stage / "meridian" / "meridian.glb"
    run(base / "meridian-art.log", sys.executable, SCRIPTS / "meridian.py", "--out", glb)
    verify(glb.parent, ASSETS / "meridian", [glb.name])
    for mm, dest in [(200, glb.parent), (100, base / "fine")]:
        run(
            base / f"grid-{mm}.log",
            sys.executable,
            SCRIPTS / "mesh_to_studio.py",
            glb,
            "--mm",
            mm,
            "--fleet",
            "--out",
            dest,
        )
    verify(glb.parent, ASSETS / "meridian", ["scene.ron", "fleet.ron", "model.vxp", "binding.json"])
    print("Verified GLBs, scenes, bindings, material tiles and original cell packs", flush=True)


def fixtures(base, examples):
    out = base / "field"
    out.mkdir(exist_ok=True)
    suffix = ".exe" if os.name == "nt" else ""
    if not examples:
        run(
            base / "examples.log",
            "cargo",
            "build",
            "--locked",
            "--profile",
            "sim-test",
            "-j",
            "2",
            "-p",
            "sim-cli",
            *(s for key in EXAMPLES for s in ("--example", key)),
        )
        target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
        examples = target / "sim-test" / "examples"

    def cli(key):
        return (examples / (key + suffix)).resolve()

    for name in ["iris", "fumarole", "meridian", "fine"]:
        scene = (base / "fine" if name == "fine" else ASSETS / name) / "scene.ron"
        run(out / (name + ".log"), cli("studio-field-demo"), scene, out / name)
        if name in ("meridian", "fine"):
            label = "trial" if name == "meridian" else "trial-fine"
            run(base / (label + ".log"), cli("studio-model-demo"), scene, base / label)
    run(base / "convoy.log", cli("studio-convoy"), out)
    from traces import record

    record(base, cli("studio-field-demo"), run, ASSETS)
    print("Ready for build.py", "--trial", base / "trial", "--fine", base / "fine", "--field", out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--out", type=Path, required=True, help="new local directory for generated files"
    )
    parser.add_argument("--examples", type=Path, help="precompiled sim-cli examples directory")
    parser.add_argument("--models-only", action="store_true")
    args = parser.parse_args()
    base = args.out.resolve()
    base.mkdir(exist_ok=False, parents=True)
    verify_art(base)
    if not args.models_only:
        fixtures(base, args.examples)


if __name__ == "__main__":
    main()
