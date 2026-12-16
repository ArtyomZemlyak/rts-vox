"""Shared launch and file conventions for the standalone Windows review kit."""

import hashlib
import json
import os
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
COMMON = "--skip-menu --realtime --fps-limit 200 --compute-workers 2 --physics-workers 2 --nav-workers 2 --window 1600,1000"


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


RIGS = ("iris", "fumarole", "meridian")


def native_files(mm, fixture=""):
    if mm == 100:
        return "examples/fine", "examples/fine/model.vxp"
    if mm == 200:
        first = fixture.partition("-")[0]
        if first in ("showcase", "convoy", "cascade", "traffic", "column"):
            names = RIGS
        else:
            names = [first if first in RIGS else "meridian"]
        return "examples", ";".join(f"data/asset-studio/{n}/model.vxp" for n in names)
    raise ValueError(f"No demonstration for {mm} mm")


def model_digest(root, search, cache=None):
    """Fingerprint every binding in loading order, including mixed scenes."""
    files = cache if cache is not None else {}
    hashes = []
    for path in search.split(";"):
        file = root / path
        if file not in files:
            files[file] = digest(file)
        hashes.append(files[file])
    if len(hashes) == 1:
        return hashes[0]
    return hashlib.sha256("|".join(hashes).encode("ascii")).hexdigest()


def background():
    if os.name == "nt":
        info = subprocess.STARTUPINFO()
        info.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        info.wShowWindow = subprocess.SW_HIDE
        return info
    return None
