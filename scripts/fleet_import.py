"""One-shot GLB handoff for the portable client. No edits to embedded assets."""

import argparse
import os
import subprocess
import sys
import tempfile
from contextlib import suppress
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


COMMON = "--realtime --fps-limit 200 --compute-workers 2 --physics-workers 2 --nav-workers 2 --window 1600,1000"


def write_launcher(path, options, depth, *, grid=False):
    """Use only the launcher's own location, including in an unpacked copy."""
    base = "%~dp0" + "\\".join([".."] * depth)
    text = f"""@echo off
setlocal DisableDelayedExpansion
cd /d "{base}" || exit /b 1
set "RTS_VOX_MODEL_PACK="
set "RTS_VOX_MODEL=mesh"
set "RTS_VOX_GRID={int(grid)}"
RTS-VOX.exe {COMMON} {options} %*
exit /b %errorlevel%
"""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="ascii", newline="\r\n")


def import_launchers(out):
    base = '--studio "%~dp0." --skip-menu --view exposed'
    write_launcher(out / "01-Inspect.cmd", f"{base} --zoom 1.5", 2)
    write_launcher(out / "02-Group.cmd", f'{base} --range "%~dp0fleet.ron" --zoom 5', 2)
    if (out / "duel.ron").is_file():
        write_launcher(
            out / "03-Duel.cmd",
            f'{base} --range "%~dp0duel.ron" --zoom 2.9 --start-battle',
            2,
        )


def compile_model(model, out, mm=200, assembly=None):
    command = [
        sys.executable,
        str(ROOT / "scripts/mesh_to_studio.py"),
        str(model.resolve()),
        "--out",
        str(out.resolve()),
        "--mm",
        str(mm),
        "--fleet",
    ]
    if assembly is not None:
        spec = assembly if assembly in ("auto", "legacy") else str(Path(assembly).resolve())
        command.extend(("--assembly", spec))
    return subprocess.run(command, cwd=ROOT, check=False).returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", nargs="?")
    parser.add_argument("--mm", choices=(100, 200), type=int, default=200)
    parser.add_argument("--build-only", action="store_true")
    parser.add_argument("--assembly", help="JSON recipe or auto/legacy")
    args = parser.parse_args()
    file = args.model
    if not file:
        from tkinter import Tk, filedialog

        window = Tk()
        window.withdraw()
        file = filedialog.askopenfilename(parent=window, filetypes=[("Studio model", "*.glb")])
        window.destroy()
        if not file:
            return 0
    model = Path(file).resolve()
    if model.suffix.lower() != ".glb" or not model.is_file():
        parser.error("expected a Studio .glb file. See GLB.txt")
    target = ROOT / "imports"
    target.mkdir(exist_ok=True)
    # A previous import may have running players and edited scenes. Every call
    # gets its own destination, including two simultaneous drops of the same file.
    out = Path(tempfile.mkdtemp(prefix="studio-", dir=target))
    status = 1
    try:
        status = compile_model(model, out, args.mm, args.assembly)
    finally:
        if status:
            # Remove only our empty reservation. Never discard diagnostic
            # output or a file added by the player during a long import.
            with suppress(OSError):
                out.rmdir()
    if status:
        return status
    import_launchers(out)
    print(out, flush=True)
    if args.build_only:
        return 0
    env = dict(os.environ, RTS_VOX_MODEL="mesh", RTS_VOX_GRID="0")
    env.pop("RTS_VOX_MODEL_PACK", None)
    return subprocess.call(
        [
            str(ROOT / "RTS-VOX.exe"),
            "--studio",
            str(out),
            "--view",
            "exposed",
            "--zoom",
            "1.5",
            "--skip-menu",
            *COMMON.split(),
        ],
        cwd=ROOT,
        env=env,
    )


if __name__ == "__main__":
    sys.exit(main())
