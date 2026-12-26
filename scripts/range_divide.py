"""Compile the measured bedrock behind the sandstone basin.

Source: U.S. Geological Survey, 3D Elevation Program, 1 m DEM,
WY_GrandTetonNP_D22, zone 12 x51 y485. No network access at runtime.
"""
from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
import zlib

import numpy as np
from PIL import Image


URL = "https://prd-tnm.s3.amazonaws.com/StagedProducts/Elevation/1m/Projects/WY_GrandTetonNP_D22/TIFF/USGS_1M_12_x51y485_WY_GrandTetonNP_D22.tif"
SHA = "67ba03a603a845524e9d65a4fe6ac1e3c6763483698e613f4941a29482ccae5f"
DEST = Path(__file__).resolve().parents[1] / "data/asset-studio/world/range-divide.bin"
SIZE = 1250


def source(cache, fetch=False):
    tile = Path(cache) / URL.rsplit("/", 1)[-1]
    if fetch and not tile.exists():
        from urllib.request import Request, urlopen
        request = Request(URL, headers={"User-Agent": "RTSVox-ContentTool/1.0"})
        with urlopen(request, timeout=360) as r:
            raw = r.read(248794253)
        if sha256(raw).hexdigest() != SHA:
            raise ValueError(f"Unexpected elevation tile for {URL}")
        tile.parent.mkdir(parents=True, exist_ok=True)
        tile.write_bytes(raw)
        del raw
    h = sha256()
    with tile.open("rb") as f:
        for chunk in iter(lambda: f.read(1048576), b""):
            h.update(chunk)
    if h.hexdigest() != SHA:
        raise ValueError(f"Check the elevation source for {tile.name}")
    limit = Image.MAX_IMAGE_PIXELS
    try:
        Image.MAX_IMAGE_PIXELS = 10012**2
        with Image.open(tile) as src:
            if src.mode != "F" or src.size != (10012,10012):
                raise ValueError("Unexpected DEM extent")
            field = np.asarray(src)
    finally:
        Image.MAX_IMAGE_PIXELS = limit
    return field[6:-6,6:-6]


def sample(field):
    """Average measured elevations on 8 m squares and round once to decimetres."""
    if field.shape != (10000, 10000):
        raise ValueError("Invalid 10 km reference grid")
    values = np.empty((SIZE, SIZE), dtype="f")
    for start in range(0, SIZE, 25):
        strip = field[8*start:8*(start+25)]
        valid = (strip > 0.) & (strip < 6000.)
        points = np.where(valid,strip,0.).reshape(25,8,SIZE,8)
        counts = valid.reshape(25,8,SIZE,8).sum(axis=(1,3))
        values[start:start+25] = points.sum(axis=(1,3), dtype="d") / np.maximum(counts,1)
    return np.rint(values*10.).astype(">u2")


def bake(cache, fetch=False):
    grid = sample(source(cache, fetch))
    return zlib.compress(grid.tobytes(), 9)


def read(path=DEST):
    data = zlib.decompress(path.read_bytes())
    if len(data) != SIZE*SIZE*2:
        raise ValueError("Wrong size of mountain grid")
    return np.frombuffer(data, ">u2").reshape(SIZE,SIZE).astype("f")*.1


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--fetch", action="store_true")
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    buf = bake(args.cache, args.fetch)
    if args.verify:
        if zlib.decompress(buf) != zlib.decompress(DEST.read_bytes()):
            raise ValueError("Rebuild range-divide.bin")
    else:
        DEST.write_bytes(buf)
