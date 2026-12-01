"""Strict Blender cuboid + Blender 5.3 3DGS/PointCloud -> existing RTS VOX/RON format, offline only.

Default strict cuboid mode:
Objects must have custom string property rts_role (Armour/Core/Engine/Weapon/Sensor),
8 box vertices, no modifiers, and world-space corners on the unchanged cell grid.
Arbitrary meshes must go through a separate voxelizer; bounds are NEVER a substitute.

Splat / PointCloud mode (--from-splats / export_splat_objects):
Reads evaluated depsgraph POINTCLOUD / 3DGS attributes (position, radius/scale, rot,
opacity, color, or custom rts_role) and exports through voxelize_splats -> cells_to_boxes -> write_pack.
Usage inside Blender: export_pack(path, cell_m=0.1) or export_splat_objects(path, cell_m=0.1).
No preference/add-on mutation.
"""
import argparse
import itertools
import json
import math
import sys
from pathlib import Path

try:
    import bpy
except ImportError:  # pragma: no cover - allows headless unit testing outside Blender
    bpy = None

sys.path.insert(0, str(Path(__file__).resolve().parent))
from art_pipeline import (
    COLORS,
    INV_ROLES,
    ROLES,
    SH_C0,
    _clamp,
    _normalize_quat,
    _quat_to_mat3,
    _sigmoid,
    cells_to_boxes,
    voxelize_splats,
    write_pack,
)


def export_pack(path, cell_m, name='art_lab_scout', core_size=2):
    if bpy is None:
        raise RuntimeError('bpy is required to export Blender scene objects')
    if cell_m <= 0:
        raise ValueError('cell size must be positive and match the target body')
    boxes = []
    for obj in sorted(bpy.context.scene.objects, key=lambda o: o.name):
        role = obj.get('rts_role')
        if role is None:
            continue
        if role not in ROLES or obj.type != 'MESH' or len(obj.data.vertices) != 8 or obj.modifiers:
            raise ValueError(f'{obj.name}: expected an unmodified role-tagged cuboid')
        points = []
        for vertex in obj.data.vertices:
            v = obj.matrix_world @ vertex.co
            raw = (v.x / cell_m, v.z / cell_m, -v.y / cell_m)
            p = tuple(round(c) for c in raw)
            if any(abs(c-i) > 1e-4 for c, i in zip(raw, p)):
                raise ValueError(f'{obj.name}: corner outside the fixed voxel grid')
            points.append(p)
        axes = [sorted({p[i] for p in points}) for i in range(3)]
        if any(len(axis) != 2 for axis in axes) or set(points) != set(itertools.product(*axes)):
            raise ValueError(f'{obj.name}: rotated or non-cuboid geometry')
        if len(obj.data.polygons) != 6 or any(len(face.vertices) != 4 for face in obj.data.polygons):
            raise ValueError(f'{obj.name}: expected six box faces')
        for face in obj.data.polygons:
            if not any(len({points[i][axis] for i in face.vertices}) == 1 for axis in range(3)):
                raise ValueError(f'{obj.name}: non-planar box face')
        boxes.append(dict(name=obj.name, role=role, min=[a[0] for a in axes], max=[a[1] for a in axes]))
    if not boxes:
        raise ValueError('no rts_role objects')
    return write_pack(path, boxes, name, core_size)


def _linear_to_srgb_u8(c):
    c = _clamp(float(c), 0.0, 1.0)
    srgb = 12.92 * c if c <= 0.0031308 else 1.055 * (c ** (1.0 / 2.4)) - 0.055
    return _clamp(srgb, 0.0, 1.0) * 255.0


def _euler_xyz_to_quat(rx, ry, rz):
    cx, sx = math.cos(0.5 * rx), math.sin(0.5 * rx)
    cy, sy = math.cos(0.5 * ry), math.sin(0.5 * ry)
    cz, sz = math.cos(0.5 * rz), math.sin(0.5 * rz)
    return _normalize_quat(
        cx * cy * cz + sx * sy * sz,
        sx * cy * cz - cx * sy * sz,
        cx * sy * cz + sx * cy * sz,
        cx * cy * sz - sx * sy * cz,
    )


