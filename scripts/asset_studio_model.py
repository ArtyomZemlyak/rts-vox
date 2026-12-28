"""Lock physical dimensions and contact points across revisions of a visual model."""

from collections import Counter
from hashlib import sha256
from itertools import product
import json
import math
import struct

# stock_fleet.encode and render/src/model/series.rs
HULL, UPPER, PAD, Q = 254, 255, 4, 64
OCCUPIED = bytes([0] + [1] * 255)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique_pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, f"duplicate key {key!r}")
        result[key] = value
    return result


def read_json(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique_pairs)


def triple(p, label):
    require(isinstance(p, list) and len(p) == 3 and all(type(n) is int for n in p),
            f"{label} needs three integers")
    return p


def foundry_frames(body):
    if __package__:
        from . import foundry_fleet
    else:
        import foundry_fleet
    foundry_fleet.validate_body_json(body)
    parts = []
    cells = []
    for i, frame in enumerate(body["frames"]):
        parts.append(dict(size=frame["size"], mm=body["mm"], split=0 if i else body["split"],
                          attach=frame["attach"], pins=frame["pins"], barrels=frame["barrels"]))
        cells.append(bytes.fromhex(frame["cells"]))
    # Preserve the remaining role, carrier, owner and retention data without
    # copying potentially millions of encoded bytes into the review file.
    metadata = dict(kind=body["kind"], body_sha256=sha256(
        foundry_fleet.serialize_body_json(body)).hexdigest())
    return parts, cells, metadata


def volume_frames(path, parts):
    require(isinstance(parts, list) and 1 <= len(parts) <= 255,
            "expected a studio-volume JSON array or a Foundry body.json")
    total = 0
    cells = []
    with path.with_suffix(".bin").open("rb") as source:
        for i, frame in enumerate(parts):
            label = f"frames[{i}]"
            require(isinstance(frame, dict), f"{label} needs an object")
            size = triple(frame["size"], label + ".size")
            require(all(0 < n <= 255 for n in size), f"{label} dimensions outside 1..255")
            mm, split = frame["mm"], frame["split"]
            require(type(mm) is int and 0 < mm <= 65535, f"{label} invalid mm")
            require(type(split) is int and 0 <= split <= size[1], f"{label} invalid split")
            if "parent" in frame:
                parent = frame["parent"]
                require(type(parent) is int and 0 <= parent < max(i, 1),
                        f"{label} invalid parent")
            count = math.prod(size)
            raw = source.read(count)
            require(len(raw) == count and raw.count(0) < count, f"{label} truncated or empty .bin")
            total += count
            cells.append(raw)
        require(not source.read(1), "trailing .bin data")
    metadata = dict(kind=path.stem)
    for suffix in ("roles", "members"):
        extra = path.with_suffix("." + suffix)
        if extra.exists():
            require(extra.stat().st_size == total, f"{extra} size mismatch")
            metadata[suffix + "_sha256"] = sha256(extra.read_bytes()).hexdigest()
    return parts, cells, metadata


def frame_index(parts, tag):
    require(type(tag) is int and 0 <= tag <= UPPER, f"bad segment {tag}")
    index = 0 if tag in (HULL, UPPER) else tag + 1
    require(index < len(parts), f"missing segment {tag}")
    return index


def occupied(frame, cells, tag, point):
    x, y, z = point
    nx, ny, nz = frame["size"]
    if not (0 <= x < nx and 0 <= y < ny and 0 <= z < nz):
        return False
    if tag in (HULL, UPPER) and (tag == UPPER) != (0 < frame["split"] <= y):
        return False
    return bool(cells[x + nx * (y + ny * z)])


