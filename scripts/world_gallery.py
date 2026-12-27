"""Publish a small offline comparison from recorded views, without running the client.

Accept world_build .view.json sidecars or the per-run meta.json used by rail_views.
Recreate every JPEG in scratch space from the checked PNG. No viewer or source
image depends on an external path once the gallery is copied to another machine.
"""
import argparse
from hashlib import sha256
import json
import math
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

if __package__:
    from . import range_views as viewer, rail_views
else:
    import range_views as viewer
    import rail_views


def capture_info(folder):
    by_view = {}
    meta = folder/"meta.json"
    if meta.is_file():
        group = json.loads(meta.read_bytes())
        sources = [k for k in ("scene", "snapshot") if k in group]
        if len(sources) != 1:
            raise ValueError(f"Expected a single source in {meta}")
        source, = sources
        for key, pose in group["views"].items():
            by_view[key] = dict(
                source=source, source_hash=group[source], camera=pose, zone=group.get("zone"),
                dimensions=group["size"], look=group["look"], aa=group["aa"],
                hud=group.get("hud", False), geo_tier=group.get("geo_tier", 0),
                image_hash=group["sha256"][key], exe=group["exe"],
                survey=group.get("survey"), trial=group.get("trial"))
    for path in sorted(folder.glob("*.view.json")):
        key = path.name[:-len(".view.json")]
        if key in by_view:
            raise ValueError(f"Ambiguous source for {key} in {folder}")
        row = json.loads(path.read_bytes())
        by_view[key] = dict(
            source="scene", source_hash=row["scene_sha256"], camera=row["camera"],
            zone=row["zone"], dimensions=row["dimensions"], look=row["look"],
            aa=row["aa"], hud=False, geo_tier=0, image_hash=row["image_sha256"],
            exe=row["exe_sha256"], survey=row["survey_sha256"], trial=None)
    if not by_view:
        raise ValueError(f"No recorded cameras in {folder}")
    return by_view


def validate(key, row):
    pose = row["camera"]
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_-]*", key):
        raise ValueError(f"Invalid frame name {key}")
    if pose is None:
        if key != "zone" or type(row["zone"]) is not int:
            raise ValueError("An implicit pose requires a recorded zone")
    elif (not isinstance(pose, list) or len(pose) != 8
          or any(type(v) not in (int, float) or not math.isfinite(v) for v in pose)
          or pose[:3] == pose[3:6] or pose[6] < 0 or not 0 < pose[7] < 180):
        raise ValueError(f"Invalid camera {key}")
    for field in ("source_hash", "image_hash", "exe", "survey"):
        if not (field == "survey" and row[field] is None):
            if not isinstance(row[field], str) or not re.fullmatch("[a-f0-9]{64}", row[field]):
                raise ValueError(f"Invalid {field} for {key}")
    if row["aa"] not in ("spatial", "temporal") or row["look"] not in viewer.LOOKS:
        raise ValueError(f"Missing view settings for {key}")


def normalise_forest(layout):
    """Remove only the planting mode and stem heights in a generated woodland.

    Keep the number, footprints, order, falloff, density and habitat size
    of all stands fixed. Any other difference must fail the layout check.
    """
    header = b"    forest_regions: Some([\n"
    command = b"    scattered_forest: true,\n"
    if layout.count(header) != 1 or layout.count(command) > 1:
        raise ValueError("Expected one generated woodland")
    layout = layout.replace(command+header,header)
    start, body = layout.split(header,1)
    if command in layout or b"\n    ])," not in body:
        raise ValueError("Invalid generated woodland")
    rows, rest = body.split(b"\n    ]),",1)
    heights = re.compile(rb', tree_height: Some\(\(([0-9]+), ([0-9]+)\)\), habitat: ""\),$')

    def normalise(row):
        m = heights.search(row)
        if not m or not row.startswith(b"        (min: (") or not 16 <= int(m[1]) <= int(m[2]) <= 70:
            raise ValueError("Invalid generated forest height")
        return row[:m.start()] + b', habitat: ""),'

    return start+header+b"\n".join(normalise(row) for row in rows.split(b"\n"))+b"\n    ]),"+rest


def terrain_stamps(pair, *, forest=False, headland=False):
    """Match two recorded RON files, permitting only compatible terrain grids.

    Keep camera metadata, units, forest extents, roads and kit instances fixed.
    The two hashes remain distinct and are attached to every published frame.
    """
    if pair is None:
        if forest or headland:
            raise ValueError("A forest comparison requires both terrain revisions")
        return None
    if len(pair) != 2:
        raise ValueError("Supply both versions of the terrain")
    if headland:
        if forest:
            raise ValueError("Keep the old planting mode when comparing the north relief")
        if __package__:
            from . import proving_ground as pg
        else:
            import proving_ground as pg
        frames = [path.read_bytes() for path in pair]
        pg.validate_headland_revision(*(b.replace(b"\r\n",b"\n") for b in frames))
        return tuple(sha256(b).hexdigest() for b in frames)
    fields = re.compile(rb'\b(packed|habitat): "([0-9a-f]+)"')

    def describe(path):
        data = path.read_bytes()
        stamp = sha256(data).hexdigest()
        shape = [(m[1], len(m[2])) for m in fields.finditer(data)]
        if sum(k == b"packed" for k,_ in shape) != 1:
            raise ValueError("Expected one packed terrain")
        layout = fields.sub(rb'\1: ""',data.replace(b"\r\n",b"\n"))
        return stamp, shape, normalise_forest(layout) if forest else layout

    a, b = [describe(path) for path in pair]
    if a[0] == b[0] or a[1:] != b[1:]:
        raise ValueError("Expected two terrain revisions with a common layout")
    return a[0], b[0]


