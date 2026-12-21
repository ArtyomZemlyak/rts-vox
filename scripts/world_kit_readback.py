"""Independent world-kit (WKM2) decoder, including UV, winding, and half-open owner checks."""
import hashlib
import json
import math
import re
import struct


VERTEX_STRIDE = 36
ALLOWED_OWNER_MATERIALS = frozenset((2, 3, 4, 5, 6, 8, 10, 11, 12))


def strip_ron_comments(text):
    """Strip /* ... */ block comments and // line comments while preserving string literals."""
    return re.sub(
        r'"(?:\\.|[^"\\])*"|/\*[\s\S]*?\*/|//[^\n]*',
        lambda m: m[0] if m[0].startswith('"') else " ",
        text,
    )


def _parse_scene_blocks_and_ground(text):
    clean = strip_ron_comments(text)
    g_match = re.search(r"\bground_level\s*:\s*(\d+)\b", clean)
    ground = int(g_match[1]) if g_match else 16
    found = re.search(r"\bblocks\s*:\s*\[([^\]]*)\]", clean)
    if not found:
        raise ValueError("missing blocks")
    body = found[1]
    tuples = re.findall(r"\(([^()]+(?:\([^()]*\)[^()]*)*)\)", body)
    blocks = []
    for item in tuples:
        compact = re.sub(r"\s+", "", item)
        if not compact:
            continue
        m_min = re.search(r"\bmin:\(([-\d,]+)\)", compact)
        m_max = re.search(r"\bmax:\(([-\d,]+)\)", compact)
        m_mat = re.search(r"\bmaterial:(\d+)\b", compact)
        if not (m_min and m_max and m_mat):
            raise ValueError("unsupported block syntax")
        lo = [int(x) for x in m_min[1].split(",") if x]
        hi = [int(x) for x in m_max[1].split(",") if x]
        blocks.append([*lo, *hi, int(m_mat[1])])
    return blocks, ground


def verify(folder):
    manifest = json.loads((folder / "manifest.json").read_bytes())
    if (
        manifest["schema"],
        manifest["world_mm"],
        manifest["vertex_stride"],
        manifest["tile_size"],
    ) != ("world-kit/1", 100, VERTEX_STRIDE, 128):
        raise ValueError("world kit ABI")
    for name in (
        "mesh.bin",
        "owners.bin",
        "scene.ron",
        "world.json",
        "tiles/index.json",
        "inspection.html",
    ):
        data = (folder / name).read_bytes()
        if (
            len(data) != manifest["bytes"][name]
            or hashlib.sha256(data).hexdigest() != manifest["sha256"][name]
        ):
            raise ValueError(f"{name} checksum")
    raw = (folder / "mesh.bin").read_bytes()
    if raw[:4] != b"WKM2" or len(raw) <= 4:
        raise ValueError("mesh header")
    at, names = 4, set()
    while at < len(raw):
        if at + 32 > len(raw):
            raise ValueError("truncated mesh header")
        label, r, m, t, n = struct.unpack_from("<16sfffI", raw, at)
        at += 32
        name = label.rstrip(b"\0").decode("utf8")
        if (
            not name
            or not n
            or n % 3
            or name in names
            or not all(0 <= v <= 1 for v in (r, m, t))
            or at + VERTEX_STRIDE * n > len(raw)
        ):
            raise ValueError("invalid mesh")
        names.add(name)
        for _ in range(n // 3):
            a, b, c = [
                struct.unpack_from("<ffffffffI", raw, at + VERTEX_STRIDE * j)
                for j in range(3)
            ]
            at += VERTEX_STRIDE * 3
            if not all(
                math.isfinite(x) and abs(x) <= 2.0
                for x in (*a[:6], *b[:6], *c[:6])
            ):
                raise ValueError("nonfinite/bounds")
            if not all(
                math.isfinite(uv) and abs(uv) <= 32.0
                for uv in (*a[6:8], *b[6:8], *c[6:8])
            ):
                raise ValueError("nonfinite/uv")
            u, v = [[p[i] - a[i] for i in range(3)] for p in (b, c)]
            cross = [u[i - 2] * v[i - 1] - v[i - 2] * u[i - 1] for i in range(3)]
            if any(
                abs(math.hypot(*p[3:6]) - 1.0) > 0.001
                or sum(x * y for x, y in zip(cross, p[3:6])) <= 0.0
                for p in (a, b, c)
            ):
                raise ValueError("normal/winding")
    owners = json.loads((folder / "owners.bin").read_bytes())
    spec = json.loads((folder / "world.json").read_bytes())
    blocks, ground = _parse_scene_blocks_and_ground((folder / "scene.ron").read_text("utf8"))
    if (
        not blocks
        or blocks != owners["blocks"]
        or owners["ground"] != manifest["ground"]
        or owners["ground"] != ground
    ):
        raise ValueError("owner layout differs from scene")
    required = [(i, k) for k, ids in spec["owners"].items() for i in ids]
    if not required or sorted(required) != [
        (i, k) for i, k in enumerate(owners["kinds"]) if k
    ]:
        raise ValueError("owner assignment differs from recipe")
    reverse = {}
    for i, (block, kind) in enumerate(zip(blocks, owners["kinds"], strict=True)):
        if any(block[j] >= block[j + 3] for j in range(3)) or (
            kind and (kind not in names or block[6] not in ALLOWED_OWNER_MATERIALS)
        ):
            raise ValueError("invalid owner")
        for x in range(block[0] // 128, math.ceil(block[3] / 128)):
            for z in range(block[2] // 128, math.ceil(block[5] / 128)):
                reverse.setdefault(f"{x},{z}", []).append(i)
    if reverse != json.loads((folder / "tiles/index.json").read_bytes()):
        raise ValueError("tile ownership order")
    if not {
        "pine", "pine_mid", "pine_far",
        "boulder", "boulder_slab", "boulder_angular",
        "shrub", "grass", "frame",
    } <= names:
        raise ValueError("missing nature/structural LOD")