def _mat3_to_quat(m):
    m00, m01, m02 = m[0]
    m10, m11, m12 = m[1]
    m20, m21, m22 = m[2]
    tr = m00 + m11 + m22
    if tr > 0.0:
        s = math.sqrt(tr + 1.0) * 2.0
        return _normalize_quat(0.25 * s, (m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s)
    if m00 > m11 and m00 > m22:
        s = math.sqrt(1.0 + m00 - m11 - m22) * 2.0
        return _normalize_quat((m21 - m12) / s, 0.25 * s, (m01 + m10) / s, (m02 + m20) / s)
    if m11 > m22:
        s = math.sqrt(1.0 + m11 - m00 - m22) * 2.0
        return _normalize_quat((m02 - m20) / s, (m01 + m10) / s, 0.25 * s, (m12 + m21) / s)
    s = math.sqrt(1.0 + m22 - m00 - m11) * 2.0
    return _normalize_quat((m10 - m01) / s, (m02 + m20) / s, (m12 + m21) / s, 0.25 * s)


def _extract_matrix4(mat):
    if mat is None:
        return (
            (1.0, 0.0, 0.0, 0.0),
            (0.0, 1.0, 0.0, 0.0),
            (0.0, 0.0, 1.0, 0.0),
            (0.0, 0.0, 0.0, 1.0),
        )
    return tuple(tuple(float(mat[r][c]) for c in range(4)) for r in range(4))


def _sym3_eigen(cov):
    """Exact 3x3 real symmetric eigendecomposition via Jacobi rotations.

    Returns `(radii, r_world)` where `Sigma = cov = R @ diag(radii^2) @ R^T`,
    `radii = (s0, s1, s2)` sorted descending, and `det(r_world) == +1`.
    """
    a = [
        [float(cov[0][0]), float(cov[0][1]), float(cov[0][2])],
        [float(cov[1][0]), float(cov[1][1]), float(cov[1][2])],
        [float(cov[2][0]), float(cov[2][1]), float(cov[2][2])],
    ]
    v = [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
    ]
    pairs = ((0, 1), (0, 2), (1, 2))
    for _ in range(16):
        off = abs(a[0][1]) + abs(a[0][2]) + abs(a[1][2])
        if off <= 1e-15 * (abs(a[0][0]) + abs(a[1][1]) + abs(a[2][2]) + 1.0):
            break
        for p, q in pairs:
            apq = a[p][q]
            if abs(apq) <= 1e-18:
                continue
            tau = (a[q][q] - a[p][p]) / (2.0 * apq)
            t = (1.0 if tau >= 0.0 else -1.0) / (abs(tau) + math.sqrt(1.0 + tau * tau))
            c = 1.0 / math.sqrt(1.0 + t * t)
            s = t * c
            app = a[p][p]
            aqq = a[q][q]
            a[p][p] = c * c * app - 2.0 * s * c * apq + s * s * aqq
            a[q][q] = s * s * app + 2.0 * s * c * apq + c * c * aqq
            a[p][q] = 0.0
            a[q][p] = 0.0
            r = 3 - p - q
            arp = a[r][p]
            arq = a[r][q]
            a[r][p] = c * arp - s * arq
            a[p][r] = a[r][p]
            a[r][q] = s * arp + c * arq
            a[q][r] = a[r][q]
            for i in range(3):
                vip = v[i][p]
                viq = v[i][q]
                v[i][p] = c * vip - s * viq
                v[i][q] = s * vip + c * viq

    order = sorted((0, 1, 2), key=lambda k: a[k][k], reverse=True)
    radii = tuple(max(1e-5, math.sqrt(max(0.0, a[k][k]))) for k in order)
    u0 = [v[0][order[0]], v[1][order[0]], v[2][order[0]]]
    u1 = [v[0][order[1]], v[1][order[1]], v[2][order[1]]]
    # Enforce right-handed SO(3) (`det(R_world) == +1`) even under mirrored object matrices.
    u2 = [
        u0[1] * u1[2] - u0[2] * u1[1],
        u0[2] * u1[0] - u0[0] * u1[2],
        u0[0] * u1[1] - u0[1] * u1[0],
    ]
    r_world = (
        (u0[0], u1[0], u2[0]),
        (u0[1], u1[1], u2[1]),
        (u0[2], u1[2], u2[2]),
    )
    return radii, r_world


def _transform_splat_world(m4, pos, sigma, quat):
    px, py, pz = pos
    wx = m4[0][0] * px + m4[0][1] * py + m4[0][2] * pz + m4[0][3]
    wy = m4[1][0] * px + m4[1][1] * py + m4[1][2] * pz + m4[1][3]
    wz = m4[2][0] * px + m4[2][1] * py + m4[2][2] * pz + m4[2][3]

    rloc = _quat_to_mat3(quat)
    # Columns of A = L @ R_local @ diag(sigma); exact world covariance is Sigma = A @ A^T.
    cols = []
    for k in range(3):
        sk = float(sigma[k])
        lx, ly, lz = rloc[0][k] * sk, rloc[1][k] * sk, rloc[2][k] * sk
        cols.append([
            m4[0][0] * lx + m4[0][1] * ly + m4[0][2] * lz,
            m4[1][0] * lx + m4[1][1] * ly + m4[1][2] * lz,
            m4[2][0] * lx + m4[2][1] * ly + m4[2][2] * lz,
        ])
    cov = [
        [
            cols[0][r] * cols[0][c] + cols[1][r] * cols[1][c] + cols[2][r] * cols[2][c]
            for c in range(3)
        ]
        for r in range(3)
    ]
    radii, r_world = _sym3_eigen(cov)
    return (wx, wy, wz), radii, _mat3_to_quat(r_world)


def _get_attr(attrs, name):
    if attrs is None:
        return None
    if hasattr(attrs, 'get'):
        return attrs.get(name)
    try:
        return attrs[name]
    except (KeyError, IndexError, TypeError):
        return None


def _extract_pointcloud_datablock(eval_obj):
    if getattr(eval_obj, 'type', None) == 'POINTCLOUD' and getattr(eval_obj, 'data', None) is not None:
        return eval_obj.data
    eval_geom_fn = getattr(eval_obj, 'evaluated_geometry', None)
    if callable(eval_geom_fn):
        geom = eval_geom_fn()
        pc = getattr(geom, 'pointcloud', None)
        if pc is not None:
            return pc
    return None


def export_splat_objects(path, cell_m, name='splat_unit', core_size=2, opacity_min=0.35):
    """Export Blender 5.3 POINTCLOUD / 3DGS scene objects via voxelize_splats -> cells_to_boxes -> write_pack."""
    if bpy is None:
        raise RuntimeError('bpy is required to export Blender scene objects')
    if cell_m <= 0:
        raise ValueError('cell size must be positive and match the target body')

    depsgraph = bpy.context.evaluated_depsgraph_get()
    splats = []

    for orig_obj in sorted(bpy.context.scene.objects, key=lambda o: o.name):
        eval_obj = orig_obj.evaluated_get(depsgraph) if hasattr(orig_obj, 'evaluated_get') else orig_obj
        pc = _extract_pointcloud_datablock(eval_obj)
        if pc is None:
            continue

        obj_role = orig_obj.get('rts_role') if hasattr(orig_obj, 'get') else None
        if obj_role is None and hasattr(eval_obj, 'get'):
            obj_role = eval_obj.get('rts_role')
        if obj_role is not None and obj_role not in ROLES:
            raise ValueError(f'{orig_obj.name}: unknown rts_role {obj_role!r}')

        attrs = getattr(pc, 'attributes', None)
        pos_attr = _get_attr(attrs, 'position')
        points_seq = getattr(pc, 'points', None)
        if pos_attr is not None:
            n_points = len(pos_attr.data)
        elif points_seq is not None:
            n_points = len(points_seq)
        else:
            n_points = 0
        if n_points == 0:
            continue

        s0_attr = _get_attr(attrs, 'scale_0')
        s1_attr = _get_attr(attrs, 'scale_1')
        s2_attr = _get_attr(attrs, 'scale_2')
        has_log_scale = all(a is not None for a in (s0_attr, s1_attr, s2_attr))
        scale_attr = _get_attr(attrs, 'scale')
        radius_attr = _get_attr(attrs, 'radius')

        r0_attr = _get_attr(attrs, 'rot_0')
        r1_attr = _get_attr(attrs, 'rot_1')
        r2_attr = _get_attr(attrs, 'rot_2')
        r3_attr = _get_attr(attrs, 'rot_3')
        has_rot4 = all(a is not None for a in (r0_attr, r1_attr, r2_attr, r3_attr))
        rot_attr = _get_attr(attrs, 'rot') or _get_attr(attrs, 'rotation')

        fdc0 = _get_attr(attrs, 'f_dc_0')
        fdc1 = _get_attr(attrs, 'f_dc_1')
        fdc2 = _get_attr(attrs, 'f_dc_2')
        has_sh = all(a is not None for a in (fdc0, fdc1, fdc2))
        color_attr = _get_attr(attrs, 'color') or _get_attr(attrs, 'Col')

        op_attr = _get_attr(attrs, 'opacity')
        raw_opacities = None
        op_is_logit = False
        if op_attr is not None:
            raw_opacities = [float(op_attr.data[i].value) for i in range(n_points)]
            op_is_logit = has_sh or has_log_scale or any(v < 0.0 or v > 1.0 for v in raw_opacities)

        pt_role_attr = _get_attr(attrs, 'rts_role')
        mat = getattr(eval_obj, 'active_material', None)
        mat_rgb = None
        if mat is not None and getattr(mat, 'diffuse_color', None) is not None:
            dc = mat.diffuse_color
            mat_rgb = (_linear_to_srgb_u8(dc[0]), _linear_to_srgb_u8(dc[1]), _linear_to_srgb_u8(dc[2]))

        m4 = _extract_matrix4(getattr(eval_obj, 'matrix_world', None))
        default_sigma = 0.5 * cell_m

        for i in range(n_points):
            if pos_attr is not None:
                pv = pos_attr.data[i].vector
                local_pos = (float(pv[0]), float(pv[1]), float(pv[2]))
            else:
                co = points_seq[i].co
                local_pos = (float(co[0]), float(co[1]), float(co[2]))

            if has_log_scale:
                local_sigma = (
                    math.exp(_clamp(float(s0_attr.data[i].value), -30.0, 10.0)),
                    math.exp(_clamp(float(s1_attr.data[i].value), -30.0, 10.0)),
                    math.exp(_clamp(float(s2_attr.data[i].value), -30.0, 10.0)),
                )
            elif scale_attr is not None:
                elem = scale_attr.data[i]
                if hasattr(elem, 'vector'):
                    sv = elem.vector
                    local_sigma = tuple(max(1e-5, abs(float(sv[k]))) for k in range(3))
                else:
                    s_val = max(1e-5, abs(float(elem.value)))
                    local_sigma = (s_val, s_val, s_val)
            elif radius_attr is not None:
                r_val = float(radius_attr.data[i].value)
                r_eff = max(1e-5, abs(r_val)) if r_val != 0.0 else default_sigma
                local_sigma = (r_eff, r_eff, r_eff)
            elif points_seq is not None and hasattr(points_seq[i], 'radius') and float(points_seq[i].radius) > 0.0:
                r_eff = float(points_seq[i].radius)
                local_sigma = (r_eff, r_eff, r_eff)
            else:
                local_sigma = (default_sigma, default_sigma, default_sigma)

            if has_rot4:
                local_quat = _normalize_quat(
                    float(r0_attr.data[i].value),
                    float(r1_attr.data[i].value),
                    float(r2_attr.data[i].value),
                    float(r3_attr.data[i].value),
                )
            elif rot_attr is not None:
                relem = rot_attr.data[i]
                rv = getattr(relem, 'value', None)
                if rv is None or isinstance(rv, (int, float)):
                    rv = getattr(relem, 'vector', (1.0, 0.0, 0.0, 0.0))
                rv = tuple(float(x) for x in rv)
                if len(rv) == 4:
                    local_quat = _normalize_quat(*rv)
                elif len(rv) == 3:
                    local_quat = _euler_xyz_to_quat(*rv)
                else:
                    local_quat = (1.0, 0.0, 0.0, 0.0)
            else:
                local_quat = (1.0, 0.0, 0.0, 0.0)

            alpha_from_color = None
            if has_sh:
                rgb = (
                    _clamp(0.5 + SH_C0 * float(fdc0.data[i].value), 0.0, 1.0) * 255.0,
                    _clamp(0.5 + SH_C0 * float(fdc1.data[i].value), 0.0, 1.0) * 255.0,
                    _clamp(0.5 + SH_C0 * float(fdc2.data[i].value), 0.0, 1.0) * 255.0,
                )
            elif color_attr is not None:
                celem = color_attr.data[i]
                if hasattr(celem, 'color_srgb'):
                    cs = celem.color_srgb
                    rgb = tuple(_clamp(float(cs[k]), 0.0, 1.0) * 255.0 for k in range(3))
                    if len(cs) >= 4:
                        alpha_from_color = _clamp(float(cs[3]), 0.0, 1.0)
                else:
                    cv = getattr(celem, 'color', None) or getattr(celem, 'vector', (0.345, 0.424, 0.388, 1.0))
                    if len(cv) >= 4:
                        alpha_from_color = _clamp(float(cv[3]), 0.0, 1.0)
                    dtype = getattr(color_attr, 'data_type', '')
                    if dtype == 'FLOAT_COLOR':
                        rgb = tuple(_linear_to_srgb_u8(cv[k]) for k in range(3))
                    elif max(float(cv[0]), float(cv[1]), float(cv[2])) <= 1.0:
                        rgb = tuple(_clamp(float(cv[k]), 0.0, 1.0) * 255.0 for k in range(3))
                    else:
                        rgb = tuple(_clamp(float(cv[k]), 0.0, 255.0) for k in range(3))
            elif mat_rgb is not None:
                rgb = mat_rgb
            else:
                rgb = tuple(float(c) for c in COLORS[0][:3])

            if raw_opacities is not None:
                opacity = _sigmoid(raw_opacities[i]) if op_is_logit else _clamp(raw_opacities[i], 0.0, 1.0)
            elif alpha_from_color is not None:
                opacity = alpha_from_color
            else:
                opacity = 1.0

            sp_role = obj_role
            if pt_role_attr is not None:
                pr_val = int(pt_role_attr.data[i].value)
                if pr_val in INV_ROLES:
                    sp_role = INV_ROLES[pr_val]

            w_pos, w_sigma, w_quat = _transform_splat_world(m4, local_pos, local_sigma, local_quat)
            splats.append({
                'xyz': w_pos,
                'sigma': w_sigma,
                'rot': w_quat,
                'opacity': opacity,
                'rgb': rgb,
                'role': sp_role,
            })

    if not splats:
        raise ValueError('no POINTCLOUD / splat objects')

    out_path = Path(path)
    cells = voxelize_splats(
        splats,
        cell_m=cell_m,
        opacity_min=opacity_min,
        z_up=True,
        core_size=core_size,
    )
    boxes = cells_to_boxes(cells)
    out_path.mkdir(parents=True, exist_ok=True)
    (out_path / f'{name}-boxes.json').write_text(
        json.dumps(
            {
                'cell_m': cell_m,
                'axes': 'engine: x right, y up, z back',
                'splat_count': len(splats),
                'box_count': len(boxes),
                'boxes': boxes,
            },
            indent=2,
        ),
        encoding='utf-8',
    )
    return write_pack(out_path, boxes, name, core_size)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--cell-mm', type=int, required=True, help='Existing target body grid; this does not change game settings')
    parser.add_argument('--core-size', type=int, default=2)
    parser.add_argument('--name', default=None)
    parser.add_argument('--from-splats', action='store_true', help='Export Blender 5.3 POINTCLOUD / 3DGS objects via splat voxelizer')
    parser.add_argument('--opacity-min', type=float, default=0.35, help='Minimum splat opacity threshold for --from-splats')
    args = parser.parse_args(sys.argv[sys.argv.index('--') + 1:])
    if args.from_splats:
        unit_name = args.name or 'splat_unit'
        size, cells = export_splat_objects(args.out, args.cell_mm / 1000, unit_name, args.core_size, args.opacity_min)
    else:
        unit_name = args.name or 'art_lab_scout'
        size, cells = export_pack(args.out, args.cell_mm / 1000, unit_name, args.core_size)
    print(f'RTS_EXPORT: {size}, {len(cells)} cells')
