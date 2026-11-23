"""Offline art-lab helpers. No runtime dependencies or changes to the game's grid.

python scripts/art_pipeline.py --out out/art-lab-401
The JSON cuboids are a test asset, not a replacement for the stock roster.
"""
import argparse
from collections import Counter, deque
import json
import math
from pathlib import Path
import struct

ROLES = {'Armour': 1, 'Core': 2, 'Engine': 3, 'Weapon': 4, 'Sensor': 5}
INV_ROLES = {ci: role for role, ci in ROLES.items()}
COLORS = [(88, 108, 99, 255), (245, 152, 55, 255), (58, 68, 76, 255),
          (118, 130, 133, 255), (67, 204, 206, 255)]

SH_C0 = 0.28209479177387814
_NON_CORE_PALETTE = tuple((ci, COLORS[ci - 1][:3]) for role, ci in sorted(ROLES.items(), key=lambda kv: kv[1]) if role != 'Core')
_PLY_SCALARS = {
    'char': ('b', 1, True),
    'int8': ('b', 1, True),
    'uchar': ('B', 1, True),
    'uint8': ('B', 1, True),
    'short': ('h', 2, True),
    'int16': ('h', 2, True),
    'ushort': ('H', 2, True),
    'uint16': ('H', 2, True),
    'int': ('i', 4, True),
    'int32': ('i', 4, True),
    'uint': ('I', 4, True),
    'uint32': ('I', 4, True),
    'float': ('f', 4, False),
    'float32': ('f', 4, False),
    'double': ('d', 8, False),
    'float64': ('d', 8, False),
}
_MIN_SIGMA = 1e-5
_MAX_SIGMA = 64.0
_MAX_PLY_VERTICES = 5_000_000
_NEIGHBORS_6 = ((-1, 0, 0), (1, 0, 0), (0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1))


def chunk(tag, content=b'', children=b''):
    return tag + struct.pack('<II', len(content), len(children)) + content + children


def write_vox(path, size, cells):
    """Engine Y-up -> VOX Z-up; exact role indices, explicit editor palette."""
    if not all(0 < n <= 128 for n in size) or not 0 < len(cells) <= 1 << 20:
        raise ValueError('outside current game importer limits')
    records = []
    for (x, y, z), ci in sorted(cells.items(), key=lambda p: (p[0][2], p[0][1], p[0][0])):
        if not (0 <= x < size[0] and 0 <= y < size[1] and 0 <= z < size[2] and 1 <= ci <= 255):
            raise ValueError('invalid cell')
        records.append(bytes((x, z, y, ci)))
    palette = COLORS + [(128, 128, 128, 255)] * (256 - len(COLORS))
    children = chunk(b'SIZE', struct.pack('<III', size[0], size[2], size[1]))
    children += chunk(b'XYZI', struct.pack('<I', len(records)) + b''.join(records))
    children += chunk(b'RGBA', b''.join(bytes(c) for c in palette))
    Path(path).write_bytes(b'VOX ' + struct.pack('<I', 150) + chunk(b'MAIN', children=children))


def read_vox(path):
    """Inspect ALL models; deliberately does not flatten scene transforms."""
    data = Path(path).read_bytes()
    if data[:4] != b'VOX ' or len(data) < 20:
        raise ValueError('not a VOX file')
    models, pending, palette = [], None, None
    offset = 20
    while offset + 12 <= len(data):
        tag, size, children = struct.unpack_from('<4sII', data, offset)
        start = offset + 12
        if start + size + children > len(data):
            raise ValueError('truncated chunk')
        if tag == b'SIZE':
            x, z, y = struct.unpack_from('<III', data, start)
            pending = (x, y, z)
        elif tag == b'XYZI':
            count, = struct.unpack_from('<I', data, start)
            if pending is None or size != 4 + count * 4:
                raise ValueError('invalid model')
            cells = {}
            for i in range(count):
                x, z, y, ci = struct.unpack_from('<BBBB', data, start + 4 + i * 4)
                if (x, y, z) in cells:
                    raise ValueError('duplicate cell')
                cells[x, y, z] = ci
            models.append((pending, cells))
            pending = None
        elif tag == b'RGBA':
            palette = [tuple(data[start + i * 4:start + i * 4 + 4]) for i in range(256)]
        offset = start + size + children
    return models, palette


def rasterize_boxes(boxes):
    cells = {}
    for box in sorted(boxes, key=lambda b: (b['role'] != 'Armour', b['name'])):
        ci = ROLES[box['role']]
        lo, hi = box['min'], box['max']
        if any(type(v) is not int for v in lo + hi) or any(a >= b for a, b in zip(lo, hi)):
            raise ValueError('cuboids require integer, half-open bounds')
        if len(lo) != 3 or len(hi) != 3 or any(a < 0 or b > 128 for a, b in zip(lo, hi)):
            raise ValueError('cuboid outside current importer bounds; rejected before rasterization')
        for z in range(lo[2], hi[2]):
            for y in range(lo[1], hi[1]):
                for x in range(lo[0], hi[0]):
                    old = cells.get((x, y, z), 1)
                    if old not in (1, ci):
                        raise ValueError(f'conflicting subsystem roles at {(x,y,z)}')
                    cells[x, y, z] = ci
                if len(cells) > 1 << 20:
                    raise ValueError('too many cells for the current importer')
    return cells


