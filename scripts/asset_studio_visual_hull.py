"""Deterministic strict 3D visual hull reconstruction from three orthographic masks."""

from array import array

MAX_AXIS = 128
MIN_IOU = 0.72


def _validate_size(size) -> tuple[int, int, int]:
    if not isinstance(size, (tuple, list)) or len(size) != 3:
        raise ValueError("size must be a 3-element (nx, ny, nz) sequence")
    nx, ny, nz = size
    if (
        type(nx) is not int
        or type(ny) is not int
        or type(nz) is not int
        or not (1 <= nx <= MAX_AXIS and 1 <= ny <= MAX_AXIS and 1 <= nz <= MAX_AXIS)
    ):
        raise ValueError(f"size axes must be integers in 1..{MAX_AXIS}")
    return nx, ny, nz


def _validate_mask(mask: bytes, expected_len: int, name: str) -> bytes:
    if isinstance(mask, memoryview):
        if mask.ndim != 1 or mask.format != "B" or mask.nbytes != expected_len:
            raise ValueError(f"{name}: invalid mask shape or length")
        raw = mask.tobytes()
    elif isinstance(mask, bytearray):
        if len(mask) != expected_len:
            raise ValueError(f"{name}: expected {expected_len} bytes, got {len(mask)}")
        raw = bytes(mask)
    elif isinstance(mask, bytes):
        if len(mask) != expected_len:
            raise ValueError(f"{name}: expected {expected_len} bytes, got {len(mask)}")
        raw = mask
    else:
        raise ValueError(f"{name}: mask must be bytes")

    if raw.translate(None, b"\x00\x01"):
        raise ValueError(f"{name}: mask bytes must be 0 or 1")
    if 1 not in raw:
        raise ValueError(f"{name}: empty silhouette")
    return raw


