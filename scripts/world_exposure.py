"""Compare display contrast and broad light/shadow patches in two native captures.

python -B scripts/world_exposure.py before after --views playhome playarmy
python -B scripts/world_exposure.py before/view.png after/view.png
JSON to stdout, signed differences are after minus before. See analysis 751.
"""
import argparse
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path

import numpy as np
from PIL import Image

if __package__:
    from . import world_gallery
else:
    import world_gallery


def geometry(width, height):
    # Scale from the full frame even when filtering the smaller crop.
    box = (round(.23*width), round(.16*height), round(.96*width), round(.59*height))
    return box, round(105*height/900) | 1


def box_mean(y, side):
    """Separable float32 box with double sums, like ndimage.uniform_filter(reflect)."""
    out = y.copy()
    radius = side // 2
    # Vertical then horizontal. NumPy symmetric repeats the edge sample.
    # The extra sample on the left cancels in the prefix difference.
    for rows in (out.T, out):
        for start in range(0, len(rows), 128):  # bound temporary memory on large images
            block = rows[start:start+128]
            padded = np.pad(block, ((0, 0), (radius+1, radius)), mode="symmetric")
            sums = padded.cumsum(axis=1, dtype=np.float64)
            means = sums[:, side:] - sums[:, :-side]
            means /= side
            block[:] = means
    return out


def measure(rgb):
    """Display-referred RGB bytes, without linearization or image resampling."""
    h, w, _ = rgb.shape
    (x0, y0, x1, y1), side = geometry(w, h)
    if x0 == x1 or y0 == y1:
        raise ValueError("Frame too small for the review region")
    y = rgb[:, :, 0] * np.float32(.2126)
    y += rgb[:, :, 1] * np.float32(.7152)
    y += rgb[:, :, 2] * np.float32(.0722)

    def stats(region):
        low, high = np.percentile(region, [5, 95])
        return dict(p05=float(low), p95=float(high), span=float(high-low),
                    sigma=float(box_mean(region, side).std()))

    return dict(roi=stats(y[y0:y1, x0:x1]), full=stats(y))


def metadata(folder):
    """Reuse the gallery reader for rail_views, native runs and world_build."""
    if (folder/"meta.json").is_file() or any(folder.glob("*.view.json")):
        return world_gallery.capture_info(folder)
    reference = folder/"baseline.json"
    if reference.is_file():
        # range_views.record_reference captures with the HUD at 1080p.
        data = json.loads(reference.read_bytes())
        return {
            key: dict(source="scene", source_hash=data["inputs"]["scene"],
                      exe=data["inputs"]["exe"], survey=None, camera=shot["camera"],
                      image_hash=shot["sha256"], zone=data["zone"], look=data["look"],
                      aa="spatial", hud=True, geo_tier=0, dimensions="1920,1080")
            for key, shot in data["images"].items()
        }
    proof = folder.parent/"proof.json"
    if folder.name in ("before", "after") and proof.is_file():
        # world_proof.build records both sides in one file.
        data = json.loads(proof.read_bytes())
        inputs = data["inputs"]
        survey = inputs.get("base", inputs["survey"]) if folder.name == "before" else inputs["survey"]
        return {
            name: dict(source="scene", source_hash=inputs["scene"], exe=inputs["exe"],
                       survey=survey, camera=shot["pose"], image_hash=shot[folder.name],
                       zone=data["zone"], look=data["look"], aa="spatial", hud=False,
                       geo_tier=0, dimensions=None, pixels=shot["pixels"])
            for name, shot in data["shots"].items()
        }
    return None


