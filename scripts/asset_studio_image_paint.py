"""Bake 2x orthographic RGB views onto visible exterior voxel faces as 9-byte stock tiles."""

from __future__ import annotations

from collections.abc import Mapping

BACKGROUND: tuple[int, int, int] = (255, 0, 255)
VIEW_NAMES: tuple[str, str, str] = ("front", "side", "top")

# Stock paint quadrants are indexed in Rust by model::others(face // 2):
#   axis 0 (+X/-X, front): u = Y, v = Z  -> tile[dY + 2 * dZ]
#   axis 1 (+Y/-Y, top):   u = Z, v = X  -> tile[dZ + 2 * dX]
#   axis 2 (+Z/-Z, side):  u = X, v = Y  -> tile[dX + 2 * dY]
# Each 2x2 view block is scanned row-major (tl=0, tr=1, bl=2, br=3):
#   front (z right, y up):   dx = dZ, dy = 1 - dY -> (2, 0, 3, 1)
#   top   (x right, z down): dx = dX, dy = dZ     -> (0, 2, 1, 3)
#   side  (x right, y up):   dx = dX, dy = 1 - dY -> (2, 3, 0, 1)
SUBPIXEL_ORDER: dict[str, tuple[int, int, int, int]] = {
    "front": (2, 0, 3, 1),
    "top": (0, 2, 1, 3),
    "side": (2, 3, 0, 1),
}


def _is_int(value: object) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _validate_size(size: object) -> tuple[int, int, int]:
    if not isinstance(size, (tuple, list)) or len(size) != 3:
        raise ValueError("size must be a 3-tuple (nx, ny, nz)")
    nx, ny, nz = size
    for axis, bound in zip(("nx", "ny", "nz"), (nx, ny, nz)):
        if not _is_int(bound) or not 1 <= bound <= 256:
            raise ValueError(f"size {axis} must be an integer in 1..256")
    return nx, ny, nz


def _to_bytes(data: object, label: str) -> bytes:
    if isinstance(data, bytes):
        return data
    if isinstance(data, (bytearray, memoryview)):
        return bytes(data)
    raise ValueError(f"{label} must be bytes-like")


def _validate_palette(
    palette: Mapping[int, tuple[int, int, int]],
) -> list[tuple[int, tuple[int, int, int]]]:
    if not isinstance(palette, Mapping) or not palette:
        raise ValueError("palette must be a non-empty mapping of nonzero int -> RGB")
    entries: list[tuple[int, tuple[int, int, int]]] = []
    for code, rgb in palette.items():
        if not _is_int(code) or not 1 <= code <= 255:
            raise ValueError(f"palette key must be an integer in 1..255, got {code!r}")
        if not isinstance(rgb, (tuple, list)) or len(rgb) != 3:
            raise ValueError(f"palette[{code}] must be an RGB 3-tuple")
        r, g, b = rgb
        if not (_is_int(r) and _is_int(g) and _is_int(b)):
            raise ValueError(f"palette[{code}] channels must be integers")
        if not (0 <= r <= 255 and 0 <= g <= 255 and 0 <= b <= 255):
            raise ValueError(f"palette[{code}] channels must be in 0..255")
        entries.append((code, (r, g, b)))
    entries.sort(key=lambda item: item[0])
    return entries


def _validate_views(
    views: Mapping[str, bytes],
    dims: dict[str, tuple[int, int]],
) -> dict[str, bytes]:
    if not isinstance(views, Mapping):
        raise ValueError("views must be a mapping with keys 'front', 'side', 'top'")
    out: dict[str, bytes] = {}
    for name in VIEW_NAMES:
        if name not in views:
            raise ValueError(f"missing required view {name!r}")
        buf = _to_bytes(views[name], f"views[{name!r}]")
        w, h = dims[name]
        expected = 12 * w * h
        if len(buf) != expected:
            raise ValueError(
                f"views[{name!r}] expected {expected} bytes for {2 * w}x{2 * h} RGB888, got {len(buf)}"
            )
        out[name] = buf
    return out