def reconstruct(
    size: tuple[int, int, int],
    front: bytes,
    side: bytes,
    top: bytes,
) -> tuple[bytes, dict]:
    """Reconstruct a deterministic grounded 6-connected visual hull from three binary silhouettes.

    Coordinate contract:
    - Volume size is (nx, ny, nz) with x forward, y up (y=0 ground plane), z width.
    - Flat volume length is nx * ny * nz at linear index x + nx * (y + ny * z).
    - front: width nz, height ny (z right, y up), row-major 0/1 bytes.
    - side: width nx, height ny (x right, y up), row-major 0/1 bytes.
    - top: width nx, height nz (x right, z down), row-major 0/1 bytes.
    """
    nx, ny, nz = _validate_size(size)
    front_raw = _validate_mask(front, nz * ny, "front")
    side_raw = _validate_mask(side, nx * ny, "side")
    top_raw = _validate_mask(top, nx * nz, "top")

    side_ints = [
        int.from_bytes(side_raw[v * nx : (v + 1) * nx], "little")
        for v in range(ny)
    ]
    top_ints = [
        int.from_bytes(top_raw[z * nx : (z + 1) * nx], "little")
        for z in range(nz)
    ]

    # Store maximal contiguous X-runs [x0, x1) per (y, z) row to bound memory and
    # accelerate 6-connected flood-fill up to 128^3.
    num_rows = ny * nz
    row_start = array("I", [0]) * (num_rows + 1)
    run_x0 = bytearray()
    run_x1 = bytearray()
    run_row = array("H")
    intersection_voxels = 0

    for z in range(nz):
        t_int = top_ints[z]
        for y in range(ny):
            row_idx = y + ny * z
            row_start[row_idx] = len(run_x0)
            if not t_int:
                continue
            v = ny - 1 - y
            if not front_raw[z + nz * v]:
                continue
            row_int = side_ints[v] & t_int
            if not row_int:
                continue
            row_bytes = row_int.to_bytes(nx, "little")
            pos = 0
            while True:
                x0 = row_bytes.find(1, pos)
                if x0 < 0:
                    break
                x1 = row_bytes.find(0, x0 + 1)
                if x1 < 0:
                    x1 = nx
                run_x0.append(x0)
                run_x1.append(x1)
                run_row.append(row_idx)
                intersection_voxels += x1 - x0
                if x1 == nx:
                    break
                pos = x1 + 1
    row_start[num_rows] = len(run_x0)

    if intersection_voxels == 0:
        raise ValueError("empty visual hull intersection")

    # Seed 6-connected BFS strictly from ground-plane (y == 0) runs so any floating
    # unsupported voxels are excluded. Break component size ties by smallest linear index.
    visited = bytearray(len(run_x0))
    supported_voxels = 0
    best_voxels = 0
    best_min_idx = nx * ny * nz
    best_runs = None

    for z in range(nz):
        ground_row = ny * z
        for seed in range(row_start[ground_row], row_start[ground_row + 1]):
            if visited[seed]:
                continue
            visited[seed] = 1
            comp_runs = array("I", [seed])
            comp_voxels = 0
            comp_min_idx = nx * ny * nz
            head = 0
            while head < len(comp_runs):
                i = comp_runs[head]
                head += 1
                a0 = run_x0[i]
                a1 = run_x1[i]
                r = run_row[i]
                comp_voxels += a1 - a0
                first_idx = a0 + nx * r
                if first_idx < comp_min_idx:
                    comp_min_idx = first_idx

                z_cur, y_cur = divmod(r, ny)
                neighbors = []
                if y_cur:
                    neighbors.append(r-1)
                if y_cur + 1 < ny:
                    neighbors.append(r+1)
                if z_cur:
                    neighbors.append(r-ny)
                if z_cur + 1 < nz:
                    neighbors.append(r+ny)
                for nrow in neighbors:
                    for j in range(row_start[nrow], row_start[nrow + 1]):
                        if run_x0[j] >= a1:
                            break
                        if run_x1[j] > a0 and not visited[j]:
                            visited[j] = 1
                            comp_runs.append(j)

            supported_voxels += comp_voxels
            if comp_voxels > best_voxels or (
                comp_voxels == best_voxels and comp_min_idx < best_min_idx
            ):
                best_voxels = comp_voxels
                best_min_idx = comp_min_idx
                best_runs = comp_runs

    if best_runs is None or best_voxels == 0:
        raise ValueError("visual hull contains no ground-supported voxels at y=0")

    body = bytearray(nx * ny * nz)
    proj_front = bytearray(nz * ny)
    proj_side = bytearray(nx * ny)
    proj_top = bytearray(nx * nz)
    ones = memoryview(b"\x01" * nx)

    for i in best_runs:
        a0 = run_x0[i]
        a1 = run_x1[i]
        span = a1 - a0
        r = run_row[i]
        z_cur, y_cur = divmod(r, ny)
        v = ny - 1 - y_cur
        span_ones = ones[:span]

        body_off = a0 + nx * r
        body[body_off : body_off + span] = span_ones

        proj_front[z_cur + nz * v] = 1

        side_off = a0 + nx * v
        proj_side[side_off : side_off + span] = span_ones

        top_off = a0 + nx * z_cur
        proj_top[top_off : top_off + span] = span_ones

    iou = {}
    for name, target_mask, actual_mask in (
        ("front", front_raw, proj_front),
        ("side", side_raw, proj_side),
        ("top", top_raw, proj_top),
    ):
        # Strict intersection guarantees the projection is a subset.
        score = sum(actual_mask) / sum(target_mask)
        if score < MIN_IOU:
            raise ValueError(f"{name}: final silhouette IoU {score:.4f} is below {MIN_IOU:.2f}")
        iou[name] = score

    unsupported_removed = intersection_voxels - supported_voxels
    disconnected_removed = supported_voxels - best_voxels
    removed = intersection_voxels - best_voxels

    metrics = {
        "size": [nx, ny, nz],
        "voxels": best_voxels,
        "intersection": intersection_voxels,
        "removed": removed,
        "removed_unsupported": unsupported_removed,
        "removed_disconnected": disconnected_removed,
        "iou": iou,
    }
    return bytes(body), metrics