def write_pack(out, boxes, name='art_lab_scout', core_size=2):
    out = Path(out)
    units = out / 'units'
    if not name or not name.isascii() or any(not (c.isalnum() or c in '_-') for c in name):
        raise ValueError('asset name must be an ASCII filename stem')
    cells = rasterize_boxes(boxes)
    if not cells:
        raise ValueError('empty model')
    if any(min(p) < 0 for p in cells):
        raise ValueError('negative engine coordinates: preserve the authoring origin')
    size = tuple(max(p[i] for p in cells) + 1 for i in range(3))
    if not all(0 < n <= 128 for n in size) or len(cells) > 1 << 20:
        raise ValueError('outside current game importer limits')
    core = [p for p, ci in cells.items() if ci == ROLES['Core']]
    if not core or type(core_size) is not int or not 0 < core_size <= min(size):
        raise ValueError('missing or invalid core')
    lo = tuple(min(p[i] for p in core) for i in range(3))
    if any(cells.get((x, y, z)) != ROLES['Core']
           for z in range(lo[2], lo[2]+core_size)
           for y in range(lo[1], lo[1]+core_size)
           for x in range(lo[0], lo[0]+core_size)):
        raise ValueError('core is not the complete cube required by UnitBody.seat_core')
    units.mkdir(parents=True, exist_ok=True)
    write_vox(units / f'{name}.vox', size, cells)
    roles = ', '.join(f'({ci}, {role})' for role, ci in ROLES.items())
    (units / f'{name}.ron').write_text(
        f'(name: "Art lab scout", model: "units/{name}.vox",\n'
        f' palette: [{roles}], core_size: {core_size})\n', encoding='utf-8')
    return size, cells


def fixture():
    boxes = []
    def add(name, role, lo, hi):
        boxes.append(dict(name=name, role=role, min=list(lo), max=list(hi)))
    add('hull', 'Armour', (3, 3, 3), (29, 9, 19))
    add('deck', 'Armour', (6, 9, 5), (26, 11, 17))
    for z in (0, 19):
        add(f'track_{z}', 'Armour', (2, 0, z), (30, 5, z+3))
        for x in (4, 10, 16, 22, 28):
            add(f'track_shoe_{x}_{z}', 'Armour', (x, 0, z), (x+1, 6, z+3))
    add('turret', 'Armour', (12, 11, 7), (24, 15, 15))
    add('barrel', 'Weapon', (22, 12, 10), (36, 14, 12))
    add('mantlet', 'Weapon', (21, 11, 9), (25, 15, 13))
    add('core', 'Core', (14, 5, 10), (16, 7, 12))
    add('engine', 'Engine', (4, 4, 6), (9, 8, 16))
    add('sensor', 'Sensor', (14, 15, 9), (17, 16, 13))
    return boxes


def stats(path):
    models, palette = read_vox(path)
    return dict(path=str(path), bytes=Path(path).stat().st_size, models=[dict(
        size=size, cells=len(cells), indices=dict(sorted(Counter(cells.values()).items())),
        colors={str(ci): palette[ci-1] for ci in sorted(set(cells.values()))} if palette else None
    ) for size, cells in models])


def _clamp(val, lo, hi):
    return lo if val < lo else (hi if val > hi else val)


def _sigmoid(x):
    if not math.isfinite(x):
        raise ValueError('non-finite opacity logit')
    if x >= 0.0:
        return 1.0 / (1.0 + math.exp(-x))
    ez = math.exp(x)
    return ez / (1.0 + ez)


def _normalize_quat(w, x, y, z):
    if not all(math.isfinite(v) for v in (w, x, y, z)):
        raise ValueError('non-finite quaternion component')
    norm = math.sqrt(w * w + x * x + y * y + z * z)
    if norm < 1e-12:
        return (1.0, 0.0, 0.0, 0.0)
    inv = 1.0 / norm
    return (w * inv, x * inv, y * inv, z * inv)


def _quat_to_mat3(q):
    w, x, y, z = _normalize_quat(*q)
    xx, yy, zz = x * x, y * y, z * z
    xy, xz, yz = x * y, x * z, y * z
    wx, wy, wz = w * x, w * y, w * z
    return (
        (1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy)),
        (2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx)),
        (2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy)),
    )


def _nearest_non_core_role(rgb):
    r, g, b = rgb
    best_ci = 1
    best_d2 = float('inf')
    for ci, (cr, cg, cb) in _NON_CORE_PALETTE:
        d2 = (r - cr) ** 2 + (g - cg) ** 2 + (b - cb) ** 2
        if d2 < best_d2:
            best_d2 = d2
            best_ci = ci
    return best_ci


def _parse_ply_header(raw):
    pos = 0
    lines = []
    end_offset = None
    while pos < len(raw):
        nl = raw.find(b'\n', pos)
        if nl < 0:
            break
        line_bytes = raw[pos:nl].rstrip(b'\r')
        pos = nl + 1
        try:
            line = line_bytes.decode('ascii').strip()
        except UnicodeDecodeError as exc:
            raise ValueError('invalid ASCII in PLY header') from exc
        lines.append(line)
        if line == 'end_header':
            end_offset = pos
            break
        if len(lines) > 4096:
            raise ValueError('PLY header exceeds reasonable line limit')
    if end_offset is None or not lines or lines[0] != 'ply':
        raise ValueError('not a valid PLY file')

    fmt = None
    elements = []
    current = None
    for line in lines[1:]:
        if not line or line.startswith('comment') or line.startswith('obj_info') or line == 'end_header':
            continue
        parts = line.split()
        kw = parts[0]
        if kw == 'format':
            if len(parts) != 3 or parts[2] != '1.0' or parts[1] not in ('ascii', 'binary_little_endian'):
                raise ValueError(f'unsupported PLY format: {line}')
            fmt = parts[1]
        elif kw == 'element':
            if len(parts) != 3:
                raise ValueError(f'invalid PLY element declaration: {line}')
            count = int(parts[2])
            if count < 0 or count > _MAX_PLY_VERTICES:
                raise ValueError(f'PLY element count outside bounds: {count}')
            current = {'name': parts[1], 'count': count, 'properties': []}
            elements.append(current)
        elif kw == 'property':
            if current is None:
                raise ValueError('PLY property declared before element')
            if len(parts) >= 2 and parts[1] == 'list':
                if len(parts) != 5 or parts[2] not in _PLY_SCALARS or parts[3] not in _PLY_SCALARS:
                    raise ValueError(f'unsupported PLY list property: {line}')
                current['properties'].append(('list', parts[2], parts[3], parts[4]))
            elif len(parts) == 3 and parts[1] in _PLY_SCALARS:
                current['properties'].append(('scalar', parts[1], parts[2]))
            else:
                raise ValueError(f'unsupported PLY property: {line}')
        else:
            raise ValueError(f'unknown PLY header directive: {line}')

    if fmt is None:
        raise ValueError('PLY header missing format')
    if not any(el['name'] == 'vertex' for el in elements):
        raise ValueError('PLY header missing vertex element')
    return fmt, elements, end_offset


