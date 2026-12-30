"""Check tree-only changes against the published WKM3. Optionally patch just tree records."""
import argparse
import math
from pathlib import Path
import struct

from scripts.world_recipes import range_industrial
from scripts.audit_needle_light import counts

VERTEX = struct.Struct("<8fI")
HEADER = struct.Struct("<ffBBI")


def records(data):
    if data[:4] != b"WKM3":
        raise ValueError("Expected WKM3")
    i = 4
    while i < len(data):
        size, = struct.unpack_from("<H", data, i)
        i += 2
        name = data[i:i + size].decode("ascii")
        i += size
        header = data[i:i + HEADER.size]
        n = HEADER.unpack(header)[-1]
        i += HEADER.size
        stop = i + n * VERTEX.size
        if stop > len(data):
            raise ValueError("Truncated WKM3")
        yield name, header, i, stop
        i = stop


def mask(rows, texels, side, bearing, elevation):
    # Orthographic alpha occupancy, nearest mip 0. Same framing on both sides.
    cos, sin = math.cos, math.sin
    frame = []
    for x, y, z, _, _, _, u, v, _ in rows:
        across = x * cos(bearing) - z * sin(bearing)
        depth = z * cos(bearing) + x * sin(bearing)
        up = (y - .52) * cos(elevation) - depth * sin(elevation)
        frame.append((64 + 68 * across, 64 + 68 * up, (side-1)*u, (side-1)*v))
    visible = set()
    for k in range(0, len(frame), 3):
        (x,y,u,v), (a,b,c,d), (i,j,r,s) = frame[k:k+3]
        left, right = math.ceil(min(x,a,i)), math.floor(max(x,a,i))
        low, high = math.ceil(min(y,b,j)), math.floor(max(y,b,j))
        a,b,c,d = a-x,b-y,c-u,d-v
        i,j,r,s = i-x,j-y,r-u,s-v
        det = a*j - i*b
        if abs(det) < .000001:
            continue
        for row in range(low, high+1):
            for col in range(left, right+1):
                if (col,row) in visible:
                    continue
                q = ((col-x)*j - (row-y)*i)/det
                p = (a*(row-y) - b*(col-x))/det
                if q >= 0 and p >= 0 and p+q <= 1:
                    uv = round(u+c*q+r*p) + side * round(v+d*q+s*p)
                    if texels[uv] >= 108:
                        visible.add((col,row))
    return len(visible)


def check_clusters(rows):
    # WKM3 is float32. Each cluster starts with five 4-triangle
    # blades and ends in nine 2-triangle offshoots.
    def root(card):
        return tuple((a+b)*.5 for a,b in zip(card[0][:3], card[1][:3]))

    for k in range(0, len(rows), 114):
        anchor = root(rows[k:k+2])
        for i in range(5):
            start = k + i*12
            fan = rows[start:start+12]
            if math.dist(root(fan), anchor) > 1e-6:
                raise ValueError("Split at woody fork")
            elbow = fan[2][:3]
            end = root(fan[6:])
            chord = tuple(.47*a+.53*b for a,b in zip(anchor, end))
            if elbow[1] - chord[1] < .004:
                raise ValueError("Flattened broadleaf rib")
            for j in range(i, 9, 5):
                start = k + 60 + j*6
                if math.dist(root(rows[start:start+2]), elbow) > 1e-6:
                    raise ValueError("Detached terminal shoot")


def check(path, write):
    data = path.read_bytes()
    needles = path.with_name("range-needles.rgba").read_bytes()[3:1024**2*4:4]
    leaves = path.with_name("range-leaves.rgba").read_bytes()[3:512**2*4:4]
    source = {name: (hdr,start,stop) for name,hdr,start,stop in records(data)}
    changed = {}
    old_cost = new_cost = 0
    all_tri = 0
    for name, rough, metal, surface, flags, vertices in range_industrial.tree_modules():
        hdr, start, stop = source[name]
        if hdr != HEADER.pack(rough, metal, surface, flags, len(vertices)):
            raise ValueError(f"Material or triangle count differs for {name}")
        old = data[start:stop]
        new = b"".join(VERTEX.pack(*v) for v in vertices)
        if old != new:
            changed[name] = new
        if name.endswith(("_far", "_bark")) and old != new:
            raise ValueError(f"Unrelated change to {name}")
        all_tri += len(vertices)//3
        if not flags:
            continue
        before, after = [list(VERTEX.iter_unpack(buf)) for buf in (old, new)]
        for v in after:
            if not (all(math.isfinite(n) for n in v)
                    and all(0 <= n <= 1 for n in v[6:8])
                    and abs(math.hypot(*v[3:6])-1) < 1e-5):
                raise ValueError(f"Invalid vertex in {name}")
        broad = name in ("range_birch", "range_ash")
        if broad:
            check_clusters(after)
        if not broad:
            old_cost += counts(before)[3]
            new_cost += counts(after)[3]
            if name.endswith("_far"):
                continue
        texels, side = (leaves, 512) if broad else (needles, 1024)
        ext = lambda rows: [round(fn(v[i] for v in rows),3) for i in range(3) for fn in (min,max)]
        if not broad and ext(before) != ext(after):
            raise ValueError(f"Bounds changed on {name}")
        views = [(0.,0.), (1.33,.19), (.64,.84)]
        pixels = [[mask(rows, texels, side, a, b) for a,b in views] for rows in (before, after)]
        print(name, *pixels, f"{sum(pixels[1])/sum(pixels[0]):.3f}")
        if broad:
            print("bounds", ext(before), ext(after))
        if not .90 <= sum(pixels[1])/sum(pixels[0]) <= 1.10:
            raise ValueError(f"Large coverage change to {name}")
    if new_cost > 1.02 * old_cost:
        raise ValueError("Large increase in needle vertex storage")
    print("welded needle vertices", old_cost, new_cost, "total tree triangles", all_tri)
    print("changed WKM3 records", len(changed))
    if write and changed:
        repaired = bytearray(data)
        for name, buf in changed.items():
            _, start, stop = source[name]
            repaired[start:stop] = buf
        if path.read_bytes() != data:
            raise RuntimeError("Input changed during audit")
        temp = path.with_suffix(".trees.tmp")
        with temp.open("xb") as stream:
            stream.write(repaired)
        temp.replace(path)
        print("updated", path)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    check(range_industrial.DEST, args.write)
