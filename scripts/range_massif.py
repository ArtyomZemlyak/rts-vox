"""Sample original USGS 3DEP 1m terrain for the proving ground hinterland.

Data: USGS National Map, UT Zion NP QL1 2016, x32y413.
https://www.usgs.gov/3d-elevation-program/about-3dep-products-services
https://www.sciencebase.gov/catalog/item/5eacebdb82cefae35a24a5db

The checked-in output is enough for the standard-library map generator.
Only use --fetch when recreating the source from scratch.
"""
from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
import zlib

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter, map_coordinates

NAME = "USGS_one_meter_x32y413_UT_ZionNP_QL1_2016.tif"
URL = "https://prd-tnm.s3.amazonaws.com/StagedProducts/Elevation/1m/Projects/UT_ZionNP_QL1_2016/TIFF/" + NAME
SHA = "0666c8a72f3553ed2a74e6b28e28c606c6c93449c5a177438625d1fda93d9ae1"
DEST = Path(__file__).resolve().parents[1] / "data/asset-studio/world/range-massif.bin"


def source(cache, fetch):
    path = cache / NAME
    if fetch and not path.is_file():
        from urllib.request import Request, urlopen
        req = Request(URL, headers={"User-Agent": "RTSVox-ContentTool/1.0"})
        with urlopen(req, timeout=180) as response:
            data = response.read(141833872)
        if sha256(data).hexdigest() != SHA:
            raise ValueError(f"Unrecognised source: {URL}")
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    if sha256(path.read_bytes()).hexdigest() != SHA:
        raise ValueError(f"Unrecognised source: {path}")
    # The verified 10012 x 10012 single-band tile includes a six metre apron.
    limit = Image.MAX_IMAGE_PIXELS
    try:
        Image.MAX_IMAGE_PIXELS = 10012**2
        with Image.open(path) as src:
            assert src.mode == "F" and src.size == (10012,10012)
            assert src.tag_v2[33550][:2] == (1.,1.)
            field = np.array(src.crop((2580,4520,7180,9920)), dtype='f')
    finally:
        Image.MAX_IMAGE_PIXELS = limit
    if not np.all((field>1100) & (field<2350)):
        raise ValueError("Outside QL1 coverage")
    return field


def sample(field):
    # Z increases north on the map. Scale the drainage network to a
    # kilometre while keeping its runnels and talus breaks in the skyline.
    z,x = np.indices((625,625),dtype=float)
    u = (x+.5)/625*field.shape[1]-.5
    v = (1-(z+.5)/625)*field.shape[0]-.5
    return map_coordinates(gaussian_filter(field,2.4),[v,u],order=1)


def bake(field):
    h = sample(field)
    massif = gaussian_filter(h,13)
    foot = gaussian_filter(h,2.1)
    # Compress the large relief to the playable vertical envelope while
    # preserving contrast on 3–20 m features. Quantise only once, in dm.
    uplift = .67*(massif-1200) + 1.10*(foot-massif) + 1.37*(h-foot)
    peak = np.maximum(0.,uplift-472.)
    # Keep the skyline craggy above the large-scale height compression.
    # A second signed plane records spurs (+) and gullies (-) relative to
    # their surroundings, before the saturation of high plateaux. The
    # road builder uses these actual catchments to recess road cuts.
    fine = h - foot
    shoulder = gaussian_filter(h,5.7)
    spurs = .42*(shoulder-massif) + .64*(foot-shoulder) + .73*fine
    folds = np.rint(123*np.tanh(spurs/65)).astype("i1")
    crag = (1 - np.exp(-peak/90)) * (fine*.82+(foot-shoulder)*.45)
    data = np.rint(np.clip(uplift - peak + 168.*np.tanh(peak/168.) + crag,
                           0.,697.)).astype('>u2')
    print("Massif deciles (dm)", np.percentile(data,range(0,101,10)).astype(int))
    return zlib.compress(data.tobytes()+folds.tobytes(),9)


if __name__ == "__main__":
    opt = ArgumentParser(description=__doc__)
    opt.add_argument("cache", type=Path)
    opt.add_argument("--fetch", action="store_true")
    opt.add_argument("--verify", action="store_true")
    args = opt.parse_args()
    buf = bake(source(args.cache,args.fetch))
    if args.verify:
        if zlib.decompress(buf) != zlib.decompress(DEST.read_bytes()):
            raise SystemExit("Rebuild range-massif.bin")
    else:
        DEST.write_bytes(buf)
    print(DEST.name,len(buf))