def read_ply_splats(path, cell_m=0.1):
    """Read ASCII or binary_little_endian 3DGS / point-cloud PLY vertices."""
    if cell_m <= 0:
        raise ValueError('cell_m must be positive')
    raw = Path(path).read_bytes()
    fmt, elements, offset = _parse_ply_header(raw)

    vertex_el = None
    pre_elements = []
    for el in elements:
        if el['name'] == 'vertex':
            vertex_el = el
            break
        pre_elements.append(el)

    if any(p[0] != 'scalar' for p in vertex_el['properties']):
        raise ValueError('PLY vertex element cannot contain list properties')

    prop_names = [p[2] for p in vertex_el['properties']]
    prop_types = [p[1] for p in vertex_el['properties']]
    idx = {name: i for i, name in enumerate(prop_names)}
    for axis in ('x', 'y', 'z'):
        if axis not in idx:
            raise ValueError(f'PLY vertex missing required coordinate {axis}')

    has_sh = all(k in idx for k in ('f_dc_0', 'f_dc_1', 'f_dc_2'))
    rgb_keys = ('red', 'green', 'blue') if all(k in idx for k in ('red', 'green', 'blue')) else (
        ('r', 'g', 'b') if all(k in idx for k in ('r', 'g', 'b')) else None
    )
    rgb_is_int = bool(rgb_keys and all(_PLY_SCALARS[prop_types[idx[k]]][2] for k in rgb_keys))

    has_opacity_logit = 'opacity' in idx
    has_alpha = 'alpha' in idx
    alpha_is_int = bool(has_alpha and _PLY_SCALARS[prop_types[idx['alpha']]][2])

    has_scale = all(k in idx for k in ('scale_0', 'scale_1', 'scale_2'))
    has_rot = all(k in idx for k in ('rot_0', 'rot_1', 'rot_2', 'rot_3'))

    rows = []
    vcount = vertex_el['count']
    if fmt == 'ascii':
        body_lines = raw[offset:].decode('ascii').splitlines()
        cursor = 0
        for el in pre_elements:
            cursor += el['count']
        non_empty = [ln.strip() for ln in body_lines if ln.strip()]
        if cursor + vcount > len(non_empty):
            raise ValueError('truncated ASCII PLY vertex table')
        nprops = len(prop_names)
        is_int_prop = [_PLY_SCALARS[t][2] for t in prop_types]
        for row_idx in range(cursor, cursor + vcount):
            tokens = non_empty[row_idx].split()
            if len(tokens) < nprops:
                raise ValueError('ASCII PLY vertex row has too few columns')
            rows.append([int(float(tokens[i])) if is_int_prop[i] else float(tokens[i]) for i in range(nprops)])
    else:
        for el in pre_elements:
            for prop in el['properties']:
                if prop[0] == 'list':
                    cnt_fmt, cnt_sz, _ = _PLY_SCALARS[prop[1]]
                    itm_sz = _PLY_SCALARS[prop[2]][1]
                    for _ in range(el['count']):
                        if offset + cnt_sz > len(raw):
                            raise ValueError('truncated binary PLY before vertex element')
                        n_items, = struct.unpack_from('<' + cnt_fmt, raw, offset)
                        offset += cnt_sz + n_items * itm_sz
                else:
                    offset += el['count'] * _PLY_SCALARS[prop[1]][1]
        v_struct = struct.Struct('<' + ''.join(_PLY_SCALARS[t][0] for t in prop_types))
        needed = vcount * v_struct.size
        if offset + needed > len(raw):
            raise ValueError('truncated binary PLY vertex payload')
        for i in range(vcount):
            rows.append(v_struct.unpack_from(raw, offset + i * v_struct.size))

    default_sigma = _clamp(0.5 * cell_m, _MIN_SIGMA, _MAX_SIGMA)
    ix, iy, iz = idx['x'], idx['y'], idx['z']
    splats = []
    for vals in rows:
        x, y, z = float(vals[ix]), float(vals[iy]), float(vals[iz])
        if not (math.isfinite(x) and math.isfinite(y) and math.isfinite(z)):
            raise ValueError('non-finite vertex coordinates in PLY')

        if has_sh:
            f0, f1, f2 = float(vals[idx['f_dc_0']]), float(vals[idx['f_dc_1']]), float(vals[idx['f_dc_2']])
            if not (math.isfinite(f0) and math.isfinite(f1) and math.isfinite(f2)):
                raise ValueError('non-finite SH DC coefficients in PLY')
            rgb = (
                _clamp(0.5 + SH_C0 * f0, 0.0, 1.0) * 255.0,
                _clamp(0.5 + SH_C0 * f1, 0.0, 1.0) * 255.0,
                _clamp(0.5 + SH_C0 * f2, 0.0, 1.0) * 255.0,
            )
        elif rgb_keys:
            rc, gc, bc = (float(vals[idx[k]]) for k in rgb_keys)
            if not (math.isfinite(rc) and math.isfinite(gc) and math.isfinite(bc)):
                raise ValueError('non-finite RGB values in PLY')
            if rgb_is_int or max(rc, gc, bc) > 1.0:
                rgb = (_clamp(rc, 0.0, 255.0), _clamp(gc, 0.0, 255.0), _clamp(bc, 0.0, 255.0))
            else:
                rgb = (_clamp(rc, 0.0, 1.0) * 255.0, _clamp(gc, 0.0, 1.0) * 255.0, _clamp(bc, 0.0, 1.0) * 255.0)
        else:
            rgb = (float(COLORS[0][0]), float(COLORS[0][1]), float(COLORS[0][2]))

        if has_opacity_logit:
            opacity = _sigmoid(float(vals[idx['opacity']]))
        elif has_alpha:
            av = float(vals[idx['alpha']])
            if not math.isfinite(av):
                raise ValueError('non-finite alpha in PLY')
            opacity = _clamp(av / 255.0, 0.0, 1.0) if (alpha_is_int or av > 1.0) else _clamp(av, 0.0, 1.0)
        else:
            opacity = 1.0

        if has_scale:
            s0, s1, s2 = float(vals[idx['scale_0']]), float(vals[idx['scale_1']]), float(vals[idx['scale_2']])
            if not (math.isfinite(s0) and math.isfinite(s1) and math.isfinite(s2)):
                raise ValueError('non-finite scale in PLY')
            sigma = tuple(_clamp(math.exp(_clamp(s, -30.0, 10.0)), _MIN_SIGMA, _MAX_SIGMA) for s in (s0, s1, s2))
        else:
            sigma = (default_sigma, default_sigma, default_sigma)

        if has_rot:
            rot = _normalize_quat(
                float(vals[idx['rot_0']]),
                float(vals[idx['rot_1']]),
                float(vals[idx['rot_2']]),
                float(vals[idx['rot_3']]),
            )
        else:
            rot = (1.0, 0.0, 0.0, 0.0)

        splat = {
            'xyz': (x, y, z),
            'rgb': rgb,
            'opacity': opacity,
            'sigma': sigma,
            'rot': rot,
            'scale_defaulted': not has_scale,
        }
        splats.append(splat)
    return splats


