"""Check a paused multi-view FOREST_RAYS witness, or explain the old PG opening shot."""
import argparse
import json
import math
from pathlib import Path
import re
import struct


def opening(root, meta):
    """Conservative horizontal exclusion for the original audit33a playhome view."""
    camera = json.loads(meta.read_text(encoding="utf8"))["views"]["playhome"]
    ex, ey, ez, tx, ty, tz, height, _ = camera
    aspect = 16/9
    dx, dz = tx-ex, tz-ez
    horizontal = math.hypot(dx, dz)
    # window_height_limit for the 1280 x 1280 terrain window
    slope = math.dist(camera[:3], camera[3:6]) / abs(ey-ty)
    extent = max(aspect*abs(dz)+slope*abs(dx), aspect*abs(dx)+slope*abs(dz)) / horizontal
    local = (1280-16)/extent
    assert 2*local <= height <= 4*900
    print(f"playhome ortho {height} dm, local {local:.3f} dm, canopy handoff 32/32")
    scene = (root/"data/range-proving-ground-v2.ron").read_text(encoding="utf8")
    rows = [tuple(map(int, m)) for m in re.findall(
        r"\(min: \(([-\d]+),([-\d]+),([-\d]+)\), max: \(([-\d]+),([-\d]+),([-\d]+)\), material: (\d+)\)", scene)]
    roots = []
    for i, (x, y, z, u, v, w, kind) in enumerate(rows[:-3]):
        if kind == 5 and all(b[-1] == 4 for b in rows[i+1:i+4]):
            roots.append(((x+u)//2, (z+w)//2, rows[i+1][3] - rows[i+1][0]))
    assert len(roots) == 64
    edge = height*aspect/2 + 602
    gap = min(abs((x-tx)*dz-(z-tz)*dx)/horizontal-edge for x,z,_ in roots)

    # Include centre displacement, arbitrary rotation, absolute AABB transform
    # and maximal jitter. The fallback sphere has radius 128 dm.
    data = (root/"data/asset-studio/world/range-industrial.bin").read_bytes()
    assert data[:4] == b"WKM3"
    start = 4
    reach = 128.
    width = max(d for _,_,d in roots) * 1.28 * 1.18
    assets = 0
    while start < len(data):
        length, = struct.unpack_from("<H", data, start)
        name = data[start+2:start+2+length].decode()
        start += 2+length
        n, = struct.unpack_from("<I", data, start+10)
        start += 14
        end = start+36*n
        if name in {"range_ash", "range_birch", "range_ash_bark", "range_birch_bark"}:
            assets += 1
            xyz = struct.iter_unpack("<3f24x", data[start:end])
            extents = [(min(v),max(v)) for v in zip(*xyz)]
            center = math.hypot(*[(lo+hi)*s/2 for (lo,hi),s in zip(extents,(width,70,width))])
            # Triangle inequality applied to three columns of a rotated AABB.
            radius = sum((hi-lo)*s/2 for (lo,hi),s in zip(extents,(width,70,width)))
            reach = max(reach, center + radius + 1.)
        start = end
    assert assets == 4 and gap > reach
    print(f"64 broadleaf roots, gap beyond expanded view {gap:.2f} dm, conservative reach {reach:.2f} dm")


def verify(log):
    text = log.read_text(encoding="utf8", errors="replace")
    terrain = dict(re.findall(r"^TERRAIN_FRAME index=(\d+) origin=(\S+)", text, re.M))
    frames = {}
    for line in text.splitlines():
        if not line.startswith("FOREST_RAYS "):
            continue
        row = dict(word.split("=", 1) for word in line.split()[1:])
        i = row["index"]
        if i == "live":
            continue
        assert i not in frames, f"duplicate {i}"
        assert row["blocked"] == "none", line
        assert int(row["fringe_bytes"]) <= 6*1024*1024, line
        submitted = 0
        for part in ("needles", "broadleaf"):
            accepted, inherited, total = map(int, row[part].split("/"))
            assert 0 <= int(row["outside_"+part]) <= accepted <= inherited <= total, line
            submitted += accepted
        fringe, candidates = map(int, row["fringe"].split("/"))
        assert int(row["outside_fringe"]) <= fringe <= min(256, candidates), line
        assert int(row["outside_pages"]) <= int(row["pages"]), line
        submitted += fringe + sum(int(row[k]) for k in ("pages","timber","stumps"))
        assert submitted <= int(row["instances"]), line
        frames[i] = row
    assert frames, "Missing numbered FOREST_RAYS lines. Use RTS_VOX_FOREST_PROOF=1 and paused captures."
    if terrain:
        assert frames.keys() == terrain.keys()
        assert all(terrain[i] == row["origin"] for i,row in frames.items())
    for key in ("needles", "broadleaf", "timber", "pages", "fringe", "outside_needles", "outside_pages", "outside_fringe"):
        present = [i for i,row in frames.items() if int(row[key].split("/")[0])]
        print(key, len(present), "frames, first", present[0] if present else "none")
    print("CPU submission evidence only. Check PT_LIGHT and RT_WATER pass lines separately.")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    p.add_argument("--playhome-meta", type=Path)
    p.add_argument("--log", type=Path)
    args = p.parse_args()
    if not (args.playhome_meta or args.log):
        p.error("supply --log or --playhome-meta")
    if args.playhome_meta:
        opening(args.root, args.playhome_meta)
    if args.log:
        verify(args.log)
