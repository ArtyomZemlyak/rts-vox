"""Evaluate combat frames with and without history against same-tick 4K.

The reference is a box-filtered post-tonemap capture, not ground truth.
A previous-frame preference is a diagnostic on changing regions only.
"""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys

import numpy as np

if __package__:
    from . import range_review as review, range_views as views, world_motion as motion
    from .world_files import finish
else:
    import range_review as review
    import range_views as views
    import world_motion as motion
    from world_files import finish


def blocks(y, step):
    h, w = y.shape
    if step <= 0 or h % step or w % step:
        raise ValueError("Block must divide frame")
    return motion.inner(y.reshape(h//step, step, w//step, step).mean(axis=(1, 3)))


def transitions(image, current, previous):
    if image.shape != current.shape or previous.shape != current.shape:
        raise ValueError("Mismatched blocks")
    delta = np.abs(current - previous)
    changing, stable = delta > 24., delta <= 1.
    error = np.abs(image - current)
    earlier = np.abs(image - previous)
    return dict(changing=int(changing.sum()), changing_error=float(error[changing].sum(dtype="d")),
                previous_preferred=int(((earlier+3. < error) & changing).sum()),
                stable=int(stable.sum()), stable_error=float(error[stable].sum(dtype="d")))


def aggregate(rows):
    if not rows:
        raise ValueError("No complete transition")

    def total(key):
        return sum(row[key] for row in rows)

    def ratio(key, count):
        return round(total(key)/total(count), 5) if total(count) else None

    point = dict(changing=total("changing"), changing_mae=ratio("changing_error", "changing"),
                 earlier_share=ratio("previous_preferred", "changing"), stable=total("stable"),
                 stable_mae=ratio("stable_error", "stable"))
    for key in ("detail_error", "detail_ratio", "detail_cosine", "luma_error"):
        values = [row[key] for row in rows if row.get(key) is not None]
        if values:
            point[key] = round(sum(values)/len(values), 5)
    return point


def inspect(folders, inputs):
    spec = None
    for name, folder in folders.items():
        size = review.SIZES["4K" if name == "high" else "gallery"]
        entry = review.validate_clip(folder, inputs, "temporal" if name == "temporal" else "spatial", size)
        review.require(spec is None or spec == entry, f"Combat timelines differ at {name}")
        spec = entry
    return spec


def analyze(folders, count):
    rows = {name: [] for name in ("spatial", "temporal")}
    hashes = {name: sha256() for name in folders}
    previous = None
    for tick in range(1, count+1):
        def read(name):
            path = folders[name]/"battle"/f"{tick:04}.png"
            hashes[name].update(bytes.fromhex(views.fingerprint(path)))
            return motion.read_luma(path)

        high = read("high")
        if high.shape != review.SIZES["4K"][::-1]:
            raise ValueError(f"Bad reference size at {tick}")
        current = blocks(high, 8)
        for name in rows:
            image = read(name)
            if image.shape != review.SIZES["gallery"][::-1]:
                raise ValueError(f"Bad {name} size at {tick}")
            if previous is not None:
                row = transitions(blocks(image, 4), current, previous)
                rows[name].append(dict(tick=tick, **motion.fidelity(image, high), **row))
        previous = current
        if tick % 30 == 0:
            print(tick, "ticks measured", flush=True)
    return {key: value.hexdigest() for key, value in hashes.items()}, rows

def gallery(root, folders, timeline):
    previews, comparisons, reference = [], [], []

    def photo(key, event):
        path = folders[key]/"battle"/f"{event}.png"
        preview = path.with_suffix(".preview.jpg")
        if not preview.is_file() or preview.stat().st_mtime_ns < path.stat().st_mtime_ns:
            previews.append(str(path))
        return dict(image=Path(os.path.relpath(path, root)).as_posix(),
                    preview=Path(os.path.relpath(preview, root)).as_posix(),
                    size=views.png_size(path))

    for name, title in views.EVENTS.items():
        tick = timeline["event_ticks"][name]
        label = f"{title} · такт {tick}"
        comparisons.append(dict(id=name, title=label, before=photo("spatial", name),
                                description="Слева без истории, справа с TAA. Кадры после тональной компрессии.",
                                **photo("temporal", name)))
        reference.append(dict(id=name, title=label, camera=timeline["camera"], **photo("high", name)))
    if previews:
        subprocess.run([sys.executable, "-B", str(views.ROOT/"scripts/image-preview.py"), *previews,
                        "--max-dimension", "1440"], check=True, stdout=subprocess.DEVNULL)
    views.write_page(root/"index.html", [
        dict(id="compare", title="Бой · 1080p", previous="Без истории", current="С TAA",
             images=comparisons),
        dict(id="high", title="Сверка · 4K", images=reference),
    ])


def run(home, exe):
    action = home/"action"
    folders = {"spatial": home/"film", "temporal": action/"history", "high": action/"high"}
    inputs = {path.name: views.fingerprint(path) for path in (exe, home/"frontline.ron")}
    spec = inspect(folders, inputs)
    hashes, rows = analyze(folders, spec["count"])
    summary = {k: aggregate(series) for k, series in rows.items()}
    packet = dict(inputs=inputs, sequence_sha256=hashes, combat=spec, results=summary,
                  settings=dict(block_size=4, reference_scale=2, change_above=24,
                                stable_at_most=1, preference_margin=3, skip_first_tick=True),
                  rows=rows)
    print(summary, flush=True)
    gallery(action, folders, spec["timeline"][0])
    packet["page"] = views.fingerprint(action/"index.html")
    data = json.dumps(packet, allow_nan=False, sort_keys=True, indent=2)+"\n"
    finish([(action/"motion.json", data.encode())])


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--out", type=Path, default=review.OUT)
    cli.add_argument("--exe", type=Path, default=views.EXE)
    args = cli.parse_args()
    run(args.out.resolve(), args.exe.resolve())