def _largest_component(cells):
    visited = set()
    best = set()
    for start in sorted(cells):
        if start in visited:
            continue
        comp = set()
        q = deque([start])
        visited.add(start)
        while q:
            cx, cy, cz = q.popleft()
            comp.add((cx, cy, cz))
            for dx, dy, dz in _NEIGHBORS_6:
                nb = (cx + dx, cy + dy, cz + dz)
                if nb in cells and nb not in visited:
                    visited.add(nb)
                    q.append(nb)
        if len(comp) > len(best):
            best = comp
    return best


def _seal_interior_pinholes(cells, size):
    nx, ny, nz = size
    snapshot = dict(cells)
    for z in range(1, nz - 1):
        for y in range(1, ny - 1):
            for x in range(1, nx - 1):
                if (x, y, z) in snapshot:
                    continue
                nbs = [snapshot.get((x + dx, y + dy, z + dz)) for dx, dy, dz in _NEIGHBORS_6]
                if all(nb is not None for nb in nbs):
                    counts = Counter(nb for nb in nbs if nb != ROLES['Core'])
                    if counts:
                        best_ci = sorted(counts.items(), key=lambda kv: (-kv[1], kv[0]))[0][0]
                    else:
                        best_ci = ROLES['Armour']
                    cells[x, y, z] = best_ci


