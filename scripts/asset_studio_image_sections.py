"""Carve enclosed interior voids into a 3D voxel hull from a longitudinal cutaway."""

from __future__ import annotations

from collections import deque


def _validate_inputs(
    size: tuple[int, int, int], hull: bytes, section: bytes
) -> tuple[int, int, int, bytes, bytes]:
    if not isinstance(size, (tuple, list)) or len(size) != 3:
        raise ValueError("size must be a 3-tuple (nx, ny, nz)")
    nx, ny, nz = size
    for axis, val in (("nx", nx), ("ny", ny), ("nz", nz)):
        if isinstance(val, bool) or not isinstance(val, int) or val <= 0:
            raise ValueError(f"{axis} must be a positive int, got {val!r}")

    if not isinstance(hull, (bytes, bytearray, memoryview)):
        raise TypeError("hull must be bytes-like")
    if not isinstance(section, (bytes, bytearray, memoryview)):
        raise TypeError("section must be bytes-like")

    hull_bytes = hull if isinstance(hull, bytes) else bytes(hull)
    section_bytes = section if isinstance(section, bytes) else bytes(section)

    expected_hull = nx * ny * nz
    if len(hull_bytes) != expected_hull:
        raise ValueError(
            f"hull length {len(hull_bytes)} != nx*ny*nz ({expected_hull})"
        )
    expected_section = nx * ny
    if len(section_bytes) != expected_section:
        raise ValueError(
            f"section length {len(section_bytes)} != nx*ny ({expected_section})"
        )

    if hull_bytes.translate(None, b"\x00\x01"):
        raise ValueError("hull bytes must contain only 0 and 1")
    if section_bytes.translate(None, b"\x00\x01"):
        raise ValueError("section bytes must contain only 0 and 1")

    return nx, ny, nz, hull_bytes, section_bytes


def _neighbors6(idx: int, nx: int, ny: int, nz: int, sz: int) -> list[int]:
    z, rem = divmod(idx, sz)
    y, x = divmod(rem, nx)
    nbrs: list[int] = []
    if x > 0:
        nbrs.append(idx - 1)
    if x + 1 < nx:
        nbrs.append(idx + 1)
    if y > 0:
        nbrs.append(idx - nx)
    if y + 1 < ny:
        nbrs.append(idx + nx)
    if z > 0:
        nbrs.append(idx - sz)
    if z + 1 < nz:
        nbrs.append(idx + sz)
    return nbrs


def _exterior_air_mask(
    nx: int, ny: int, nz: int, body: bytes | bytearray
) -> bytearray:
    total = nx * ny * nz
    sz = nx * ny
    ext = bytearray(total)
    stack: list[int] = []

    def push(idx: int) -> None:
        if not body[idx] and not ext[idx]:
            ext[idx] = 1
            stack.append(idx)

    for z in (0, nz - 1):
        z_off = z * sz
        for y in range(ny):
            yz_off = z_off + y * nx
            for x in range(nx):
                push(yz_off + x)

    for z in range(nz):
        z_off = z * sz
        for y in (0, ny - 1):
            yz_off = z_off + y * nx
            for x in range(nx):
                push(yz_off + x)
        for y in range(ny):
            yz_off = z_off + y * nx
            push(yz_off)
            push(yz_off + nx - 1)

    while stack:
        idx = stack.pop()
        for n in _neighbors6(idx, nx, ny, nz, sz):
            push(n)

    return ext


def _exterior_shell_mask(
    nx: int, ny: int, nz: int, body: bytes | bytearray, ext_air: bytearray
) -> bytearray:
    total = nx * ny * nz
    sz = nx * ny
    shell = bytearray(total)
    for z in range(nz):
        z_off = z * sz
        z_edge = z == 0 or z == nz - 1
        for y in range(ny):
            yz_off = z_off + y * nx
            yz_edge = z_edge or y == 0 or y == ny - 1
            for x in range(nx):
                idx = yz_off + x
                if not body[idx]:
                    continue
                if (
                    yz_edge
                    or x == 0
                    or x == nx - 1
                    or ext_air[idx - 1]
                    or ext_air[idx + 1]
                    or ext_air[idx - nx]
                    or ext_air[idx + nx]
                    or ext_air[idx - sz]
                    or ext_air[idx + sz]
                ):
                    shell[idx] = 1
    return shell


