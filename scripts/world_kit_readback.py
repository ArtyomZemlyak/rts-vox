"""Independent world-kit decoder, including winding and half-open owner checks."""
import hashlib
import json
import math
import re
import struct


def verify(folder):
    manifest = json.loads((folder / "manifest.json").read_bytes())
    if (manifest["schema"], manifest["world_mm"], manifest["vertex_stride"], manifest["tile_size"]) != ("world-kit/1", 100, 28, 128):
        raise ValueError("world kit ABI")
    for name in ("mesh.bin", "owners.bin", "scene.ron", "world.json", "tiles/index.json", "inspection.html"):
        data = (folder / name).read_bytes()
        if len(data) != manifest["bytes"][name] or hashlib.sha256(data).hexdigest() != manifest["sha256"][name]:
            raise ValueError(f"{name} checksum")
    raw = (folder / "mesh.bin").read_bytes()
    if raw[:4] != b"WKM1":
        raise ValueError("mesh header")
    at, names = 4, set()
    while at < len(raw):
        label, r, m, t, n = struct.unpack_from("<16sfffI", raw, at)
        at += 32
        name = label.rstrip(b"\0").decode()
        if not n or n % 3 or name in names or not all(0 <= v <= 1 for v in (r, m, t)):
            raise ValueError("invalid mesh")
        names.add(name)
        for _ in range(n//3):
            a, b, c = [struct.unpack_from("<ffffffI", raw, at+28*j) for j in range(3)]
            at += 84
            if not all(math.isfinite(x) and abs(x) <= 2 for x in (*a[:6], *b[:6], *c[:6])):
                raise ValueError("nonfinite/bounds")
            u, v = [[p[i]-a[i] for i in range(3)] for p in (b, c)]
            cross = [u[i-2]*v[i-1]-v[i-2]*u[i-1] for i in range(3)]
            if any(abs(math.hypot(*p[3:6])-1) > .001 or
                   sum(x*y for x, y in zip(cross, p[3:6])) <= 0 for p in (a, b, c)):
                raise ValueError("normal/winding")
    owners = json.loads((folder / "owners.bin").read_bytes())
    spec = json.loads((folder / "world.json").read_bytes())
    scene = re.sub(r"//[^\n]*", "", (folder / "scene.ron").read_text("utf8"))
    body = re.split(r"\bblocks\s*:\s*\[", scene, maxsplit=1)[1].split("]", 1)[0]
    blocks = [list(map(int, re.findall(r"-?\d+", item))) for item in re.split(r"\bmin\s*:", body)[1:]]
    if not blocks or blocks != owners["blocks"] or owners["ground"] != manifest["ground"]:
        raise ValueError("owner layout differs from scene")
    required = [(i, k) for k, ids in spec["owners"].items() for i in ids]
    if not required or sorted(required) != [(i, k) for i, k in enumerate(owners["kinds"]) if k]:
        raise ValueError("owner assignment differs from recipe")
    reverse = {}
    for i, (block, kind) in enumerate(zip(blocks, owners["kinds"], strict=True)):
        if any(block[j] >= block[j+3] for j in range(3)) or kind and (kind not in names or block[6] not in range(2, 6)):
            raise ValueError("invalid owner")
        for x in range(block[0]//128, math.ceil(block[3]/128)):
            for z in range(block[2]//128, math.ceil(block[5]/128)):
                reverse.setdefault(f"{x},{z}", []).append(i)
    if reverse != json.loads((folder / "tiles/index.json").read_bytes()):
        raise ValueError("tile ownership order")
    if not {"pine", "pine_mid", "pine_far", "boulder", "shrub", "grass"} <= names:
        raise ValueError("missing nature LOD")