def _seat_core_cube(cells, core_size, core_hint_cells=None):
    size = tuple(max(p[i] for p in cells) + 1 for i in range(3))
    if any(n > 128 for n in size) or core_size > 128:
        raise ValueError('outside current game importer limits')

    main_comp = _largest_component(cells)
    ref_cells = [p for p in (core_hint_cells or ()) if p in main_comp] or sorted(main_comp)
    inv_n = 1.0 / len(ref_cells)
    cx = sum(p[0] + 0.5 for p in ref_cells) * inv_n
    cy = sum(p[1] + 0.5 for p in ref_cells) * inv_n
    cz = sum(p[2] + 0.5 for p in ref_cells) * inv_n

    max_lo = [max(0, min(128 - core_size, size[i] - core_size)) for i in range(3)]
    target = tuple(int(_clamp(round(c - 0.5 * core_size), 0, max_lo[i])) for i, c in enumerate((cx, cy, cz)))

    cube_offsets = [(dx, dy, dz) for dz in range(core_size) for dy in range(core_size) for dx in range(core_size)]
    skin_offsets = []
    for dz in range(core_size):
        for dy in range(core_size):
            for dx in range(core_size):
                for sx, sy, sz in _NEIGHBORS_6:
                    nx_, ny_, nz_ = dx + sx, dy + sy, dz + sz
                    if not (0 <= nx_ < core_size and 0 <= ny_ < core_size and 0 <= nz_ < core_size):
                        skin_offsets.append((nx_, ny_, nz_))

    def score_candidate(lo):
        lx, ly, lz = lo
        occ = sum(1 for dx, dy, dz in cube_offsets if (lx + dx, ly + dy, lz + dz) in main_comp)
        skin = sum(1 for dx, dy, dz in skin_offsets if (lx + dx, ly + dy, lz + dz) in main_comp)
        dist2 = (
            (lx + 0.5 * core_size - cx) ** 2
            + (ly + 0.5 * core_size - cy) ** 2
            + (lz + 0.5 * core_size - cz) ** 2
        )
        return (occ, skin, -dist2, -lz, -ly, -lx)

    candidates = set()
    rad = 6
    for dz in range(-rad, rad + 1):
        lz = target[2] + dz
        if not (0 <= lz <= max_lo[2]):
            continue
        for dy in range(-rad, rad + 1):
            ly = target[1] + dy
            if not (0 <= ly <= max_lo[1]):
                continue
            for dx in range(-rad, rad + 1):
                lx = target[0] + dx
                if 0 <= lx <= max_lo[0]:
                    candidates.add((lx, ly, lz))

    full_target = core_size ** 3
    best_lo = None
    best_score = None
    for cand in sorted(candidates):
        sc = score_candidate(cand)
        if best_score is None or sc > best_score:
            best_score = sc
            best_lo = cand

    if best_score is None or best_score[0] < full_target:
        nearest_pts = sorted(
            main_comp,
            key=lambda p: ((p[0] + 0.5 - cx) ** 2 + (p[1] + 0.5 - cy) ** 2 + (p[2] + 0.5 - cz) ** 2, p[2], p[1], p[0]),
        )[:256]
        extra = set()
        for px, py, pz in nearest_pts:
            for dx, dy, dz in cube_offsets:
                lx, ly, lz = px - dx, py - dy, pz - dz
                if 0 <= lx <= max_lo[0] and 0 <= ly <= max_lo[1] and 0 <= lz <= max_lo[2]:
                    extra.add((lx, ly, lz))
        for cand in sorted(extra - candidates):
            sc = score_candidate(cand)
            if best_score is None or sc > best_score:
                best_score = sc
                best_lo = cand

    if best_lo is None:
        best_lo = target

    lx, ly, lz = best_lo
    for dx, dy, dz in cube_offsets:
        cells[lx + dx, ly + dy, lz + dz] = ROLES['Core']
    return best_lo