def matcher(palette):
    entries = _validate_palette(palette)
    # Exact magenta is always background (0) regardless of palette contents.
    # For non-background pixels, weight chromatic error 2x over luminance error:
    #   3 * (dL_sq + 2 * dC_sq) == 6 * (dr^2 + dg^2 + db^2) - (dr + dg + db)^2
    # This keeps exact palette colors at distance 0, stays identical to Euclidean
    # RGB on equal-chroma/grayscale comparisons, and prevents shaded colors from
    # collapsing onto neutral greys. Ties break deterministically by lowest code.
    cache: dict[tuple[int, int, int], int] = {BACKGROUND: 0}

    def match(r: int, g: int, b: int) -> int:
        key = (r, g, b)
        hit = cache.get(key)
        if hit is not None:
            return hit
        best_code = entries[0][0]
        best_dist = 1 << 62
        for code, (pr, pg, pb) in entries:
            dr = r - pr
            dg = g - pg
            db = b - pb
            s = dr + dg + db
            dist = 6 * (dr * dr + dg * dg + db * db) - s * s
            if dist < best_dist:
                best_dist = dist
                best_code = code
                if dist == 0:
                    break
        cache[key] = best_code
        return best_code

    return match


def _count_art_pixels(buf: bytes) -> int:
    count = 0
    for off in range(0, len(buf), 3):
        if buf[off] != 255 or buf[off + 1] != 0 or buf[off + 2] != 255:
            count += 1
    return count


def block_codes(
    buf: bytes,
    width_2x: int,
    u: int,
    v: int,
    match,
) -> tuple[int, int, int, int]:
    off0 = 3 * (2 * v * width_2x + 2 * u)
    off1 = off0 + 3 * width_2x
    return (
        match(buf[off0], buf[off0 + 1], buf[off0 + 2]),
        match(buf[off0 + 3], buf[off0 + 4], buf[off0 + 5]),
        match(buf[off1], buf[off1 + 1], buf[off1 + 2]),
        match(buf[off1 + 3], buf[off1 + 4], buf[off1 + 5]),
    )


def _emit_face(
    rows: dict[tuple[int, int, int, int, int], bytes],
    x: int,
    y: int,
    z: int,
    face: int,
    cell_val: int,
    block: tuple[int, int, int, int],
    order: tuple[int, int, int, int],
    view_stats: dict[str, int],
    face_counts: dict[str, int],
) -> None:
    if cell_val >> 4:
        view_stats["role_skipped"] += 1
        return
    base = cell_val & 0x0F
    c0 = block[order[0]]
    c1 = block[order[1]]
    c2 = block[order[2]]
    c3 = block[order[3]]
    painted = (c0 != 0) + (c1 != 0) + (c2 != 0) + (c3 != 0)
    view_stats["subpixels_painted"] += painted
    view_stats["subpixels_fallback"] += 4 - painted
    rows[(0, x, y, z, face)] = bytes((c0 or base, c1 or base, c2 or base, c3 or base))
    view_stats["tiles"] += 1
    face_key = str(face)
    face_counts[face_key] += 1


def _finalize_view_metrics(buf: bytes, raw: dict[str, int]) -> dict[str, int | float]:
    art_pixels = _count_art_pixels(buf)
    guide_pixels = 4 * raw["ray_hits"]
    intersection = raw["intersection_pixels"]
    union = guide_pixels + art_pixels - intersection
    overlap = 1.0 if union == 0 else intersection / union
    return {
        "ray_hits": raw["ray_hits"],
        "tiles": raw["tiles"],
        "role_skipped": raw["role_skipped"],
        "subpixels_painted": raw["subpixels_painted"],
        "subpixels_fallback": raw["subpixels_fallback"],
        "art_pixels": art_pixels,
        "guide_pixels": guide_pixels,
        "intersection_pixels": intersection,
        "union_pixels": union,
        "overlap": overlap,
    }