def prepare(pair, keys, *, terrain=None):
    a, b = [capture_info(p) for p in pair]
    if keys is None and a.keys() != b.keys():
        raise ValueError("The camera sets differ. Select explicit matching views with --views.")
    keys = list(a) if keys is None else list(keys)
    if not keys or len(set(k.lower() for k in keys)) != len(keys):
        raise ValueError("Expected distinct cameras")
    records = {}
    for key in keys:
        if key not in a or key not in b:
            raise ValueError(f"Missing view {key}")
        for row in (a[key], b[key]):
            validate(key, row)
        stamps = (a[key]["source_hash"], b[key]["source_hash"])
        if terrain is not None:
            if (a[key]["source"] != "scene" or stamps != terrain
                    or a[key]["camera"] is None):
                raise ValueError(f"Unverified terrain change for {key}")
        elif stamps[0] != stamps[1]:
            raise ValueError(f"Different source_hash for {key}")
        for field in ("source", "camera", "zone", "dimensions",
                      "look", "aa", "hud", "geo_tier"):
            if a[key][field] != b[key][field]:
                raise ValueError(f"Different {field} for {key}")
        records[key] = (a[key], b[key])
    if len({r[0]["look"] for r in records.values()}) != 1:
        raise ValueError("Use one light rig per pair")
    return records


def collect(pair, keys, scratch, *, terrain=None):
    records = prepare(pair, keys, terrain=terrain)
    for key, rows in records.items():
        for folder, row in zip(pair, rows):
            target = scratch/(row["image_hash"]+".png")
            src = folder/(key+".png")
            if target.is_file():
                if viewer.fingerprint(src) != row["image_hash"]:
                    raise ValueError(f"Changed image {src}")
            else:
                shutil.copyfile(src, target)
                if viewer.fingerprint(target) != row["image_hash"]:
                    raise ValueError(f"Changed image {src}")
            width, height = viewer.png_size(target)
            if min(width, height) <= 0 or f"{width},{height}" != row["dimensions"]:
                raise ValueError(f"Unexpected size for {src}")
    return records


def thumbnails(scratch, paths):
    # Use the standard companion generator in bounded batches (Windows argv).
    for start in range(0, len(paths), 16):
        subprocess.run([sys.executable, "-B", str(viewer.ROOT/"scripts/image-preview.py"),
                        *paths[start:start+16], "--max-dimension", "1088"],
                       cwd=scratch, check=True, stdout=subprocess.DEVNULL)


def collect_history(folder, latest, batch, scratch, *, terrain):
    """Match only available poses. A reused ID with different settings is an error."""
    available = capture_info(folder)
    keys = [key for key in batch if key in available]
    if not keys:
        raise ValueError(f"No matching historical views in {folder}")
    checked = collect((folder, latest), keys, scratch, terrain=terrain)
    # collect reads sidecars again. Never mix two snapshots if a capture was
    # replaced while the first pair was being copied.
    if any(row[1] != batch[key][1] for key, row in checked.items()):
        raise ValueError("Current frames changed while matching history")
    return {key: row[0] for key, row in checked.items()}