def _ray_extrema_mask(
    nx: int, ny: int, nz: int, body: bytes | bytearray
) -> bytearray:
    total = nx * ny * nz
    sz = nx * ny
    extrema = bytearray(total)

    # +-X rays
    for z in range(nz):
        z_off = z * sz
        for y in range(ny):
            row_off = z_off + y * nx
            row = body[row_off : row_off + nx]
            first = row.find(b"\x01")
            if first != -1:
                extrema[row_off + first] = 1
                extrema[row_off + row.rfind(b"\x01")] = 1

    # +-Y rays
    for z in range(nz):
        z_off = z * sz
        for x in range(nx):
            base = z_off + x
            first_idx = -1
            for y in range(ny):
                idx = base + y * nx
                if body[idx]:
                    first_idx = idx
                    break
            if first_idx != -1:
                extrema[first_idx] = 1
                for y in range(ny - 1, -1, -1):
                    idx = base + y * nx
                    if body[idx]:
                        extrema[idx] = 1
                        break

    # +-Z rays
    for y in range(ny):
        y_off = y * nx
        for x in range(nx):
            base = y_off + x
            first_idx = -1
            for z in range(nz):
                idx = base + z * sz
                if body[idx]:
                    first_idx = idx
                    break
            if first_idx != -1:
                extrema[first_idx] = 1
                for z in range(nz - 1, -1, -1):
                    idx = base + z * sz
                    if body[idx]:
                        extrema[idx] = 1
                        break

    return extrema


def _label_components(
    nx: int, ny: int, nz: int, mask: bytes | bytearray
) -> tuple[list[int], list[list[int]]]:
    total = nx * ny * nz
    sz = nx * ny
    comp_id = [-1] * total
    components: list[list[int]] = []

    for start in range(total):
        if not mask[start] or comp_id[start] != -1:
            continue
        cid = len(components)
        comp_id[start] = cid
        comp = [start]
        stack = [start]
        while stack:
            idx = stack.pop()
            for n in _neighbors6(idx, nx, ny, nz, sz):
                if mask[n] and comp_id[n] == -1:
                    comp_id[n] = cid
                    comp.append(n)
                    stack.append(n)
        components.append(comp)

    return comp_id, components


def _restore_connectivity(
    nx: int, ny: int, nz: int, out: bytearray, carved_mask: bytearray
) -> tuple[int, int]:
    """Restore short carved bridges so out is a single 6-connected component."""
    total = nx * ny * nz
    sz = nx * ny
    comp_id, components = _label_components(nx, ny, nz, out)
    num_comps = len(components)
    if num_comps <= 1:
        return 0, num_comps

    parent = list(range(num_comps))
    group_voxels = [list(comp) for comp in components]
    group_min = [comp[0] for comp in components]
    remaining = num_comps
    restored = 0

    def find(c: int) -> int:
        while parent[c] != c:
            parent[c] = parent[parent[c]]
            c = parent[c]
        return c

    def union(a: int, b: int) -> int:
        nonlocal remaining
        ra = find(a)
        rb = find(b)
        if ra == rb:
            return ra
        if len(group_voxels[ra]) < len(group_voxels[rb]) or (
            len(group_voxels[ra]) == len(group_voxels[rb])
            and group_min[ra] > group_min[rb]
        ):
            ra, rb = rb, ra
        parent[rb] = ra
        group_voxels[ra].extend(group_voxels[rb])
        group_voxels[rb].clear()
        if group_min[rb] < group_min[ra]:
            group_min[ra] = group_min[rb]
        remaining -= 1
        return ra

    while remaining > 1:
        src_root = -1
        best_key = (total + 1, total + 1)
        for cid in range(num_comps):
            if parent[cid] == cid and group_voxels[cid]:
                key = (len(group_voxels[cid]), group_min[cid])
                if key < best_key:
                    best_key = key
                    src_root = cid

        queue = deque(sorted(group_voxels[src_root]))
        prev_node: dict[int, int] = {}
        target_carved = -1

        while queue and target_carved == -1:
            idx = queue.popleft()
            from_solid = out[idx] == 1
            for n in _neighbors6(idx, nx, ny, nz, sz):
                if from_solid:
                    if carved_mask[n] and n not in prev_node:
                        prev_node[n] = -1
                        queue.append(n)
                else:
                    if out[n]:
                        if find(comp_id[n]) != src_root:
                            target_carved = idx
                            break
                    elif carved_mask[n] and n not in prev_node:
                        prev_node[n] = idx
                        queue.append(n)

        if target_carved == -1:
            for i in range(total):
                if carved_mask[i]:
                    out[i] = 1
                    carved_mask[i] = 0
                    restored += 1
            _, final_comps = _label_components(nx, ny, nz, out)
            return restored, len(final_comps)

        path: list[int] = []
        cur = target_carved
        while cur != -1:
            path.append(cur)
            cur = prev_node[cur]

        root = src_root
        for v in path:
            out[v] = 1
            carved_mask[v] = 0
            comp_id[v] = root
            group_voxels[root].append(v)
            if v < group_min[root]:
                group_min[root] = v
            restored += 1

        for v in path:
            for n in _neighbors6(v, nx, ny, nz, sz):
                if out[n]:
                    root = union(root, comp_id[n])

    return restored, remaining