def voxelize_splats(splats, cell_m=0.1, opacity_min=0.35, sigma_cutoff=1.75, z_up=True, core_size=2, role_overrides=None):
    """Rasterize anisotropic 3D Gaussian splats onto the fixed integer RTS voxel grid."""
    if cell_m <= 0 or not math.isfinite(cell_m):
        raise ValueError('cell_m must be positive')
    if sigma_cutoff <= 0 or not math.isfinite(sigma_cutoff):
        raise ValueError('sigma_cutoff must be positive')
    if not (0.0 <= opacity_min <= 1.0) or not math.isfinite(opacity_min):
        raise ValueError('opacity_min must be in [0, 1]')
    if type(core_size) is not int or not (0 < core_size <= 128):
        raise ValueError('core_size must be an integer in 1..128')

    splat_role_by_idx = {}
    cell_role_overrides = {}
    box_role_overrides = []
    if role_overrides:
        if isinstance(role_overrides, dict):
            for k, v in role_overrides.items():
                role_name = INV_ROLES.get(v, v)
                if role_name not in ROLES:
                    raise ValueError(f'unknown role override: {v}')
                if isinstance(k, int):
                    splat_role_by_idx[k] = role_name
                elif isinstance(k, tuple) and len(k) == 3:
                    cell_role_overrides[tuple(int(c) for c in k)] = role_name
                else:
                    raise ValueError(f'unsupported role_overrides key: {k}')
        elif isinstance(role_overrides, list):
            for item in role_overrides:
                role_name = INV_ROLES.get(item['role'], item['role'])
                if role_name not in ROLES:
                    raise ValueError(f'unknown role override: {item["role"]}')
                box_role_overrides.append((tuple(item['min']), tuple(item['max']), role_name))
        else:
            raise ValueError('role_overrides must be a dict or list')

    default_sigma = _clamp(0.5 * cell_m, _MIN_SIGMA, _MAX_SIGMA)
    prepared = []
    for idx_s, sp in enumerate(splats):
        alpha = float(sp.get('opacity', 1.0))
        if alpha < opacity_min or alpha <= 0.0:
            continue
        alpha = _clamp(alpha, 0.0, 1.0)

        if 'xyz' in sp:
            rx, ry, rz = (float(v) for v in sp['xyz'])
        else:
            rx, ry, rz = float(sp['x']), float(sp['y']), float(sp['z'])
        if not (math.isfinite(rx) and math.isfinite(ry) and math.isfinite(rz)):
            raise ValueError('non-finite splat position')

        if sp.get('scale_defaulted') or 'sigma' not in sp:
            sx, sy, sz = default_sigma, default_sigma, default_sigma
        else:
            sx, sy, sz = (_clamp(float(v), _MIN_SIGMA, _MAX_SIGMA) for v in sp['sigma'])

        rot_raw = _quat_to_mat3(sp.get('rot', (1.0, 0.0, 0.0, 0.0)))
        if z_up:
            # Z-up (x, y, z) -> Engine Y-up (x, z, -y); det(M) = +1 orthogonal rotation.
            mu = (rx, rz, -ry)
            rot = (
                rot_raw[0],
                rot_raw[2],
                (-rot_raw[1][0], -rot_raw[1][1], -rot_raw[1][2]),
            )
        else:
            mu = (rx, ry, rz)
            rot = rot_raw

        ext = tuple(
            sigma_cutoff * math.sqrt(
                (rot[axis][0] * sx) ** 2 + (rot[axis][1] * sy) ** 2 + (rot[axis][2] * sz) ** 2
            )
            for axis in range(3)
        )
        rgb = tuple(_clamp(float(c), 0.0, 255.0) for c in sp.get('rgb', COLORS[0][:3]))
        sp_role = splat_role_by_idx.get(idx_s, sp.get('role'))
        if sp_role is not None and sp_role not in ROLES:
            raise ValueError(f'unknown splat role: {sp_role}')
        prepared.append((mu, (sx, sy, sz), rot, ext, alpha, rgb, sp_role))

    if not prepared:
        raise ValueError('no opaque splats above opacity_min')

    min_world = [min(p[0][i] - p[3][i] for p in prepared) for i in range(3)]
    max_world = [max(p[0][i] + p[3][i] for p in prepared) for i in range(3)]
    anchor = [math.floor(min_world[i] / cell_m) * cell_m for i in range(3)]
    if any((max_world[i] - anchor[i]) / cell_m > 132.0 for i in range(3)):
        raise ValueError('outside current game importer limits')

    inv_cell = 1.0 / cell_m
    cutoff2 = sigma_cutoff * sigma_cutoff
    accum = {}
    core_votes = Counter()

    for mu, (sx, sy, sz), rot, ext, alpha, rgb, sp_role in prepared:
        ix0 = math.floor((mu[0] - ext[0] - anchor[0]) * inv_cell)
        iy0 = math.floor((mu[1] - ext[1] - anchor[1]) * inv_cell)
        iz0 = math.floor((mu[2] - ext[2] - anchor[2]) * inv_cell)
        ix1 = math.floor((mu[0] + ext[0] - anchor[0]) * inv_cell)
        iy1 = math.floor((mu[1] + ext[1] - anchor[1]) * inv_cell)
        iz1 = math.floor((mu[2] + ext[2] - anchor[2]) * inv_cell)
        if (ix1 - ix0 + 1) > 128 or (iy1 - iy0 + 1) > 128 or (iz1 - iz0 + 1) > 128:
            raise ValueError('outside current game importer limits')

        inv_sx2 = 1.0 / (sx * sx)
        inv_sy2 = 1.0 / (sy * sy)
        inv_sz2 = 1.0 / (sz * sz)
        r00, r01, r02 = rot[0]
        r10, r11, r12 = rot[1]
        r20, r21, r22 = rot[2]
        mx, my, mz = mu
        ax, ay, az = anchor
        rc, gc, bc = rgb
        hit_any = False

        for iz in range(iz0, iz1 + 1):
            dz = (az + (iz + 0.5) * cell_m) - mz
            for iy in range(iy0, iy1 + 1):
                dy = (ay + (iy + 0.5) * cell_m) - my
                for ix in range(ix0, ix1 + 1):
                    dx = (ax + (ix + 0.5) * cell_m) - mx
                    dl0 = r00 * dx + r10 * dy + r20 * dz
                    dl1 = r01 * dx + r11 * dy + r21 * dz
                    dl2 = r02 * dx + r12 * dy + r22 * dz
                    r2 = dl0 * dl0 * inv_sx2 + dl1 * dl1 * inv_sy2 + dl2 * dl2 * inv_sz2
                    if r2 <= cutoff2:
                        hit_any = True
                        w = alpha * math.exp(-0.5 * r2)
                        key = (ix, iy, iz)
                        rec = accum.get(key)
                        if rec is None:
                            rec = [0.0, 0.0, 0.0, 0.0, None]
                            accum[key] = rec
                        rec[0] += w
                        rec[1] += w * rc
                        rec[2] += w * gc
                        rec[3] += w * bc
                        if sp_role == 'Core':
                            core_votes[key] += w
                        elif sp_role is not None:
                            if rec[4] is None:
                                rec[4] = Counter()
                            rec[4][ROLES[sp_role]] += w
                        if len(accum) > (1 << 20):
                            raise ValueError('outside current game importer limits')

        if not hit_any:
            hx = math.floor((mx - ax) * inv_cell)
            hy = math.floor((my - ay) * inv_cell)
            hz = math.floor((mz - az) * inv_cell)
            key = (hx, hy, hz)
            rec = accum.get(key)
            if rec is None:
                rec = [0.0, 0.0, 0.0, 0.0, None]
                accum[key] = rec
            rec[0] += alpha
            rec[1] += alpha * rc
            rec[2] += alpha * gc
            rec[3] += alpha * bc
            if sp_role == 'Core':
                core_votes[key] += alpha
            elif sp_role is not None:
                if rec[4] is None:
                    rec[4] = Counter()
                rec[4][ROLES[sp_role]] += alpha

    if not accum:
        raise ValueError('empty voxelized splat volume')

    shift = tuple(min(k[i] for k in accum) for i in range(3))
    cells = {}
    shifted_core_hints = []
    for (ix, iy, iz), (dens, r_sum, g_sum, b_sum, role_cnt) in accum.items():
        if dens <= 0.0:
            continue
        pos = (int(ix - shift[0]), int(iy - shift[1]), int(iz - shift[2]))
        if role_cnt:
            ci = sorted(role_cnt.items(), key=lambda kv: (-kv[1], kv[0]))[0][0]
        else:
            inv_d = 1.0 / dens
            ci = _nearest_non_core_role((r_sum * inv_d, g_sum * inv_d, b_sum * inv_d))
        cells[pos] = ci
        if (ix, iy, iz) in core_votes:
            shifted_core_hints.append(pos)

    for pos, role_name in cell_role_overrides.items():
        if pos in cells and role_name != 'Core':
            cells[pos] = ROLES[role_name]
        elif pos in cells and role_name == 'Core':
            shifted_core_hints.append(pos)

    for lo_b, hi_b, role_name in box_role_overrides:
        for pos in list(cells):
            if all(lo_b[i] <= pos[i] < hi_b[i] for i in range(3)):
                if role_name == 'Core':
                    shifted_core_hints.append(pos)
                else:
                    cells[pos] = ROLES[role_name]

    size = tuple(max(p[i] for p in cells) + 1 for i in range(3))
    if not all(0 < n <= 128 for n in size) or len(cells) > (1 << 20):
        raise ValueError('outside current game importer limits')

    _seal_interior_pinholes(cells, size)
    _seat_core_cube(cells, core_size, shifted_core_hints)

    final_size = tuple(max(p[i] for p in cells) + 1 for i in range(3))
    if not all(0 < n <= 128 for n in final_size) or len(cells) > (1 << 20):
        raise ValueError('outside current game importer limits')
    return cells