def pairs(before, after, views):
    all_views = before.is_dir() and views is None
    if before.is_file() and after.is_file():
        if views:
            raise ValueError("--views requires two folders")
        paths = [(before, after)]
        folders = (before.parent, after.parent)
    elif before.is_dir() and after.is_dir():
        folders = before, after
        left, right = ({p.stem: p for p in folder.glob("*.png")} for folder in folders)
        if views is None:
            if left.keys() != right.keys():
                raise ValueError(f"Unpaired PNGs: {sorted(left.keys() ^ right.keys())}")
            views = sorted(left)
        if not views or len(set(views)) != len(views):
            raise ValueError("Select distinct PNG views")
        if missing := set(views) - (left.keys() & right.keys()):
            raise ValueError(f"Missing PNGs: {sorted(missing)}")
        paths = [(left[key], right[key]) for key in views]
    else:
        raise ValueError("Supply two existing PNG files or two capture folders")

    records = [metadata(folder) for folder in folders]
    if (records[0] is None) != (records[1] is None):
        raise ValueError("Only one side has capture metadata")
    if all_views and records[0] is not None:
        for folder, rows in zip(folders, records):
            if rows.keys() != set(views):
                raise ValueError(f"Recorded views and PNG files differ in {folder}")
    for pair in paths:
        rows = []
        for path, table in zip(pair, records):
            if table is None:
                rows.append(None)
            else:
                if path.stem not in table:
                    raise ValueError(f"Missing capture metadata for {path}")
                row = table[path.stem]
                world_gallery.validate(path.stem, row)
                rows.append(row)
        yield pair, rows


def read_frame(path, row):
    # Hash and decode the very same bytes, even if a new run replaces the path.
    raw = path.read_bytes()
    digest = sha256(raw).hexdigest()
    if row and digest != row["image_hash"]:
        raise ValueError(f"SHA-256 mismatch for {path}")
    with Image.open(BytesIO(raw), formats=["PNG"]) as image:
        if image.n_frames != 1:
            raise ValueError(f"Expected a single PNG frame in {path}")
        w, h = image.size
        if row:
            size_ok = row["pixels"] == w*h if "pixels" in row else row["dimensions"] == f"{w},{h}"
            if not size_ok:
                raise ValueError(f"Recorded size differs for {path}")
        rgb = np.asarray(image.convert("RGB"))
    return rgb, dict(path=str(path), sha256=digest, capture=row)


def compare(before, after, views=None, *, allow_survey_change=False):
    results = []
    for paths, rows in pairs(Path(before), Path(after), views):
        a, b = rows
        if a:
            for key in ("source", "source_hash", "zone", "camera", "aa", "hud", "geo_tier", "survey"):
                if key == "survey" and allow_survey_change:
                    continue
                if a[key] != b[key]:
                    raise ValueError(f"Different {key} for {paths[0]} and {paths[1]}")
        left, first = read_frame(paths[0], a)
        right, second = read_frame(paths[1], b)
        if left.shape != right.shape:
            raise ValueError(f"Resolution differs for {paths[0]} and {paths[1]}")
        h, w, _ = left.shape
        box, side = geometry(w, h)
        identical = bool(np.array_equal(left, right))
        old = measure(left)
        first.update(old)
        second.update(old if identical else measure(right))
        del left, right
        delta = {k: {name: second[k][name] - value for name, value in first[k].items()}
                 for k in ("roi", "full")}
        results.append(dict(size=[w, h], roi_xyxy=list(box), window_px=side,
                            camera_check=("unknown" if not a else "pose" if a["camera"] else "zone"),
                            same_file_bytes=first["sha256"] == second["sha256"], same_rgb=identical,
                            before=first, after=second, delta=delta))
    return dict(allow_survey_change=allow_survey_change, pairs=results)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--views", nargs="+", help="Compare only these matching PNG stems")
    parser.add_argument("--allow-survey-change", action="store_true",
                        help="Permit different recorded terrain packs for a Studio edit")
    args = parser.parse_args(argv)
    try:
        report = compare(args.before, args.after, args.views,
                         allow_survey_change=args.allow_survey_change)
        print(json.dumps(report, allow_nan=False, indent=2))
    except (OSError, ValueError, TypeError, KeyError, AttributeError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