def bake(
    size: tuple[int, int, int],
    body: bytes,
    views: dict[str, bytes],
    palette: dict[int, tuple[int, int, int]],
) -> tuple[bytes, dict]:
    """Bake 2x front/side/top RGB views onto visible exterior ray hits.

    Returns ``(tiles_bytes, metrics)`` where ``tiles_bytes`` is a sorted sequence
    of 9-byte stock paint records ``[0, x, y, z, face, c0, c1, c2, c3]`` and
    ``metrics`` is a JSON-serializable summary dictionary.
    """
    nx, ny, nz = _validate_size(size)
    total = nx * ny * nz
    body_bytes = _to_bytes(body, "body")
    if len(body_bytes) != total:
        raise ValueError(f"body expected {total} bytes for size {(nx, ny, nz)}, got {len(body_bytes)}")

    dims = {"front": (nz, ny), "side": (nx, ny), "top": (nx, nz)}
    view_bufs = _validate_views(views, dims)
    match = matcher(palette)

    sz = nx * ny
    rows: dict[tuple[int, int, int, int, int], bytes] = {}
    face_counts: dict[str, int] = {"0": 0, "1": 0, "2": 0, "4": 0, "5": 0}

    def _new_raw() -> dict[str, int]:
        return {
            "ray_hits": 0,
            "tiles": 0,
            "role_skipped": 0,
            "subpixels_painted": 0,
            "subpixels_fallback": 0,
            "intersection_pixels": 0,
        }

    front_raw = _new_raw()
    side_raw = _new_raw()
    top_raw = _new_raw()

    # Front (+X -> face 0) mirrored onto opposite extreme (-X -> face 1).
    front_buf = view_bufs["front"]
    front_w2 = 2 * nz
    order_front = SUBPIXEL_ORDER["front"]
    for z in range(nz):
        z_off = z * sz
        for y in range(ny):
            row_off = z_off + y * nx
            line = body_bytes[row_off : row_off + nx]
            trimmed = line.rstrip(b"\x00")
            if not trimmed:
                continue
            x_front = len(trimmed) - 1
            x_back = len(trimmed) - len(trimmed.lstrip(b"\x00"))
            block = block_codes(front_buf, front_w2, z, ny - 1 - y, match)
            front_raw["ray_hits"] += 1
            front_raw["intersection_pixels"] += (
                (block[0] != 0) + (block[1] != 0) + (block[2] != 0) + (block[3] != 0)
            )
            _emit_face(rows, x_front, y, z, 0, line[x_front], block, order_front, front_raw, face_counts)
            _emit_face(rows, x_back, y, z, 1, line[x_back], block, order_front, front_raw, face_counts)

    # Side (+Z -> face 4) mirrored onto opposite extreme (-Z -> face 5).
    side_buf = view_bufs["side"]
    side_w2 = 2 * nx
    order_side = SUBPIXEL_ORDER["side"]
    for y in range(ny):
        y_off = y * nx
        v = ny - 1 - y
        for x in range(nx):
            line = body_bytes[x + y_off : total : sz]
            trimmed = line.rstrip(b"\x00")
            if not trimmed:
                continue
            z_pos = len(trimmed) - 1
            z_neg = len(trimmed) - len(trimmed.lstrip(b"\x00"))
            block = block_codes(side_buf, side_w2, x, v, match)
            side_raw["ray_hits"] += 1
            side_raw["intersection_pixels"] += (
                (block[0] != 0) + (block[1] != 0) + (block[2] != 0) + (block[3] != 0)
            )
            _emit_face(rows, x, y, z_pos, 4, line[z_pos], block, order_side, side_raw, face_counts)
            _emit_face(rows, x, y, z_neg, 5, line[z_neg], block, order_side, side_raw, face_counts)

    # Top (+Y -> face 2), x right and z down, never mirrored to bottom (-Y).
    top_buf = view_bufs["top"]
    top_w2 = 2 * nx
    order_top = SUBPIXEL_ORDER["top"]
    for z in range(nz):
        z_off = z * sz
        z_end = z_off + sz
        for x in range(nx):
            line = body_bytes[x + z_off : z_end : nx]
            trimmed = line.rstrip(b"\x00")
            if not trimmed:
                continue
            y_top = len(trimmed) - 1
            block = block_codes(top_buf, top_w2, x, z, match)
            top_raw["ray_hits"] += 1
            top_raw["intersection_pixels"] += (
                (block[0] != 0) + (block[1] != 0) + (block[2] != 0) + (block[3] != 0)
            )
            _emit_face(rows, x, y_top, z, 2, line[y_top], block, order_top, top_raw, face_counts)

    ordered = sorted(rows.items())
    tiles = b"".join(bytes(key) + value for key, value in ordered)

    uniform_tiles = sum(
        1 for _, value in ordered if value[0] == value[1] == value[2] == value[3]
    )
    view_metrics = {
        "front": _finalize_view_metrics(front_buf, front_raw),
        "side": _finalize_view_metrics(side_buf, side_raw),
        "top": _finalize_view_metrics(top_buf, top_raw),
    }
    metrics = {
        "size": [nx, ny, nz],
        "tiles": len(ordered),
        "uniform_tiles": uniform_tiles,
        "subdivided_tiles": len(ordered) - uniform_tiles,
        "role_skipped": sum(v["role_skipped"] for v in view_metrics.values()),
        "subpixels_painted": sum(v["subpixels_painted"] for v in view_metrics.values()),
        "subpixels_fallback": sum(v["subpixels_fallback"] for v in view_metrics.values()),
        "faces": face_counts,
        "views": view_metrics,
    }
    return tiles, metrics


