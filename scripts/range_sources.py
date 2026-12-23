"""Fetch the pinned CC0 inputs for the optional offline environment bakes.

Run python -B scripts/range_sources.py CACHE once. Normal builds and game
launches read only the generated content in data/asset-studio/world.
See https://polyhaven.com/license and https://polyhaven.com/a/<asset name>.
"""
from hashlib import sha256
import json
from pathlib import Path
import sys
import urllib.request

SOURCES = json.loads(Path(__file__).with_suffix('.json').read_bytes())
BASE = "https://dl.polyhaven.org/file/ph-assets/"


def verify(home, names, fetch=False):
    for name in names:
        for path, digest in SOURCES[name]["files"].items():
            dest = home / Path(path).name
            if fetch and not dest.exists():
                req = urllib.request.Request(BASE + path, headers={"User-Agent": "RTSVox-ContentTool/1.0"})
                with urllib.request.urlopen(req, timeout=90) as response:
                    data = response.read()
                if sha256(data).hexdigest() != digest:
                    raise ValueError(f"Unexpected download for {path}")
                dest.write_bytes(data)
            if sha256(dest.read_bytes()).hexdigest() != digest:
                raise ValueError(f"Unexpected local file {dest}")
        print(f"{name} verified")


if __name__ == "__main__":
    cache = Path(sys.argv[1])
    cache.mkdir(exist_ok=True, parents=True)
    verify(cache, SOURCES, fetch=True)