def carve(
    size: tuple[int, int, int], hull: bytes, section: bytes, *, protected=None
) -> tuple[bytes, dict]:
    """Carve enclosed interior voids along Z rays where longitudinal section is air.

    Args:
        size: (nx, ny, nz) grid dimensions; x forward, y up, z width.
        hull: Flat 0/1 occupancy of length nx*ny*nz at index x + nx*(y + ny*z).
        section: Row-major 0/1 cutaway image (width nx, height ny, x right, y up;
            0 = air, 1 = matter).
        protected: Optional mask of occupied cells that must remain attached.

    Returns:
        (new_occupancy_bytes, json_metrics_dict).
    """
    nx, ny, nz, hull_bytes, section_bytes = _validate_inputs(size, hull, section)
    total = nx * ny * nz
    sz = nx * ny

    if protected is not None and (
        len(protected) != total or any(keep and not cell for keep, cell in zip(protected, hull_bytes))
    ):
        raise ValueError("protected section cell outside hull")

    hull_voxels = hull_bytes.count(b"\x01")
    ext_air = _exterior_air_mask(nx, ny, nz, hull_bytes)
    shell = _exterior_shell_mask(nx, ny, nz, hull_bytes, ext_air)
    ray_extrema = _ray_extrema_mask(nx, ny, nz, hull_bytes)
    _, hull_comps = _label_components(nx, ny, nz, hull_bytes)
    hull_components = len(hull_comps)

    shell_voxels = shell.count(b"\x01")
    ray_boundary_voxels = ray_extrema.count(b"\x01")

    out = bytearray(hull_bytes)
    carved_mask = bytearray(total)
    section_air_pixels = 0
    section_air_hull_rays = 0
    candidate_carve_voxels = 0
    restored_voxels = 0

    for y in range(ny):
        sec_row_off = (ny - 1 - y) * nx
        y_off = y * nx
        for x in range(nx):
            if section_bytes[sec_row_off + x]:
                continue
            section_air_pixels += 1
            ray_hit_hull = False
            base = y_off + x
            for z in range(nz):
                idx = base + z * sz
                if hull_bytes[idx]:
                    ray_hit_hull = True
                    if not shell[idx] and not (protected is not None and protected[idx]):
                        candidate_carve_voxels += 1
                        if hull_components == 1:
                            out[idx] = 0
                            carved_mask[idx] = 1
            if ray_hit_hull:
                section_air_hull_rays += 1

    if hull_components == 1 and candidate_carve_voxels > 0:
        restored_voxels, output_components = _restore_connectivity(
            nx, ny, nz, out, carved_mask
        )
    else:
        output_components = hull_components

    output_bytes = bytes(out)
    output_voxels = output_bytes.count(b"\x01")
    carved_voxels = hull_voxels - output_voxels
    kept_source = output_bytes == hull_bytes

    enclosed_mask = bytearray(total)
    for idx in range(total):
        if not output_bytes[idx] and not ext_air[idx]:
            enclosed_mask[idx] = 1
    enclosed_void_voxels = enclosed_mask.count(b"\x01")
    _, void_comps = _label_components(nx, ny, nz, enclosed_mask)

    metrics = {
        "size": [nx, ny, nz],
        "hull_voxels": hull_voxels,
        "output_voxels": output_voxels,
        "carved_voxels": carved_voxels,
        "carved_ratio": (carved_voxels / hull_voxels) if hull_voxels else 0.0,
        "section_air_pixels": section_air_pixels,
        "section_air_hull_rays": section_air_hull_rays,
        "candidate_carve_voxels": candidate_carve_voxels,
        "restored_voxels": restored_voxels,
        "exterior_shell_voxels": shell_voxels,
        "ray_boundary_voxels": ray_boundary_voxels,
        "enclosed_void_voxels": enclosed_void_voxels,
        "enclosed_void_components": len(void_comps),
        "hull_components": hull_components,
        "output_components": output_components,
        "connected": output_components <= 1,
        "preserved_all_6_axes": True,
        "no_added_voxels": True,
        "kept_source": kept_source,
    }
    return output_bytes, metrics