def build(pairs, out, *, keys=None, previous="До", current="После", title="Полигон",
          terrain_revision=None, atlas_survey=None, forest_revision=False, headland_revision=False,
          history=None, history_revision=None, history_name="Начало"):
    if not pairs or not previous or not current or previous == current:
        raise ValueError("Name the two versions and supply at least one pair")
    if history is not None:
        if len(history) != len(pairs) or not history_name or history_name in (previous, current):
            raise ValueError("Supply a distinct history label and one folder per pair")
    elif history_revision is not None:
        raise ValueError("A historical terrain revision requires historical frames")
    sources = [folder for pair in pairs for folder in pair] + list(history or ())
    if any(out.resolve() == folder.resolve() for folder in sources):
        raise ValueError("Keep the gallery separate from the captured frames")
    frames, audit = [], []
    with tempfile.TemporaryDirectory() as work:
        scratch = Path(work)
        if forest_revision and terrain_revision is None and history_revision is None:
            raise ValueError("A forest comparison requires terrain revisions")
        terrain = terrain_stamps(terrain_revision,
                                 forest=forest_revision and terrain_revision is not None,
                                 headland=headland_revision)
        batches = [collect(pair, keys, scratch, terrain=terrain) for pair in pairs]
        extras = {}
        if history is not None:
            earlier = terrain_stamps(history_revision,
                                     forest=forest_revision and history_revision is not None)
            old = [collect_history(folder, pair[1], batch, scratch, terrain=earlier)
                   for folder, pair, batch in zip(history, pairs, batches)]
            extras["history_name"] = history_name
        if atlas_survey is not None:
            if __package__:
                from . import range_atlas
            else:
                import range_atlas
            extras["atlas"], charts = range_atlas.build(atlas_survey, batches)
        pics = sorted(scratch.glob("*.png"))
        thumbnails(scratch, pics)
        out.mkdir(parents=True, exist_ok=True)
        if atlas_survey is not None:
            range_atlas.publish(out, charts)
        images = {}
        for original in pics:
            preview = original.with_suffix(".preview.jpg")
            digest = viewer.fingerprint(preview)
            name = digest[:24] + ".jpg"
            images[original.stem] = dict(image=name, preview=name, preview_sha256=digest)
            viewer.publish(out/name, preview.read_bytes())
        for i, batch in enumerate(batches):
            look = next(iter(batch.values()))[0]["look"]
            label = viewer.LOOKS.get(look, look)
            photos = []
            for key, (a, b) in batch.items():
                names = rail_views.ROUTE if b["source"] == "snapshot" else viewer.STUDY_VIEWS
                fallback = f'Зона {b["zone"]}' if key == "zone" else key
                subject = names[key][0] if key in names else fallback
                left, right = [images[r["image_hash"]] for r in (a, b)]
                photos.append(dict(id=key, title=subject, camera=b["camera"],
                                   size=list(map(int, b["dimensions"].split(","))),
                                   before=left, **right))
                audit.append(dict(group=i, view=key, before={**a, **left}, after={**b, **right}))
                if history is not None and key in old[i]:
                    row = old[i][key]
                    image = dict(images[row["image_hash"]], stage=history_name)
                    photos[-1]["history"] = image
                    audit[-1]["history"] = {**row, **image}
            frames.append(dict(id=f"pair{i+1}", title=label, images=photos,
                               previous=previous, current=current))
    comparison = ("Позы камер совпадают" if all(p["before"]["camera"] for p in audit)
                  else "Для камер без позы проверен номер зоны")
    if history is not None:
        comparison += " · B и H меняют исходный кадр"
    if terrain or history_revision is not None:
        comparison += (" · северный мыс и его лес при одной планировке" if headland_revision
                       else " · менялись рельеф и лес при одной планировке" if forest_revision
                       else " · две версии рельефа при одной планировке")
    frames[0].update(brand=title, previewOnly=True, **extras,
                     note=comparison+" · размер указан для исходного кадра · ссылки открывают JPG")
    viewer.publish(out/"manifest.json", (json.dumps(dict(previous=previous, current=current,
                   frames=audit, **extras), ensure_ascii=False, indent=2, allow_nan=False)+"\n").encode())
    viewer.write_page(out/"index.html", frames)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--pair", nargs=2, type=Path, action="append", required=True,
                     metavar=("BEFORE", "AFTER"))
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--history", type=Path, action="append", metavar="FOLDER",
                     help="Optional earlier capture per pair, in pair order. Subsets allowed.")
    cli.add_argument("--history-name", default="Начало")
    cli.add_argument("--history-terrain-revision", nargs=2, type=Path,
                     metavar=("EARLY_RON", "AFTER_RON"),
                     help="Compare an earlier terrain with the same current frames")
    cli.add_argument("--terrain-revision", nargs=2, type=Path, metavar=("BEFORE_RON","AFTER_RON"),
                     help="Compare changed height and habitat samples with an identical layout")
    cli.add_argument("--forest-revision", action="store_true",
                     help="Also allow stem heights and spacing to change on generated stands")
    cli.add_argument("--headland-revision", action="store_true",
                     help="Check the published north patch and western trees against the previous RON")
    cli.add_argument("--atlas-survey", type=Path,
                     help="Add an interactive field map using the exact AFTER ground survey")
    selection = cli.add_mutually_exclusive_group()
    selection.add_argument("--views", nargs="+")
    selection.add_argument("--route", choices=viewer.ROUTES)
    cli.add_argument("--title", default="Полигон")
    cli.add_argument("--left", default="До")
    cli.add_argument("--right", default="После")
    args = cli.parse_args()
    keys = viewer.ROUTES[args.route] if args.route else args.views
    build(args.pair, args.out, keys=keys, title=args.title,
          previous=args.left, current=args.right, terrain_revision=args.terrain_revision,
          atlas_survey=args.atlas_survey, forest_revision=args.forest_revision,
          headland_revision=args.headland_revision,
          history=args.history, history_name=args.history_name,
          history_revision=args.history_terrain_revision)