def mounts_for(path, parts, cells):
    mounts = read_json(path) if path else {}
    require(isinstance(mounts, dict), "mounts needs a map of named points")
    result = {}
    for name, point in mounts.items():
        require(name.strip() and isinstance(point, dict) and
                {"segment", "at_mm"} <= point.keys() <= {"segment", "at_mm", "owner"},
                f"{name!r} needs segment, at_mm and optional owner")
        tag = point["segment"]
        index = frame_index(parts, tag)
        frame = parts[index]
        mm = frame["mm"]
        pos = triple(point["at_mm"], name + ".at_mm")
        # On an exact face/edge/corner include every touching cell. Resolve
        # ties by linear index, with X as the fastest axis.
        ranges = [range((v - 1) // mm, v // mm + 1) for v in pos]
        touching = [list(p[::-1]) for p in product(*reversed(ranges))
                    if occupied(frame, cells[index], tag, p[::-1])]
        require(touching, f"{name} has no occupied contact on segment {tag} at {pos} mm")
        owner = triple(point.get("owner", touching[0]), name + ".owner")
        require(owner in touching, f"{name} owner {owner} is not in contact on segment {tag}")
        result[name] = dict(segment=tag, at_mm=pos, owner=owner)
    return result


def first_change(before, after, key="rig"):
    if type(before) is type(after):
        if isinstance(before, dict):
            keys = before.keys() | after.keys()
            for name in sorted(keys, key=lambda k: (k.endswith("_sha256"), k)):
                if name not in before or name not in after:
                    return f"{key}.{name} added or removed"
                change = first_change(before[name], after[name], f"{key}.{name}")
                if change:
                    return change
            return
        if isinstance(before, list):
            if len(before) != len(after):
                return f"{key} count {len(before)} -> {len(after)}"
            for i, (a, b) in enumerate(zip(before, after)):
                change = first_change(a, b, f"{key}[{i}]")
                if change:
                    return change
            return
        if before == after:
            return
    return f"{key} changed from {str(before)[:75]} to {str(after)[:75]}"


def check_vxm(path, parts, cells):
    if __package__:
        from .vxm2_to_foundry import read_frames
    else:
        from vxm2_to_foundry import read_frames
    require(path.stat().st_size <= 64 * 1024 * 1024, "VXM exceeds runtime byte budget")
    raw = path.read_bytes()
    decoded = read_frames(raw, expected_frames=len(parts))
    require(struct.unpack_from("<H", raw, 6)[0] == parts[0]["mm"], "VXM2 pitch mismatch")
    totals = dict(sliced_tris=0, intact_tris=0)
    for index, (frame, part, physical) in enumerate(zip(decoded, parts, cells)):
        require(frame["dims"] == part["size"] and frame["split"] == part["split"]
                and frame["grid"] == physical, f"VXM2 physical mismatch in frame {index}")
        if raw[4] == 3:
            require(set(frame["flags"]) == set(frame["intact_flags"]),
                    f"VXM2 material groups disagree in frame {index}")
        for key in totals:
            totals[key] += frame.get(key, 0)
    return dict(file=str(path), version=raw[4], bytes=len(raw), **totals)


def check(path, *, mounts=None, vxf=(), vxm=None, reference=None, save_reference=None):
    raw = read_json(path)
    if isinstance(raw, dict):
        parts, cells, extra = foundry_frames(raw)
    else:
        parts, cells, extra = volume_frames(path, raw)
    frames = [dict(frame, occupancy_sha256=sha256(data.translate(OCCUPIED)).hexdigest())
              for frame, data in zip(parts, cells)]
    rig = dict(schema="studio-rig/1", frames=frames, mounts=mounts_for(mounts, parts, cells), **extra)
    layers = [read_vxf(pack, parts, cells) for pack in vxf]
    if vxm:
        require(isinstance(raw, dict), "--vxm requires the role and finish codes from Foundry body.json")
        layers.append(check_vxm(vxm, parts, cells))
    if reference:
        change = first_change(read_json(reference), rig)
        if change:
            raise ValueError(f"{reference} mismatch at {change}")
    if save_reference:
        encoded = json.dumps(rig, sort_keys=True, indent=2, allow_nan=False)
        with save_reference.open("x", encoding="utf-8") as output:
            output.write(encoded + "\n")
    return rig, layers


class Reader:
    """VXF1 envelope and VXA1 owner tables from series.rs and polygon.rs."""

    def __init__(self, data):
        self.data = memoryview(data)
        self.at = 0

    def take(self, n):
        self.at += n
        if self.at > len(self.data):
            raise ValueError("truncated VXF payload")
        return self.data[self.at - n:self.at]

    def read(self, fmt):
        return struct.unpack("<" + fmt, self.take(struct.calcsize("<" + fmt)))

    def faces(self, vertices, cells, owner=None):
        count, = self.read("H")
        if owner is None:
            require(count >= 4, "incomplete VXF solid")
        triangles = 0
        for _ in range(count):
            if owner is not None:
                other, = self.read("H")
                require(other == 65535 or (other != owner and other < cells), "bad cut neighbour")
            raw = self.take(1)[0]
            n = raw & 127 if owner is None else raw
            require(n >= 3 and max(self.read(f"{n}H")) < vertices, "bad face indices")
            if n == raw:
                triangles += n - 2
        return triangles

    def solid(self, expanded, count):
        material, n = self.read("BH")
        require(1 <= material <= 15 and n >= 4, "bad VXF finish or vertex count")
        for p in struct.iter_unpack("<3H", self.take(n * 6)):
            if any(v > 4 * Q * axis for v, axis in zip(p, expanded)):
                raise ValueError("VXF vertex outside padded frame")
        triangles = self.faces(n, count)
        portions, = self.read("H")
        require(0 < portions <= count, "bad portion count")
        previous = -1
        for _ in range(portions):
            owner, = self.read("H")
            require(previous < owner < count, f"invalid VXF portion owner {owner}")
            previous = owner
            self.faces(n, count, owner)
        return material, triangles

    def layer(self, tag, frame, cells):
        magic, nx, ny, nz, groups, q, count = self.read("4s3BBHH")
        require((magic, groups, q) == (b"VXA1", 1, Q) and 0 < count < 65535,
                f"segment {tag} invalid VXA1 layer")
        expanded = nx, ny, nz
        require(tuple(n + 2 * PAD for n in frame["size"]) == expanded,
                f"segment {tag} padded grid mismatch")
        previous = -1
        table = self.take(count * 5)
        for pos, role in struct.iter_unpack("<IB", table):
            require(previous < pos < nx * ny * nz and role == 17, "bad VXF owner table")
            previous = pos
            cell = (pos % nx - PAD, pos // nx % ny - PAD, pos // (nx * ny) - PAD)
            if not occupied(frame, cells, tag, cell):
                raise ValueError(f"VXF owner {cell} absent from segment {tag}")
        solids, = self.read("I")
        require(0 < solids <= 65535, "bad VXF solid count")
        finishes = Counter()
        triangles = 0
        for _ in range(solids):
            finish, n = self.solid(expanded, count)
            finishes[finish] += 1
            triangles += n
        require(self.take(4) == b"\x01S\x01S" and self.at == len(self.data), "bad VXA1 ending")
        return dict(segment=tag, owners=count, owner_sha256=sha256(table).hexdigest(),
                    triangles=triangles, solids=solids, solids_by_finish=dict(sorted(finishes.items())))


def read_vxf(path, parts, cells):
    require(path.stat().st_size <= 64 * 1024 * 1024, "VXF exceeds runtime byte budget")
    reader = Reader(path.read_bytes())
    magic, count = reader.read("4sB")
    require(magic == b"VXF1" and count, "expected a nonempty VXF1")
    layers = {}
    for _ in range(count):
        tag, nx, ny, nz, mm, length = reader.read("B3BHI")
        require(tag not in layers, f"duplicate VXF segment {tag}")
        index = frame_index(parts, tag)
        frame = parts[index]
        require([nx, ny, nz] == frame["size"] and mm == frame["mm"],
                f"segment {tag} VXF size or pitch mismatch")
        layers[tag] = Reader(reader.take(length)).layer(tag, frame, cells[index])
    require(reader.at == len(reader.data), "trailing VXF bytes")
    return dict(file=str(path), bytes=reader.at, vxf_sha256=sha256(reader.data).hexdigest(),
                layers=list(layers.values()))