def cells_to_boxes(cells):
    """Exact deterministic 3D greedy meshing (X, then Z, then Y per role)."""
    if not cells:
        return []
    by_role = {}
    for pos, ci in cells.items():
        if len(pos) != 3 or any(type(v) is not int or not (0 <= v < 128) for v in pos):
            raise ValueError(f'cell coordinate outside importer integer bounds: {pos}')
        if ci not in INV_ROLES:
            raise ValueError(f'unsupported role index in cells: {ci}')
        by_role.setdefault(ci, set()).add(pos)

    boxes = []
    for ci in sorted(by_role):
        role_name = INV_ROLES[ci]
        prefix = role_name.lower()
        remaining = by_role[ci]
        ordered = sorted(remaining, key=lambda p: (p[1], p[2], p[0]))
        part_idx = 0
        for x0, y0, z0 in ordered:
            if (x0, y0, z0) not in remaining:
                continue
            x1 = x0 + 1
            while (x1, y0, z0) in remaining:
                x1 += 1
            z1 = z0 + 1
            while all((x, y0, z1) in remaining for x in range(x0, x1)):
                z1 += 1
            y1 = y0 + 1
            while all((x, y1, z) in remaining for z in range(z0, z1) for x in range(x0, x1)):
                y1 += 1
            for y in range(y0, y1):
                for z in range(z0, z1):
                    for x in range(x0, x1):
                        remaining.remove((x, y, z))
            boxes.append({
                'name': f'{prefix}_{part_idx:04d}',
                'role': role_name,
                'min': [int(x0), int(y0), int(z0)],
                'max': [int(x1), int(y1), int(z1)],
            })
            part_idx += 1
    return boxes


def convert_ply_to_pack(ply_path, out_dir, name='splat_unit', cell_m=0.1, core_size=2, opacity_min=0.35, z_up=True):
    """Convert an offline .ply 3DGS / point cloud into <name>-boxes.json + RTS VOX/RON pack."""
    if not name or not name.isascii() or any(not (c.isalnum() or c in '_-') for c in name):
        raise ValueError('asset name must be an ASCII filename stem')
    out_dir = Path(out_dir)
    splats = read_ply_splats(ply_path, cell_m=cell_m)
    cells = voxelize_splats(
        splats,
        cell_m=cell_m,
        opacity_min=opacity_min,
        z_up=z_up,
        core_size=core_size,
    )
    boxes = cells_to_boxes(cells)
    out_dir.mkdir(parents=True, exist_ok=True)
    boxes_path = out_dir / f'{name}-boxes.json'
    source = {
        'cell_m': cell_m,
        'axes': 'engine: x right, y up, z back',
        'source_ply': Path(ply_path).name,
        'splat_count': len(splats),
        'box_count': len(boxes),
        'boxes': boxes,
    }
    boxes_path.write_text(json.dumps(source, indent=2), encoding='utf-8')
    size, packed_cells = write_pack(out_dir, boxes, name=name, core_size=core_size)
    return {
        'name': name,
        'size': size,
        'cells': len(packed_cells),
        'boxes': len(boxes),
        'splats': len(splats),
        'boxes_json': str(boxes_path),
        'vox': str(out_dir / 'units' / f'{name}.vox'),
        'ron': str(out_dir / 'units' / f'{name}.ron'),
        'role_counts': dict(sorted(Counter(packed_cells.values()).items())),
    }


def _srgb_byte_to_linear(v):
    return ((v / 255.0 + 0.055) / 1.055) ** 2.4 if v > 10 else v / 3294.6