def clean_panel(raw, width, mask):
    """Average only near-identical axial neighbours before palette quantisation.

    Read the original samples throughout. Never spread a colour through the key,
    across a row boundary, or across a high-contrast feature.
    """
    pixels = list(zip(raw[::3], raw[1::3], raw[2::3]))
    out = bytearray(raw)
    active = [mask[(i//width//2)*(width//2) + (i%width)//2] and p != BACKGROUND
              for i,p in enumerate(pixels)]
    for i, pixel in enumerate(pixels):
        if not active[i]:
            continue
        r, g, b = pixel
        near = [pixel]
        for j in (i-width, i-1, i+1, i+width):
            if not 0 <= j < len(pixels) or (i//width != j//width and i%width != j%width):
                continue
            x, y, z = pixels[j]
            if active[j] and (r-x)**2 + (g-y)**2 + (b-z)**2 < 28**2:
                near.append(pixels[j])
        if len(near) > 1:
            color = bytes((sum(channel) + len(near)//2)//len(near) for channel in zip(*near))
            if color != bytes(BACKGROUND):
                out[3*i:3*i+3] = color
    return bytes(out)


def fit_faces(faces, base, distance):
    """Fit one substrate plus one detailed face to a cell's visible samples.

    The detailed face is reproduced exactly, so for each possible substrate
    assign it to the face with the highest residual. Restrict candidates to
    colours observed here, keeping the previous base on ties.
    """
    if len(faces) == 1:
        face, block = faces[0]
        return (block[0] if len(set(block)) == 1 else base), face, block
    choices = {base, *(v for _, block in faces for v in block)}
    best = None
    for bg in sorted(choices):
        costs = [sum(distance[v, bg] for v in block) for _, block in faces]
        target = max(range(len(faces)), key=lambda j: (costs[j], faces[j][0] == 2))
        score = (sum(costs) - costs[target], distance[bg,base], -costs[target], bg)
        if best is None or score < best:
            best, chosen, detail = score, bg, faces[target]
    return chosen, *detail