def init_blender53_project(project_dir, cell_m=0.1):
    """Scaffold a deterministic offline Blender 5.3 Projects context without touching user prefs."""
    if cell_m <= 0 or not math.isfinite(cell_m):
        raise ValueError('cell_m must be positive')
    root = Path(project_dir)
    bp_dir = root / '.blender_project'
    assets_dir = root / 'assets'
    bp_dir.mkdir(parents=True, exist_ok=True)
    assets_dir.mkdir(parents=True, exist_ok=True)

    cell_mm = round(cell_m * 1000)
    toml_path = bp_dir / 'blender_project.toml'
    toml_content = (
        '# Offline Blender 5.3 Project context for rts-vox assets.\n'
        '# Workspace-local configuration; never mutates global Blender user preferences.\n'
        'schema_version = "1.0"\n'
        'blender_minimum = "5.3"\n'
        'name = "rts-vox-art"\n'
        'unit_system = "METRIC"\n'
        'unit_scale = 1.0\n'
        f'cell_m = {cell_m:.6g}\n'
        f'cell_mm = {cell_mm}\n'
        'axes_blender = "x right, y forward, z up"\n'
        'axes_engine = "x right, y up, z back"\n\n'
        '[paths]\n'
        'assets = "assets"\n'
        'palette = "rts_palette.json"\n'
    )
    toml_path.write_text(toml_content, encoding='utf-8')

    json_proj_path = bp_dir / 'blender_project.json'
    proj_meta = {
        'axes_blender': 'x right, y forward, z up',
        'axes_engine': 'x right, y up, z back',
        'blender_minimum': '5.3',
        'cell_m': round(cell_m, 6),
        'cell_mm': cell_mm,
        'name': 'rts-vox-art',
        'paths': {'assets': 'assets', 'palette': 'rts_palette.json'},
        'schema_version': '1.0',
        'unit_scale': 1.0,
        'unit_system': 'METRIC',
    }
    json_proj_path.write_text(json.dumps(proj_meta, indent=2, sort_keys=True) + '\n', encoding='utf-8')

    cats_path = assets_dir / 'blender_assets.cats.txt'
    cats_content = (
        '# This is an Asset Catalog Definition file for Blender.\n'
        '#\n'
        '# Empty lines and lines starting with `#` will be ignored.\n'
        '# The first non-ignored line should be the version indicator.\n'
        '# Other lines are of the format "UUID:catalog/path/for/assets:simple catalog name"\n\n'
        'VERSION 1\n\n'
        '5a9eb6c0-4010-5300-8001-000000000001:rts-vox/roles:rts-vox-roles\n'
        '5a9eb6c0-4010-5300-8002-000000000002:rts-vox/units:rts-vox-units\n'
        '5a9eb6c0-4010-5300-8003-000000000003:rts-vox/splats:rts-vox-splats\n'
    )
    cats_path.write_text(cats_content, encoding='utf-8')

    palette_entries = []
    for role, ci in sorted(ROLES.items(), key=lambda kv: kv[1]):
        rgba = COLORS[ci - 1]
        srgb_01 = [round(c / 255.0, 6) for c in rgba[:3]]
        linear_rgb = [round(_srgb_byte_to_linear(c), 6) for c in rgba[:3]]
        sh_dc = [round((c / 255.0 - 0.5) / SH_C0, 6) for c in rgba[:3]]
        palette_entries.append({
            'core_reserved': role == 'Core',
            'index': ci,
            'linear_rgb': linear_rgb,
            'role': role,
            'sh_dc': sh_dc,
            'srgb_01': srgb_01,
            'srgb_u8': list(rgba),
        })

    palette_path = root / 'rts_palette.json'
    palette_doc = {
        'axes': {
            'blender_z_up': 'x right, y forward, z up',
            'engine_y_up': 'x right, y up, z back',
            'vox_file': 'x right, z back, y up',
        },
        'cell_m': round(cell_m, 6),
        'cell_mm': cell_mm,
        'importer_limits': {'max_file_bytes': 16 << 20, 'max_side': 128, 'max_voxels': 1 << 20},
        'roles': palette_entries,
        'sh_c0': SH_C0,
    }
    palette_path.write_text(json.dumps(palette_doc, indent=2, sort_keys=True) + '\n', encoding='utf-8')

    created = [str(toml_path), str(json_proj_path), str(cats_path), str(palette_path)]
    return {
        'project_dir': str(root),
        'cell_m': round(cell_m, 6),
        'cell_mm': cell_mm,
        'files': created,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--ply', type=Path, default=None, help='Optional 3DGS / point-cloud .ply file to convert')
    parser.add_argument('--cell-mm', type=int, default=100, help='Target body voxel grid in millimetres (default: 100)')
    parser.add_argument('--name', type=str, default=None, help='Unit asset stem (default: splat_unit for --ply, art_lab_scout for fixture)')
    parser.add_argument('--core-size', type=int, default=2, help='Core cube size in voxels (default: 2)')
    parser.add_argument('--opacity-min', type=float, default=0.35, help='Minimum splat opacity threshold in [0, 1]')
    parser.add_argument('--init-blender-project', action='store_true', help='Scaffold offline Blender 5.3 project files in --out')
    args = parser.parse_args()

    if args.cell_mm <= 0:
        raise ValueError('--cell-mm must be positive')
    cell_m = args.cell_mm / 1000.0
    args.out.mkdir(parents=True, exist_ok=True)

    project_info = None
    if args.init_blender_project:
        project_info = init_blender53_project(args.out, cell_m=cell_m)

    if args.ply is not None:
        unit_name = args.name or 'splat_unit'
        summary = convert_ply_to_pack(
            args.ply,
            args.out,
            name=unit_name,
            cell_m=cell_m,
            core_size=args.core_size,
            opacity_min=args.opacity_min,
            z_up=True,
        )
        if project_info is not None:
            summary['blender_project'] = project_info
        print(json.dumps(summary))
        return

    if project_info is not None:
        print(json.dumps(project_info))
        return

    boxes = fixture()
    source = dict(cell_m=0.1, axes='engine: x right, y up, z back', boxes=boxes)
    (args.out / 'scout-source.json').write_text(json.dumps(source, indent=2), encoding='utf-8')
    size, cells = write_pack(args.out / 'exact-pack', boxes, name=args.name or 'art_lab_scout', core_size=args.core_size)
    # Asymmetric solid probe exposes axis, cell-centre and interior-fill errors.
    probe = {(x, y, z): 1 for x in range(8) for y in range(5) for z in range(3)}
    probe[7, 4, 2] = 5
    write_vox(args.out / 'solid-probe.vox', (8, 5, 3), probe)
    print(json.dumps(dict(size=size, cells=len(cells), role_counts=Counter(cells.values()))))


if __name__ == '__main__':
    main()
