"""Build T-3000 "BEHEMOTH" — Experimental Quantum Siege Tank (AAA PBR VXM2 Showcase).

Faithful high-detail hard-surface reconstruction of `06_behemoth_quantum.jpg`:
- Clean horizontal turret bearing plane at `Z_SPLIT = 1.84` (0 hull/turret cross-bleed)
- Quad articulated mag-lev drive pods with 5 recessed roadwheels + sprockets, chevron tread cleats,
  segmented cyan mag-lev lower track teeth, Boolean-recessed outer quantum core exhaust vents,
  and articulated hull trunnion knuckles with twin telescoping blue-glowing quantum pistons
- Multi-layered interlocking metamaterial stealth hull carapace with real dark structural gaps,
  Boolean-recessed driver optic visor, twin swept-forward triangular plasma-edged ram fangs,
  deep Boolean-carved flank Nanite Repair Drone Launch Bays (with gantry ribs & docked drone),
  and rear stepped reactor deck with twin recessed Quantum Fusion thruster nozzles
- Multi-faceted 10-sided stealth siege turret with recessed diagonal cyan quantum seam grooves,
  outboard ERA/sensor cheek modules, Boolean-recessed 3-cell flush VLS missile bays, octagonal
  commander cupola with 6 individual recessed cyan vision blocks, true Goldberg hexagonal geodesic
  Quantum Shield Generator Dome, rear electronics bustle + twin whip antennas, and sculpted
  stealth mantlet + 6-ring 500mm Quantum Particle Railgun with slotted heavy muzzle brake.

Usage:
    D:/rts-vox-tools/venv/Scripts/python.exe scripts/aaa_behemoth_t3000.py [--tex-size 1024|2048|4096]
"""
from __future__ import annotations

import argparse
import math
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))

import aaa_blender_kit as kit  # noqa: E402
from aaa_recipe import Finish  # noqa: E402

TEX_DIR = Path("D:/rts-vox-aaa-20261219/textures")
OUT_ROOT = Path("D:/rts-vox-aaa-20261219/behemoth")
Z_SPLIT = 1.84  # Exact hull (< 1.84) / rotating turret (>= 1.84) bearing plane in Blender Z (GLB Y)


def _rect_ring_x(x: float, cy: float, hw: float, z0: float, z1: float, ch_y: float = 0.14, ch_z: float = 0.12) -> list[tuple[float, float, float]]:
    """8-point chamfered rectangular cross-section perpendicular to X."""
    cy_c = min(hw * 0.46, ch_y)
    cz_c = min((z1 - z0) * 0.46, ch_z)
    return [
        (x, cy - hw + cy_c, z0),
        (x, cy + hw - cy_c, z0),
        (x, cy + hw, z0 + cz_c),
        (x, cy + hw, z1 - cz_c),
        (x, cy + hw - cy_c, z1),
        (x, cy - hw + cy_c, z1),
        (x, cy - hw, z1 - cz_c),
        (x, cy - hw, z0 + cz_c),
    ]


def _stealth_ring_z(
    z: float,
    cx: float,
    rx_fwd: float,
    rx_aft: float,
    ry: float,
    nose_w_frac: float = 0.42,
    tail_w_frac: float = 0.56,
    shoulder_x_frac: float = 0.22,
) -> list[tuple[float, float, float]]:
    """8-point military stealth armor planform ring at height `z`."""
    nw = ry * nose_w_frac
    tw = ry * tail_w_frac
    sx_f = cx + rx_fwd * shoulder_x_frac
    sx_a = cx - rx_aft * 0.42
    return [
        (cx + rx_fwd, -nw, z),
        (cx + rx_fwd, nw, z),
        (sx_f, ry, z),
        (sx_a, ry * 0.96, z),
        (cx - rx_aft, tw, z),
        (cx - rx_aft, -tw, z),
        (sx_a, -ry * 0.96, z),
        (sx_f, -ry, z),
    ]


def build_track_pod(
    prefix: str,
    cx: float,
    cy: float,
    is_front: bool,
    mats: dict,
    objs: list,
) -> None:
    """Build one articulated mag-lev drive pod + running gear + recessed side core exhaust + twin suspension."""
    side = 1.0 if cy >= 0.0 else -1.0
    half_len = 1.56
    half_w = 0.54

    # 1. Inner dark track frame & recessed running-gear bogie beam
    track_pts_xz = [
        (cx - half_len + 0.38, 0.03),
        (cx + half_len - 0.38, 0.03),
        (cx + half_len - 0.02, 0.38),
        (cx + half_len - 0.20, 0.74),
        (cx - half_len + 0.20, 0.74),
        (cx - half_len + 0.02, 0.38),
    ]
    objs.append(
        kit.make_prism_y(
            f"{prefix}_track_core",
            track_pts_xz,
            cy - half_w * 0.88,
            cy + half_w * 0.88,
            mat=mats["track_rubber"],
            bevel=0.022,
        )
    )
    # Recessed dark steel bogie side-rail inside the roadwheel cavity
    objs.append(
        kit.make_box(
            f"{prefix}_bogie_beam",
            (cx - 1.05, cy - half_w * 0.94, 0.24),
            (cx + 1.05, cy + half_w * 0.94, 0.44),
            mat=mats["subframe_dark"],
            bevel=0.015,
        )
    )

    # 2. 5 detailed roadwheels + front/rear drive sprockets with flanged rims, hub bolts & suspension balancers
    wheel_specs = [
        (-1.20, 0.38, 0.205, True),   # rear sprocket
        (-0.78, 0.25, 0.195, False),
        (-0.39, 0.25, 0.195, False),
        (0.00, 0.25, 0.195, False),
        (0.39, 0.25, 0.195, False),
        (0.78, 0.25, 0.195, False),
        (1.20, 0.38, 0.205, True),    # front idler/sprocket
    ]
    for idx, (dx, wz, wr, is_sprocket) in enumerate(wheel_specs):
        hw_wheel = half_w * 0.98
        w_mat = mats["gunmetal"] if is_sprocket else mats["steel_machined"]
        # Stepped double-flanged roadwheel drum (outer lip + deep dish + inner tire ring)
        objs.append(
            kit.make_lathe(
                f"{prefix}_wheel_{idx}",
                [
                    (-hw_wheel, wr * 0.48),
                    (-hw_wheel, wr),
                    (-hw_wheel + 0.06, wr),
                    (-hw_wheel + 0.09, wr * 0.74),
                    (-hw_wheel + 0.14, wr * 0.86),
                    (hw_wheel - 0.14, wr * 0.86),
                    (hw_wheel - 0.09, wr * 0.74),
                    (hw_wheel - 0.06, wr),
                    (hw_wheel, wr),
                    (hw_wheel, wr * 0.48),
                ],
                axis_origin=(cx + dx, cy, wz),
                axis="Y",
                segments=20,
                mat=w_mat,
            )
        )
        # Outer protective armored hub cap + copper bearing collar on visible outer flank
        y_cap_0 = cy + side * (hw_wheel - 0.03)
        y_cap_1 = cy + side * (hw_wheel + 0.045)
        objs.append(
            kit.make_lathe(
                f"{prefix}_hubcap_{idx}",
                [
                    (min(y_cap_0, y_cap_1), wr * 0.42),
                    (0.5 * (y_cap_0 + y_cap_1), wr * 0.36),
                    (max(y_cap_0, y_cap_1), wr * 0.28),
                ],
                axis_origin=(cx + dx, 0.0, wz),
                axis="Y",
                segments=8,
                mat=mats["copper_accent"] if is_sprocket else mats["armor_dark"],
            )
        )
        # Articulated suspension swing-arm balancer linking bogie beam to roadwheel axle
        if not is_sprocket:
            bal = kit.make_oriented_box(
                f"{prefix}_balancer_{idx}",
                (cx + dx - 0.14, cy + side * (half_w * 0.86), 0.39),
                (cx + dx, cy + side * (half_w * 0.90), wz + 0.03),
                width=0.06,
                height=0.07,
                mat=mats["gunmetal"],
                bevel=0.008,
            )
            if bal:
                objs.append(bal)

    # 3. Sculpted heavy tread grousers/cleats + segmented glowing cyan mag-lev guide teeth along lower track!
    n_ground = 9
    for i in range(n_ground):
        tx = cx - 1.08 + 2.16 * i / (n_ground - 1)
        objs.append(
            kit.make_box(
                f"{prefix}_grouser_b_{i}",
                (tx - 0.075, cy - half_w * 0.96, 0.00),
                (tx + 0.075, cy + half_w * 0.96, 0.065),
                mat=mats["track_rubber"],
                bevel=0.010,
            )
        )
        # Segmented recessed cyan mag-lev guide tooth tucked into outer & inner lower track rim
        if i % 2 == 0:
            objs.append(
                kit.make_box(
                    f"{prefix}_magtooth_b_{i}",
                    (tx - 0.065, cy - half_w * 0.93, 0.055),
                    (tx + 0.065, cy + half_w * 0.93, 0.105),
                    mat=mats["cyan_deep"],
                    bevel=0.006,
                )
            )

    # Angled approach/departure ramp tread shoes & glowing mag-lev corner teeth (matches concept track glow!)
    for sx in (-1.0, 1.0):
        for k, (off_x, off_z) in enumerate(((1.22, 0.12), (1.36, 0.25), (1.46, 0.40))):
            tx = cx + sx * off_x
            b_shoe = kit.make_oriented_box(
                f"{prefix}_ramp_shoe_{int(sx+1)}_{k}",
                (tx - sx * 0.06, cy, off_z - 0.04),
                (tx + sx * 0.06, cy, off_z + 0.05),
                width=half_w * 1.90,
                height=0.055,
                mat=mats["track_rubber"],
                bevel=0.008,
                up_hint=(-sx * 0.7, 0.0, 0.7),
            )
            if b_shoe:
                objs.append(b_shoe)
            if k in (0, 2):
                g_tooth = kit.make_oriented_box(
                    f"{prefix}_ramp_glow_{int(sx+1)}_{k}",
                    (tx - sx * 0.05, cy, off_z - 0.02),
                    (tx + sx * 0.05, cy, off_z + 0.04),
                    width=half_w * 1.84,
                    height=0.036,
                    mat=mats["cyan_core" if k == 2 else "cyan_deep"],
                    bevel=0.005,
                    up_hint=(-sx * 0.7, 0.0, 0.7),
                )
                if g_tooth:
                    objs.append(g_tooth)

    # 4. Heavy multi-faceted stealth sponson fender + recessed dorsal expansion seams + outer flank core exhaust
    fw = half_w + 0.11
    fender_rings = [
        _rect_ring_x(cx - half_len - 0.06, cy, fw * 0.78, 0.48, 0.88, 0.14, 0.12),
        _rect_ring_x(cx - half_len + 0.28, cy, fw, 0.46, 1.22, 0.16, 0.14),
        _rect_ring_x(cx - 0.48, cy, fw + 0.03, 0.48, 1.28, 0.17, 0.15),
        _rect_ring_x(cx + 0.48, cy, fw + 0.03, 0.48, 1.27, 0.17, 0.15),
        _rect_ring_x(cx + half_len - 0.26, cy, fw, 0.45, 1.18, 0.16, 0.14),
        _rect_ring_x(cx + half_len + 0.08, cy, fw * 0.76, 0.44, 0.82, 0.14, 0.12),
    ]
    fender_obj = kit.make_loft(f"{prefix}_fender_body", fender_rings, mat=mats["armor_primary"], bevel=0.024)

    # Carve a crisp recessed side equipment bay into the outer fender wall + 2 sleek dorsal expansion grooves!
    y_outer = cy + side * (fw + 0.03)
    y_cut_in = cy + side * (fw - 0.07)
    side_cutter = kit.make_box(
        f"{prefix}_side_cut",
        (cx - 0.80, min(y_outer + side * 0.05, y_cut_in), 0.62),
        (cx + 0.80, max(y_outer + side * 0.05, y_cut_in), 1.04),
        mat=mats["subframe_dark"],
        bevel=0.016,
    )
    kit.boolean_cut(fender_obj, side_cutter, delete_cutter=True)

    for idx_g, gx_off in enumerate((-0.42, 0.42)):
        g_cut = kit.make_box(
            f"{prefix}_dorsal_seam_cut_{idx_g}",
            (cx + gx_off - 0.020, cy - fw * 0.86, 1.235),
            (cx + gx_off + 0.020, cy + fw * 0.86, 1.33),
            mat=mats["subframe_dark"],
            bevel=0.004,
        )
        kit.boolean_cut(fender_obj, g_cut, delete_cutter=True)
    objs.append(fender_obj)

    # Sleek tapered flank framing plates + raised tactical team-color shoulder stripe + core exhaust vent
    for sx_p, (xa, xb) in enumerate(((-0.76, -0.32), (0.32, 0.76))):
        objs.append(
            kit.make_box(
                f"{prefix}_flank_plate_{sx_p}",
                (cx + xa, min(y_cut_in, y_outer - side * 0.015), 0.65),
                (cx + xb, max(y_cut_in, y_outer - side * 0.015), 1.01),
                mat=mats["armor_dark"],
                bevel=0.014,
            )
        )
    # Bolted dorsal appliqué armor plates + faction team-color tactical identification band on pod roof!
    for idx_ap, (ax0, ax1) in enumerate(((-1.05, -0.48), (0.48, 1.05))):
        objs.append(
            kit.make_box(
                f"{prefix}_dorsal_applique_{idx_ap}",
                (cx + ax0, cy - fw * 0.72, 1.24),
                (cx + ax1, cy + fw * 0.72, 1.315),
                mat=mats["armor_light"] if idx_ap == 1 else mats["armor_dark"],
                bevel=0.016,
            )
        )
        _cassette(objs, mats, prefix+"_shield", cx+ax0+.031, cx+ax1-.031,
                  cy-.426, cy+.426, 1.315, "armor_light" if idx_ap else "armor_primary")
    # Leave dark cut edges around the painted top face of each shoulder.
    objs.append(
        kit.make_box(
            f"{prefix}_team_pod_band",
            (cx - 0.34, cy - fw * 0.80, 1.255),
            (cx + 0.34, cy + fw * 0.80, 1.325),
            mat=mats["armor_team"],
            bevel=0.012,
        )
    )
    panel = objs[-1]
    kit.apply_all_modifiers(panel)
    panel.data.materials.append(mats["armor_dark"])
    for face in panel.data.polygons:
        if face.normal.z < .95:
            face.material_index = 1
    # Raised stiffening ribs & corner tie-down bolts on pod armor
    for rib_x in (-1.18, 1.18):
        objs.append(
            kit.make_box(
                f"{prefix}_stiff_rib_{int(rib_x*10)}",
                (cx + rib_x - 0.05, cy - fw * 0.66, 1.10),
                (cx + rib_x + 0.05, cy + fw * 0.66, 1.22),
                mat=mats["gunmetal"],
                bevel=0.010,
            )
        )
    objs.append(
        kit.make_box(
            f"{prefix}_exhaust_bezel",
            (cx - 0.28, min(y_cut_in, y_outer - side * 0.014), 0.67),
            (cx + 0.28, max(y_cut_in, y_outer - side * 0.014), 0.99),
            mat=mats["gunmetal"],
            bevel=0.012,
        )
    )
    objs.append(
        kit.make_box(
            f"{prefix}_exhaust_glow_well",
            (cx - 0.21, min(y_cut_in, y_outer - side * 0.010), 0.73),
            (cx + 0.21, max(y_cut_in, y_outer - side * 0.010), 0.93),
            mat=mats["cyan_deep"],
            bevel=0.006,
        )
    )
    objs.append(
        kit.make_box(
            f"{prefix}_exhaust_glow_core",
            (cx - 0.17, min(y_cut_in, y_outer - side * 0.007), 0.79),
            (cx + 0.17, max(y_cut_in, y_outer - side * 0.007), 0.87),
            mat=mats["cyan_core"],
            bevel=0.004,
        )
    )

    # 5. Articulated Hull Shoulder Knuckle Housing + Prominent Twin Quantum-Hydraulic Pistons!
    hx_knuckle = 1.24 if is_front else -1.28
    hy_pod = cy - side * (fw - 0.04)

    objs.append(
        kit.make_prism_y(
            f"{prefix}_trunnion_housing",
            [
                (hx_knuckle - 0.38, 0.78),
                (hx_knuckle + 0.38, 0.78),
                (hx_knuckle + 0.44, 1.04),
                (hx_knuckle + 0.28, 1.34),
                (hx_knuckle - 0.28, 1.34),
                (hx_knuckle - 0.44, 1.04),
            ],
            min(side * 1.18, side * 1.58),
            max(side * 1.18, side * 1.58),
            end_inset=0.14,
            mat=mats["armor_dark"],
            bevel=0.022,
        )
    )
    objs.append(
        kit.make_lathe(
            f"{prefix}_trunnion_pin",
            [(-0.34, 0.18), (0.34, 0.18)],
            axis_origin=(hx_knuckle, side * 1.52, 1.10),
            axis="X",
            segments=18,
            mat=mats["steel_machined"],
        )
    )
    objs.append(
        kit.make_box(
            f"{prefix}_pod_clevis",
            (cx - 0.42, min(hy_pod - side * 0.10, hy_pod + side * 0.08), 0.74),
            (cx + 0.42, max(hy_pod - side * 0.10, hy_pod + side * 0.08), 1.14),
            mat=mats["gunmetal"],
            bevel=0.018,
        )
    )

    # Twin parallel telescoping quantum-hydraulic cylinders positioned clearly & prominently across the shoulder gap!
    dir_x = 1.0 if is_front else -1.0
    piston_pairs = (
        ((hx_knuckle - dir_x * 0.14, side * 1.46, 1.28), (cx - dir_x * 0.24, hy_pod, 1.10)),
        ((hx_knuckle + dir_x * 0.20, side * 1.46, 1.04), (cx + dir_x * 0.12, hy_pod, 0.88)),
    )
    for k, (p_a, p_b) in enumerate(piston_pairs):
        def _lerp(t: float) -> tuple[float, float, float]:
            return (p_a[0] + (p_b[0] - p_a[0]) * t, p_a[1] + (p_b[1] - p_a[1]) * t, p_a[2] + (p_b[2] - p_a[2]) * t)

        c_core = kit.make_cylinder_between(f"{prefix}_pist_core_{k}", _lerp(0.14), _lerp(0.86), 0.072, 0.072, segments=14, mat=mats["cyan_core"])
        c_deep = kit.make_cylinder_between(f"{prefix}_pist_glow_{k}", _lerp(0.18), _lerp(0.82), 0.102, 0.102, segments=16, mat=mats["cyan_deep"])
        s_hi = kit.make_cylinder_between(f"{prefix}_pist_upper_{k}", _lerp(0.0), _lerp(0.24), 0.136, 0.130, segments=16, mat=mats["gunmetal"])
        c_hi = kit.make_cylinder_between(f"{prefix}_pist_col1_{k}", _lerp(0.23), _lerp(0.30), 0.146, 0.146, segments=16, mat=mats["copper_accent"])
        c_mid = kit.make_cylinder_between(f"{prefix}_pist_colM_{k}", _lerp(0.47), _lerp(0.53), 0.122, 0.122, segments=16, mat=mats["steel_machined"])
        c_lo = kit.make_cylinder_between(f"{prefix}_pist_col2_{k}", _lerp(0.70), _lerp(0.77), 0.138, 0.138, segments=16, mat=mats["copper_accent"])
        s_lo = kit.make_cylinder_between(f"{prefix}_pist_lower_{k}", _lerp(0.76), _lerp(1.0), 0.128, 0.122, segments=16, mat=mats["gunmetal"])
        for part in (c_core, c_deep, s_hi, c_hi, c_mid, c_lo, s_lo):
            if part is not None:
                objs.append(part)


def _oriented_torus_ring(name, center, normal, major_r, minor_r, major_seg=20, minor_seg=8, mat=None):
    """Closed torus ring oriented perpendicular to an arbitrary 3D surface normal."""
    import bmesh
    from mathutils import Vector

    n = Vector(normal).normalized()
    ref = Vector((0.0, 0.0, 1.0)) if abs(n.z) < 0.9 else Vector((1.0, 0.0, 0.0))
    u = n.cross(ref).normalized()
    v = n.cross(u).normalized()
    c = Vector(center)
    bm = bmesh.new()
    ring_verts = []
    for i in range(major_seg):
        th = math.tau * i / major_seg
        radial = u * math.cos(th) + v * math.sin(th)
        rv = []
        for j in range(minor_seg):
            ph = math.tau * j / minor_seg
            pt = c + radial * (major_r + minor_r * math.cos(ph)) + n * (minor_r * math.sin(ph))
            rv.append(bm.verts.new((pt.x, pt.y, pt.z)))
        ring_verts.append(rv)
    for i in range(major_seg):
        a = ring_verts[i]
        b = ring_verts[(i + 1) % major_seg]
        for j in range(minor_seg):
            j2 = (j + 1) % minor_seg
            bm.faces.new((a[j], b[j], b[j2], a[j2]))
    obj = kit.create_mesh_object(name, bm, mat)
    obj["smooth_angle"] = 52.0
    return obj


def _cassette(objs, mats, name, x0, x1, y0, y1, floor, mat):
    """Two replaceable slabs above a recessed bed, with staggered inner edges."""
    def face(x, y, h=0.):
        return x, y, floor+.009+h
    dx = x1 - x0
    ch = min(.038, .16 * dx)
    s0 = min(.14, .30 * dx)
    s1 = min(.21, .46 * dx)
    bx = min(.069, .24 * dx)
    brad = min(.028, .105 * dx)
    mid = (y0+y1)/2
    for side in (-1, 1):
        edge = y0 if side < 0 else y1
        cut = edge-side*ch
        seam = mid+side*.006
        outline = [(x0,cut),(x0+ch,edge),(x1-ch,edge),(x1,cut),
                   (x1,seam+.035),(x1-s0,seam+.035),(x1-s1,seam),(x0,seam)]
        objs.append(kit.armor_panel(name, face, outline, mats[mat], depth=.016, bevel=.004))
        for x in (x0+bx,x1-bx):
            objs.extend(kit.socket_bolt(name+"_stud",face(x,edge-side*.068),
                        (0,0,1),mats["steel_machined"],mats["gunmetal"],radius=brad))


def build_behemoth(tex_size: int = 1024, run_compile: bool = True, *, out=None, textures=None, **options) -> dict:
    kit.reset_scene()
    output, tiles = out or OUT_ROOT, textures or TEX_DIR

    reg_cache = output / "baked" / "_reg_cache"
    albedo_track = tiles / "track_tread_albedo.jpg"

    shell = Finish(grain=.19, scratches=True, rolled=.07, oxide=.18, seed=619)
    mats = {
        # Heavy weathered battle-steel primary hull/turret armor (distinct warm gunmetal-steel vs Nimbus titanium!)
        "armor_primary": kit.make_pbr_material(
            "armor_primary",
            finish=shell,
            reg_cache_dir=reg_cache,
            base_srgb=(0.302, 0.312, 0.326),
            metallic=0.44,
            roughness=0.52,
            tex_scale=0.34,
            albedo_contrast=0.72,
            texture_blend=0.76,
            edge_wear=0.075,
            edge_srgb=(0.68, 0.70, 0.72),
            cavity_darken=0.42,
            grime_srgb=(0.24, 0.16, 0.10),
            bump_strength=0.45,
            bump_distance=0.009,
        ),
        # Lighter brushed rolled-steel overlay appliqué plates & hatches
        "armor_light": kit.make_pbr_material(
            "armor_light",
            finish=shell,
            reg_cache_dir=reg_cache,
            base_srgb=(0.47, 0.48, 0.49),
            metallic=0.56,
            roughness=0.42,
            tex_scale=0.38,
            albedo_contrast=0.68,
            texture_blend=0.72,
            edge_wear=0.095,
            edge_srgb=(0.76, 0.78, 0.80),
            cavity_darken=0.36,
            grime_srgb=(0.26, 0.19, 0.13),
            bump_strength=0.54,
            bump_distance=0.013,
        ),
        # Dark forged armor slate for ERA blocks, mantlet, rear bustle & recessed trim
        "armor_dark": kit.make_pbr_material(
            "armor_dark",
            finish=shell,
            reg_cache_dir=reg_cache,
            base_srgb=(0.177, 0.174, 0.168),
            metallic=0.58,
            roughness=0.48,
            tex_scale=0.42,
            albedo_contrast=0.65,
            texture_blend=0.70,
            edge_wear=0.044,
            edge_srgb=(0.56, 0.59, 0.62),
            cavity_darken=0.38,
            grime_srgb=(0.20, 0.14, 0.09),
            bump_strength=0.52,
            bump_distance=0.012,
        ),
        "subframe_dark": kit.make_pbr_material(
            "subframe_dark",
            reg_cache_dir=reg_cache,
            base_srgb=(0.107, 0.099, 0.094),
            metallic=0.34,
            roughness=0.64,
            tex_scale=0.55,
            albedo_contrast=0.50,
            texture_blend=0.32,
            edge_wear=0.018,
            cavity_darken=0.30,
            grime_srgb=(0.18, 0.12, 0.08),
            bump_strength=0.36,
        ),
        "gunmetal": kit.make_pbr_material(
            "gunmetal",
            finish=Finish(lathe_pitch_m=.075),
            reg_cache_dir=reg_cache,
            base_srgb=(0.38, 0.37, 0.355),
            metallic=0.81,
            roughness=0.30,
            tex_scale=0.50,
            albedo_contrast=0.58,
            texture_blend=0.64,
            edge_wear=0.055,
            edge_srgb=(0.70, 0.73, 0.77),
            cavity_darken=0.32,
            bump_strength=0.42,
        ),
        "steel_machined": kit.make_pbr_material(
            "steel_machined",
            reg_cache_dir=reg_cache,
            base_srgb=(0.56, 0.58, 0.61),
            metallic=0.92,
            roughness=0.24,
            tex_scale=0.58,
            albedo_contrast=0.48,
            texture_blend=0.56,
            edge_wear=0.10,
            cavity_darken=0.24,
            bump_strength=0.30,
        ),
        "copper_accent": kit.make_pbr_material(
            "copper_accent",
            reg_cache_dir=reg_cache,
            base_srgb=(0.64, 0.43, 0.25),
            metallic=0.90,
            roughness=0.30,
            tex_scale=0.62,
            albedo_contrast=0.42,
            texture_blend=0.46,
            edge_wear=0.10,
            edge_srgb=(0.82, 0.64, 0.46),
            cavity_darken=0.26,
            bump_strength=0.26,
        ),
        "track_rubber": kit.make_pbr_material(
            "track_rubber",
            albedo_path=albedo_track,
            reg_cache_dir=reg_cache,
            base_srgb=(0.10, 0.105, 0.11),
            metallic=0.02,
            roughness=0.88,
            tex_scale=1.15,
            albedo_contrast=0.65,
            texture_blend=0.72,
            edge_wear=0.012,
            cavity_darken=0.38,
            grime_srgb=(0.22, 0.16, 0.11),
            bump_strength=0.58,
            bump_distance=0.016,
        ),
        "cyan_deep": kit.make_pbr_material(
            "cyan_deep",
            emissive_srgb=(0.0, 0.44, 1.0),
            emissive_strength=0.86,
        ),
        "cyan_core": kit.make_pbr_material(
            "cyan_core",
            emissive_srgb=(0.04, 0.80, 1.0),
            emissive_strength=1.0,
        ),
        "shield_pane": kit.make_pbr_material(
            "shield_pane",
            emissive_srgb=(0.0, 0.30, 0.90),
            emissive_strength=0.50,
        ),
    }
    mats["armor_team"] = kit.aaa_materials.team_paint(mats["armor_primary"], "armor_team", undercoat=.71)

    objs: list = []

    # =========================================================================
    # 1. QUAD ARTICULATED MAG-LEV DRIVE PODS + SUSPENSION (Z <= 1.32 < Z_SPLIT)
    # =========================================================================
    for name, px, py, is_f in (
        ("hull_pod_fl", 2.16, 2.34, True),
        ("hull_pod_fr", 2.16, -2.34, True),
        ("hull_pod_rl", -2.20, 2.34, False),
        ("hull_pod_rr", -2.20, -2.34, False),
    ):
        build_track_pod(name, px, py, is_f, mats, objs)

    # =========================================================================
    # 2. MAIN INTERLOCKING METAMATERIAL HULL CARAPACE (STRICTLY Z <= 1.835)
    # =========================================================================
    # Dark structural lower belly & main hull tub (with Boolean-carved flank Drone Launch Bays!)
    hull_tub_rings = [
        _stealth_ring_z(0.50, -0.25, 2.75, 3.10, 1.16, 0.36, 0.54),
        _stealth_ring_z(0.88, -0.15, 3.45, 3.48, 1.56, 0.34, 0.58),
        _stealth_ring_z(1.42, -0.20, 2.95, 3.38, 1.62, 0.38, 0.56),
        _stealth_ring_z(1.76, -0.30, 2.10, 2.95, 1.34, 0.42, 0.54),
    ]
    hull_tub = kit.make_loft("hull_main_tub", hull_tub_rings, mat=mats["subframe_dark"], bevel=0.024)

    # Carve deep Nanite Repair Drone Launch Bays into BOTH hull flanks (between front & rear trunnions!)
    for sy in (-1.0, 1.0):
        y_out = sy * 1.72
        y_in = sy * 1.16
        bay_cut = kit.make_box(
            f"hull_drone_bay_cut_{int(sy+1)}",
            (-0.62, min(y_out, y_in), 0.78),
            (0.46, max(y_out, y_in), 1.38),
            mat=mats["subframe_dark"],
            bevel=0.015,
        )
        kit.boolean_cut(hull_tub, bay_cut, delete_cutter=True)
    objs.append(hull_tub)

    # Outer interlocking beveled carapace plates layered over `hull_main_tub` (creates real physical panel seams!)
    carapace_upper_rings = [
        _stealth_ring_z(1.40, -0.22, 2.86, 2.75, 1.65, 0.38, 0.58),
        _stealth_ring_z(1.66, -0.26, 2.26, 2.62, 1.48, 0.42, 0.56),
        _stealth_ring_z(1.82, -0.28, 1.78, 2.35, 1.30, 0.45, 0.54),
    ]
    hull_deck = kit.make_loft("hull_upper_deck", carapace_upper_rings, mat=mats["armor_primary"], bevel=0.026)

    # Carve recessed driver/sensor optic alcove into forward glacis brow
    visor_cut = kit.make_box("hull_visor_cut", (1.65, -0.36, 1.44), (2.45, 0.36, 1.64), mat=mats["subframe_dark"], bevel=0.014)
    kit.boolean_cut(hull_deck, visor_cut, delete_cutter=True)
    objs.append(hull_deck)

    # Layered interlocking glacis nose armor (replaces oversized simple wedge with multi-plate armored VLD!)
    # Lower dark structural nose spine
    objs.append(
        kit.make_prism_y(
            "hull_glacis_spine_base",
            [(1.52, 1.44), (2.56, 1.18), (3.34, 0.86), (3.20, 0.68), (1.52, 1.22)],
            -0.52,
            0.52,
            end_inset=0.06,
            mat=mats["armor_dark"],
            bevel=0.022,
        )
    )
    # Upper stepped appliqué glacis plate + proud team chevron + bolted locks on visible outer glacis!
    objs.append(
        kit.make_prism_y(
            "hull_glacis_upper_applique",
            [(2.52, 1.46), (2.94, 1.24), (2.88, 1.18), (2.46, 1.40)],
            -0.42,
            0.42,
            end_inset=0.07,
            mat=mats["armor_light"],
            bevel=0.014,
        )
    )
    objs.append(
        kit.make_prism_y(
            "hull_glacis_lower_applique",
            [(2.98, 1.20), (3.27, 0.93), (3.21, 0.87), (2.92, 1.14)],
            -0.36,
            0.36,
            end_inset=0.08,
            mat=mats["armor_primary"],
            bevel=0.014,
        )
    )
    # Central forward glacis tactical team chevron panel proud of outer slope + heavy corner socket bolts
    objs.append(
        kit.make_prism_y(
            "hull_team_glacis_plate",
            [(2.66, 1.42), (3.11, 1.09), (3.05, 1.03), (2.60, 1.36)],
            -0.25,
            0.25,
            end_inset=0.06,
            mat=mats["armor_team"],
            bevel=0.010,
        )
    )
    for gx, gz in ((2.58, 1.425), (2.88, 1.265)):
        for sy_b in (-1.0, 1.0):
            objs.extend(
                kit.socket_bolt(
                    "hull_glacis_bolt",
                    (gx, sy_b * 0.33, gz),
                    (0.58, 0.0, 0.81),
                    mats["steel_machined"],
                    mats["gunmetal"],
                    radius=0.022,
                )
            )
    for sy_t in (-1.0, 1.0):
        objs.append(
            kit.make_box(
                f"hull_tow_shackle_{int(sy_t+1)}",
                (3.04, sy_t * 0.44 - 0.08, 0.72),
                (3.38, sy_t * 0.44 + 0.08, 0.86),
                mat=mats["gunmetal"],
                bevel=0.014,
            )
        )
    # Armored driver optic hood & recessed glowing visor slit emerging clearly forward of hull brow
    objs.append(
        kit.make_box("hull_visor_hood", (1.46, -0.44, 1.57), (2.12, 0.44, 1.67), mat=mats["armor_dark"], bevel=0.015)
    )
    objs.append(
        kit.make_box("hull_visor_recess", (2.10, -0.35, 1.48), (2.55, 0.35, 1.60), mat=mats["subframe_dark"], bevel=0.008)
    )
    objs.append(
        kit.make_box("hull_visor_glow", (2.34, -0.31, 1.50), (2.57, 0.31, 1.57), mat=mats["cyan_core"], bevel=0.005)
    )

    _cassette(objs, mats, "hull_visor_cap", 1.49, 1.93, -.406, .406, 1.67, "armor_primary")
    for sy in (-1.0, 1.0):
        # Stepped dual-plate forward cheek armor (outer ERA block + upper brow) instead of single flat slab
        p_cheek = kit.make_oriented_box(
            f"hull_glacis_cheek_{int(sy+1)}",
            (1.12, sy * 1.06, 1.40),
            (2.90, sy * 0.74, 0.94),
            width=0.72,
            height=0.22,
            mat=mats["armor_primary"],
            bevel=0.020,
            up_hint=(0.24, sy * 0.22, 0.94),
        )
        if p_cheek:
            objs.append(p_cheek)
        p_era = kit.make_oriented_box(
            f"hull_glacis_era_{int(sy+1)}",
            (1.36, sy * 1.02, 1.38),
            (2.34, sy * 0.86, 1.12),
            width=0.46,
            height=0.14,
            mat=mats["armor_dark"],
            bevel=0.014,
            up_hint=(0.24, sy * 0.22, 0.94),
        )
        if p_era:
            objs.append(p_era)
        # Recessed glowing cyan quantum seam tucked into cheek gap
        p_seam = kit.make_oriented_box(
            f"hull_glacis_glow_{int(sy+1)}",
            (1.42, sy * 0.63, 1.37),
            (2.58, sy * 0.53, 1.08),
            width=0.050,
            height=0.060,
            mat=mats["cyan_core"],
            bevel=0.005,
        )
        if p_seam:
            objs.append(p_seam)

        # Compact, sharper armored ram claws under nose (tightened vs overlong V3 fangs!)
        fang_spine = kit.make_prism_y(
            f"hull_ram_fang_{int(sy+1)}",
            [
                (2.60, 0.84),
                (3.28, 0.62),
                (3.64, 0.36),
                (3.32, 0.34),
                (2.52, 0.62),
            ],
            min(sy * 0.54, sy * 0.78),
            max(sy * 0.54, sy * 0.78),
            end_inset=0.18,
            mat=mats["armor_dark"],
            bevel=0.016,
        )
        objs.append(fang_spine)
        fang_edge = kit.make_prism_y(
            f"hull_ram_plasma_{int(sy+1)}",
            [
                (3.08, 0.48),
                (3.68, 0.33),
                (3.30, 0.29),
                (2.90, 0.42),
            ],
            min(sy * 0.60, sy * 0.72),
            max(sy * 0.60, sy * 0.72),
            end_inset=0.20,
            mat=mats["cyan_core"],
            bevel=0.006,
        )
        objs.append(fang_edge)

        # Nanite Repair Drone Launch Bay interior details (portal frame, glowing back wall, gantry & docked mini-drone!)
        y_portal = sy * 1.56
        # Top & bottom portal armor lips
        objs.append(
            kit.make_box(
                f"hull_bay_lintel_{int(sy+1)}",
                (-0.70, min(sy * 1.38, sy * 1.64), 1.35),
                (0.54, max(sy * 1.38, sy * 1.64), 1.46),
                mat=mats["armor_light"],
                bevel=0.016,
            )
        )
        objs.append(
            kit.make_box(
                f"hull_bay_sill_{int(sy+1)}",
                (-0.68, min(sy * 1.34, sy * 1.60), 0.70),
                (0.52, max(sy * 1.34, sy * 1.60), 0.80),
                mat=mats["gunmetal"],
                bevel=0.014,
            )
        )
        # Deep recessed cyan hangar backplane + ceiling strip
        objs.append(
            kit.make_box(
                f"hull_bay_backglow_{int(sy+1)}",
                (-0.52, min(sy * 1.18, sy * 1.25), 0.84),
                (0.36, max(sy * 1.18, sy * 1.25), 1.32),
                mat=mats["cyan_deep"],
                bevel=0.006,
            )
        )
        objs.append(
            kit.make_box(
                f"hull_bay_corestrip_{int(sy+1)}",
                (-0.44, min(sy * 1.23, sy * 1.29), 1.04),
                (0.28, max(sy * 1.23, sy * 1.29), 1.14),
                mat=mats["cyan_core"],
                bevel=0.004,
            )
        )
        # Miniature docked Nanite Repair Drone hovering at bay mouth
        objs.append(
            kit.make_box(
                f"hull_nanite_drone_body_{int(sy+1)}",
                (-0.18, min(sy * 1.36, sy * 1.54), 1.00),
                (0.06, max(sy * 1.36, sy * 1.54), 1.14),
                mat=mats["steel_machined"],
                bevel=0.015,
            )
        )
        objs.append(
            kit.make_box(
                f"hull_nanite_drone_eye_{int(sy+1)}",
                (-0.12, min(sy * 1.52, sy * 1.58), 1.04),
                (0.00, max(sy * 1.52, sy * 1.58), 1.10),
                mat=mats["cyan_core"],
                bevel=0.004,
            )
        )

    # Rear stepped reactor carapace (`INTERLOCKING METAMATERIAL ARMOR CARAPACE`, strictly Z <= 1.81!)
    rear_block_rings = [
        _rect_ring_x(-3.78, 0.0, 1.14, 0.84, 1.56, 0.22, 0.16),
        _rect_ring_x(-3.25, 0.0, 1.34, 0.80, 1.76, 0.24, 0.18),
        _rect_ring_x(-2.25, 0.0, 1.40, 0.80, 1.80, 0.24, 0.18),
    ]
    objs.append(kit.make_loft("hull_rear_reactor_carapace", rear_block_rings, mat=mats["armor_primary"], bevel=0.026))
    # Dorsal radiator louver deck on rear reactor
    for i_l in range(4):
        lx = -3.35 + i_l * 0.24
        objs.append(
            kit.make_box(f"hull_rear_louver_{i_l}", (lx - 0.07, -0.82, 1.74), (lx + 0.07, 0.82, 1.82), mat=mats["subframe_dark"], bevel=0.010)
        )
    # Twin Boolean-hollowed Quantum Fusion Thruster nozzles at rear (`x = -3.95..-3.50`) with blazing open fusion cores!
    for sy in (-1.0, 1.0):
        ty = sy * 0.62
        shroud = kit.make_lathe(
            f"hull_thruster_shroud_{int(sy+1)}",
            [(-3.92, 0.28), (-3.84, 0.32), (-3.48, 0.36)],
            axis_origin=(0.0, ty, 1.18),
            axis="X",
            segments=8,
            mat=mats["gunmetal"],
            bevel=0.012,
        )
        shroud_cut = kit.make_lathe(
            f"hull_thruster_cut_{int(sy+1)}",
            [(-3.98, 0.225), (-3.76, 0.205)],
            axis_origin=(0.0, ty, 1.18),
            axis="X",
            segments=16,
            mat=mats["subframe_dark"],
        )
        kit.boolean_cut(shroud, shroud_cut, delete_cutter=True)
        objs.append(shroud)
        objs.append(
            kit.make_lathe(
                f"hull_thruster_chamber_{int(sy+1)}",
                [(-3.91, 0.215), (-3.75, 0.20)],
                axis_origin=(0.0, ty, 1.18),
                axis="X",
                segments=16,
                mat=mats["cyan_deep"],
            )
        )
        objs.append(
            kit.make_lathe(
                f"hull_thruster_core_{int(sy+1)}",
                [(-3.935, 0.135), (-3.78, 0.15)],
                axis_origin=(0.0, ty, 1.18),
                axis="X",
                segments=16,
                mat=mats["cyan_core"],
            )
        )

    # =========================================================================
    # 2B. INTERNAL STRUCTURAL BULKHEADS, SPARS & REACTOR PIPES (VISIBLE ON BLAST!)
    # =========================================================================
    # Strictly inside hull volume (Z = 0.62..1.66 < Z_SPLIT) so combat breaches expose real internal framing!
    for b_idx, bx in enumerate((-1.95, -0.65, 0.75)):
        objs.append(
            kit.make_box(
                f"hull_internal_bulkhead_{b_idx}",
                (bx - 0.08, -0.96, 0.64),
                (bx + 0.08, 0.96, 1.54),
                mat=mats["subframe_dark"],
                bevel=0.010,
            )
        )
    for sy_sp in (-1.0, 1.0):
        # Longitudinal heavy I-beam hull spine spars
        objs.append(
            kit.make_box(
                f"hull_internal_spar_{int(sy_sp+1)}",
                (-2.40, sy_sp * 0.56 - 0.09, 0.72),
                (1.65, sy_sp * 0.56 + 0.09, 1.46),
                mat=mats["gunmetal"],
                bevel=0.010,
            )
        )
        # Copper reactor coolant manifold pipes running from core to rear thrusters
        p_pipe = kit.make_cylinder_between(
            f"hull_internal_pipe_{int(sy_sp+1)}",
            (-2.85, sy_sp * 0.34, 1.12),
            (0.45, sy_sp * 0.34, 1.12),
            0.09,
            0.09,
            segments=10,
            mat=mats["copper_accent"],
        )
        if p_pipe:
            objs.append(p_pipe)
    # Armored central reactor core drum inside mid-hull
    objs.append(
        kit.make_lathe(
            "hull_internal_reactor_drum",
            [(0.74, 0.44), (1.44, 0.44)],
            axis_origin=(-0.35, 0.0, 0.0),
            axis="Z",
            segments=16,
            mat=mats["steel_machined"],
        )
    )

    # Heavy Armored Hull Turret-Well Collar + Flange Bolts (Z = 1.72..1.835, visually seats turret solidly!)
    objs.append(
        kit.make_lathe(
            "hull_turret_well_collar",
            [(1.70, 1.54), (1.76, 1.50), (1.835, 1.42)],
            axis_origin=(-0.28, 0.0, 0.0),
            axis="Z",
            segments=28,
            mat=mats["gunmetal"],
        )
    )
    for b_i in range(12):
        bang = 2.0 * math.pi * b_i / 12.0
        bx = -0.28 + 1.46 * math.cos(bang)
        by = 1.46 * math.sin(bang)
        objs.append(
            kit.make_lathe(
                f"hull_ring_bolt_{b_i}",
                [(1.75, 0.055), (1.825, 0.045)],
                axis_origin=(bx, by, 0.0),
                axis="Z",
                segments=6,
                mat=mats["steel_machined"],
            )
        )

    # =========================================================================
    # 3. ROTATING MULTI-FACETED STEALTH TURRET (STRICTLY Z >= Z_SPLIT + 0.005)
    # =========================================================================
    # Solid Armored Geared Turret Bearing Skirt (`Z = 1.845..2.02`, directly seated onto hull collar!)
    objs.append(
        kit.make_lathe(
            "turret_bearing_ring",
            [
                (Z_SPLIT + 0.005, 1.38),
                (Z_SPLIT + 0.06, 1.42),
                (Z_SPLIT + 0.11, 1.35),
                (Z_SPLIT + 0.18, 1.46),
            ],
            axis_origin=(-0.28, 0.0, 0.0),
            axis="Z",
            segments=28,
            mat=mats["gunmetal"],
        )
    )
    objs[-1]["lathe"] = True  # ring is concentric with the joined turret origin
    # Copper hydraulic ring conduit tucked in turret bearing race
    objs.append(
        kit.make_torus_ring(
            "turret_bearing_race_trim",
            (-0.28, 0.0, Z_SPLIT + 0.085),
            1.37,
            0.025,
            axis="Z",
            major_seg=28,
            minor_seg=6,
            mat=mats["copper_accent"],
        )
    )

    # Inner dark structural turret core (`Z = 1.94..2.76`, inset 14cm inside outer shell so zero coplanar cheek bleed!)
    t_core_rings = [
        _stealth_ring_z(1.94, -0.32, 1.34, 1.98, 1.24, 0.36, 0.52),
        _stealth_ring_z(2.24, -0.34, 1.70, 2.48, 1.52, 0.34, 0.52),
        _stealth_ring_z(2.60, -0.40, 1.20, 2.18, 1.14, 0.38, 0.50),
        _stealth_ring_z(2.78, -0.46, 0.80, 1.72, 0.84, 0.44, 0.48),
    ]
    objs.append(kit.make_loft("turret_inner_core", t_core_rings, mat=mats["subframe_dark"], bevel=0.018))

    # Main outer stealth turret carapace with Boolean-recessed diagonal quantum channels & flush VLS bays!
    t_outer_rings = [
        _stealth_ring_z(1.98, -0.32, 1.54, 2.22, 1.44, 0.36, 0.52),
        _stealth_ring_z(2.28, -0.34, 1.94, 2.76, 1.74, 0.34, 0.52),
        _stealth_ring_z(2.72, -0.40, 1.42, 2.44, 1.36, 0.38, 0.50),
        _stealth_ring_z(2.92, -0.46, 0.98, 1.94, 1.00, 0.44, 0.48),
    ]
    turret_shell = kit.make_loft("turret_carapace_main", t_outer_rings, mat=mats["armor_primary"], bevel=0.026)

    # Boolean-carve flush 3-cell VLS missile silo wells into BOTH forward upper turret cheeks!
    for sy in (-1.0, 1.0):
        vls_cut = kit.make_oriented_box(
            f"turret_vls_cut_{int(sy+1)}",
            (0.66, sy * 0.78, 2.58),
            (-0.08, sy * 0.92, 2.76),
            width=0.34,
            height=0.26,
            mat=mats["subframe_dark"],
            bevel=0.014,
        )
        if vls_cut:
            kit.boolean_cut(turret_shell, vls_cut, delete_cutter=True)

        # Boolean-carve recessed diagonal quantum energy channels on turret cheeks (ZERO protruding tubes!)
        seam_cut = kit.make_oriented_box(
            f"turret_cheek_groove_cut_{int(sy+1)}",
            (1.18, sy * 0.88, 2.18),
            (0.18, sy * 1.46, 2.46),
            width=0.14,
            height=0.06,
            mat=mats["subframe_dark"],
            bevel=0.008,
        )
        if seam_cut:
            kit.boolean_cut(turret_shell, seam_cut, delete_cutter=True)
    objs.append(turret_shell)

    # Populate recessed VLS silos, recessed cheek glow filaments, dorsal crown plates, and outboard cheek pods
    objs.append(
        kit.make_prism_z(
            "turret_crown_deck",
            [
                (0.55, -0.56),
                (0.55, 0.56),
                (-0.25, 0.88),
                (-1.75, 0.76),
                (-2.25, 0.42),
                (-2.25, -0.42),
                (-1.75, -0.76),
                (-0.25, -0.88),
            ],
            2.88,
            2.96,
            top_inset=0.06,
            mat=mats["armor_light"],
            bevel=0.018,
        )
    )

    for sy in (-1.0, 1.0):
        # Recessed cyan quantum filament inside the carved cheek groove
        g_fil = kit.make_oriented_box(
            f"turret_cheek_glow_{int(sy+1)}",
            (1.12, sy * 0.84, 2.20),
            (0.22, sy * 1.40, 2.45),
            width=0.05,
            height=0.032,
            mat=mats["cyan_core"],
            bevel=0.004,
        )
        if g_fil:
            objs.append(g_fil)

        # Armored VLS launch-bay coaming framing the cheek well + 3 surface-normal-aligned missile cells!
        vls_n_raw = (0.22, sy * 0.28, 0.934)
        vls_nl = math.sqrt(sum(c * c for c in vls_n_raw))
        vls_n = tuple(c / vls_nl for c in vls_n_raw)
        mis_n_raw = (0.12, 0.0, 0.993)
        mis_nl = math.sqrt(sum(c * c for c in mis_n_raw))
        mis_n = tuple(c / mis_nl for c in mis_n_raw)
        vls_coaming = kit.make_oriented_box(
            f"turret_vls_coaming_{int(sy+1)}",
            (0.65, sy * 0.78, 2.59),
            (-0.08, sy * 0.91, 2.765),
            width=0.34,
            height=0.064,
            mat=mats["armor_dark"],
            bevel=0.012,
            up_hint=vls_n,
        )
        if vls_coaming:
            objs.append(vls_coaming)

        for m in range(3):
            t_m = m / 2.0
            mx = 0.52 * (1.0 - t_m) + 0.04 * t_m
            my = sy * (0.80 * (1.0 - t_m) + 0.89 * t_m)
            mz = 2.62 * (1.0 - t_m) + 2.75 * t_m
            c_lo = tuple(p - 0.035 * d for p, d in zip((mx, my, mz), vls_n))
            c_hi = tuple(p + 0.038 * d for p, d in zip((mx, my, mz), vls_n))
            collar = kit.make_cylinder_between(
                f"turret_vls_collar_{int(sy+1)}_{m}",
                c_lo,
                c_hi,
                0.098,
                0.094,
                segments=18,
                mat=mats["gunmetal"],
            )
            if collar:
                objs.append(collar)
            ring_c = tuple(p + 0.042 * d for p, d in zip((mx, my, mz), vls_n))
            objs.append(
                _oriented_torus_ring(
                    f"turret_vls_glow_{int(sy+1)}_{m}",
                    ring_c,
                    vls_n,
                    0.072,
                    0.018,
                    major_seg=20,
                    minor_seg=8,
                    mat=mats["cyan_core"],
                )
            )
            m_base = tuple(p + 0.015 * d for p, d in zip((mx, my, mz), mis_n))
            m_mid = tuple(p + 0.125 * d for p, d in zip((mx, my, mz), mis_n))
            m_tip = tuple(p + 0.225 * d for p, d in zip((mx, my, mz), mis_n))
            for suf, p0_m, p1_m, r0_m, r1_m in (
                ("body", m_base, m_mid, 0.042, 0.030),
                ("tip", m_mid, m_tip, 0.030, 0.004),
            ):
                part_m = kit.make_cylinder_between(
                    f"turret_vls_missile_{suf}_{int(sy+1)}_{m}",
                    p0_m,
                    p1_m,
                    r0_m,
                    r1_m,
                    segments=14,
                    mat=mats["steel_machined"],
                )
                if part_m:
                    objs.append(part_m)

        # Outboard Cheek Sensor / ERA Armor Module + Faction Tactical Identification Plate!
        objs.append(
            kit.make_prism_y(
                f"turret_era_module_{int(sy+1)}",
                [
                    (-1.46, 2.22),
                    (-0.42, 2.18),
                    (-0.34, 2.48),
                    (-1.36, 2.54),
                ],
                min(sy * 1.44, sy * 1.78),
                max(sy * 1.44, sy * 1.78),
                end_inset=0.16,
                mat=mats["armor_dark"],
                bevel=0.018,
            )
        )
        # Raised faction team-color armor stripe on turret side cheek (clear friend-or-foe read in duels!)
        objs.append(
            kit.make_prism_y(
                f"turret_team_cheek_band_{int(sy+1)}",
                [
                    (-1.32, 2.28),
                    (-0.56, 2.25),
                    (-0.50, 2.43),
                    (-1.26, 2.47),
                ],
                min(sy * 1.74, sy * 1.82),
                max(sy * 1.74, sy * 1.82),
                end_inset=0.08,
                mat=mats["armor_team"],
                bevel=0.010,
            )
        )
        # Raised bolted turret side appliqué armor plates & stiffening ribs
        objs.append(
            kit.make_prism_y(
                f"turret_side_applique_{int(sy+1)}",
                [
                    (-2.15, 2.26),
                    (-1.52, 2.24),
                    (-1.46, 2.58),
                    (-2.05, 2.62),
                ],
                min(sy * 1.18, sy * 1.56),
                max(sy * 1.18, sy * 1.56),
                end_inset=0.12,
                mat=mats["armor_light"],
                bevel=0.016,
            )
        )
        objs.append(
            kit.make_box(
                f"turret_era_pip_{int(sy+1)}",
                (-0.47, min(sy * 1.75, sy * 1.82), 2.32),
                (-0.37, max(sy * 1.75, sy * 1.82), 2.39),
                mat=mats["cyan_deep"],
                bevel=0.004,
            )
        )

    # Offset to clear the commander's cupola and the shield collar.
    _cassette(objs, mats, "turret_crown", -1.636, -1.014, .014, .651, 2.96, "armor_primary")

    # Rear Turret Bustle Rack + Team Bustle Band + Twin Whip Antennas
    objs.append(
        kit.make_prism_z(
            "turret_rear_bustle",
            [(-1.95, -0.84), (-1.95, 0.84), (-2.96, 0.62), (-2.96, -0.62)],
            2.26,
            2.80,
            top_inset=0.10,
            mat=mats["armor_dark"],
            bevel=0.022,
        )
    )
    objs.append(
        kit.make_box(
            "turret_team_bustle_stripe",
            (-2.98, -0.52, 2.46),
            (-2.82, 0.52, 2.66),
            mat=mats["armor_team"],
            bevel=0.010,
        )
    )
    # Seat rear bustle lid entirely on the open aft shelf behind turret_carapace_main (x_aft = -2.644 at z=2.81).
    _cassette(objs, mats, "turret_bustle_lid", -2.880, -2.668, -.45, .45, 2.80, "armor_dark")
    for sy in (-1.0, 1.0):
        ax, ay = -2.35, sy * 0.66
        objs.append(
            kit.make_lathe(
                f"turret_ant_base_{int(sy+1)}",
                [(2.78, 0.085), (2.94, 0.055)],
                axis_origin=(ax, ay, 0.0),
                axis="Z",
                segments=12,
                mat=mats["gunmetal"],
            )
        )
        ant = kit.make_cylinder_between(
            f"turret_mast_whip_{int(sy+1)}",
            (ax, ay, 2.92),
            (ax - 0.10, ay, 3.88),
            0.024,
            0.009,
            segments=8,
            mat=mats["steel_machined"],
        )
        if ant:
            objs.append(ant)

    # =========================================================================
    # 4. COMMANDER CUPOLA (6 VISION BLOCKS) + GOLDBERG HEX QUANTUM SHIELD DOME
    # =========================================================================
    # Low-profile 12-faceted Commander Cupola (facet normals at 15° + 30°*k align 100% with all 6 periscopes!)
    cup_c = (-1.22, -0.48, 2.94)
    cupola_base = kit.make_lathe(
        "turret_cupola_base",
        [(cup_c[2], 0.38), (cup_c[2] + 0.16, 0.34), (cup_c[2] + 0.22, 0.26)],
        axis_origin=(cup_c[0], cup_c[1], 0.0),
        axis="Z",
        segments=12,
        mat=mats["armor_dark"],
        bevel=0.012,
    )
    cupola_base["smooth_angle"] = 20.0
    objs.append(cupola_base)
    # 6 individual discrete glowing cyan armored vision periscopes centered dead-on alternate flat facets
    for vp in range(6):
        vang = math.radians(vp * 60.0 + 15.0)
        vx0 = cup_c[0] + 0.334 * math.cos(vang)
        vy0 = cup_c[1] + 0.334 * math.sin(vang)
        tan_x = -math.sin(vang) * 0.056
        tan_y = math.cos(vang) * 0.056
        v_blk = kit.make_oriented_box(
            f"turret_cupola_optic_{vp}",
            (vx0 - tan_x, vy0 - tan_y, cup_c[2] + 0.10),
            (vx0 + tan_x, vy0 + tan_y, cup_c[2] + 0.10),
            width=0.048,
            height=0.048,
            mat=mats["cyan_core"],
            bevel=0.004,
        )
        if v_blk:
            objs.append(v_blk)

    # Active Quantum Shield Generator Dome on central turret crown!
    dome_c = (-0.34, 0.06, 2.94)
    objs.append(
        kit.make_lathe(
            "turret_shield_collar",
            [(dome_c[2] - 0.02, 0.64), (dome_c[2] + 0.08, 0.61), (dome_c[2] + 0.12, 0.56)],
            axis_origin=(dome_c[0], dome_c[1], 0.0),
            axis="Z",
            segments=24,
            mat=mats["gunmetal"],
            bevel=0.012,
        )
    )
    objs.append(
        kit.make_torus_ring(
            "turret_shield_base_glow",
            (dome_c[0], dome_c[1], dome_c[2] + 0.10),
            0.55,
            0.022,
            axis="Z",
            major_seg=28,
            minor_seg=8,
            mat=mats["cyan_core"],
        )
    )
    objs.append(
        kit.make_geodesic_shield_dome(
            "turret_shield_geodesic",
            (dome_c[0], dome_c[1], dome_c[2] + 0.10),
            0.53,
            0.53,
            0.44,
            mat_lattice=mats["cyan_core"],
            mat_pane=mats["shield_pane"],
            subdivisions=2,
            rib_thickness=0.017,
            pane_recess=-0.014,
        )
    )

    # =========================================================================
    # 5. SINGLE 500mm QUANTUM PARTICLE RAILGUN (`Z_CENTER = 2.40`)
    # =========================================================================
    bz = 2.40
    # Sculpted sloped stealth mantlet shroud (multi-ring tapered stealth fairing, NEVER a raw box!)
    mantlet_rings = [
        _rect_ring_x(0.88, 0.0, 0.62, bz - 0.36, bz + 0.40, 0.18, 0.16),
        _rect_ring_x(1.36, 0.0, 0.54, bz - 0.32, bz + 0.36, 0.16, 0.15),
        _rect_ring_x(1.88, 0.0, 0.40, bz - 0.27, bz + 0.29, 0.14, 0.13),
        _rect_ring_x(2.14, 0.0, 0.33, bz - 0.23, bz + 0.24, 0.12, 0.11),
    ]
    objs.append(kit.make_loft("railgun_stealth_mantlet", mantlet_rings, mat=mats["armor_dark"], bevel=0.024))
    # Coaxial targeter lens recessed into right mantlet cheek
    objs.append(
        kit.make_box("railgun_coax_bezel", (1.68, -0.44, bz + 0.04), (1.94, -0.30, bz + 0.16), mat=mats["gunmetal"], bevel=0.010)
    )
    objs.append(
        kit.make_box("railgun_coax_optic", (1.84, -0.42, bz + 0.07), (1.96, -0.33, bz + 0.13), mat=mats["cyan_core"], bevel=0.004)
    )

    # Heavy breech recoil cylinder (`x = 1.95..3.68`)
    objs.append(
        kit.make_lathe(
            "railgun_breech_core",
            [(1.95, 0.23), (3.68, 0.21)],
            axis_origin=(0.0, 0.0, bz),
            axis="X",
            segments=20,
            mat=mats["gunmetal"],
        )
    )

    # 6 Machined Electromagnetic Accelerator Collars + Recessed Glowing Plasma Rings (`x = 2.28..3.58`)
    for i in range(6):
        rx = 2.30 + i * 0.25
        r_outer = 0.33 - i * 0.007
        # Heavy octagonal machined gunmetal stator collar
        objs.append(
            kit.make_lathe(
                f"railgun_stator_collar_{i}",
                [(rx - 0.075, r_outer * 0.86), (rx - 0.055, r_outer), (rx + 0.055, r_outer), (rx + 0.075, r_outer * 0.86)],
                axis_origin=(0.0, 0.0, bz),
                axis="X",
                segments=12,
                mat=mats["gunmetal" if i % 2 == 0 else "armor_primary"],
                bevel=0.008,
            )
        )
        # Deeply recessed glowing quantum plasma ring in the gap ahead of each collar
        gx = rx + 0.125
        objs.append(
            kit.make_lathe(
                f"railgun_ring_deep_{i}",
                [(gx - 0.055, r_outer * 0.78), (gx + 0.055, r_outer * 0.78)],
                axis_origin=(0.0, 0.0, bz),
                axis="X",
                segments=20,
                mat=mats["cyan_deep"],
            )
        )
        objs.append(
            kit.make_torus_ring(
                f"railgun_ring_core_{i}",
                (gx, 0.0, bz),
                r_outer * 0.79,
                0.022,
                axis="X",
                major_seg=24,
                minor_seg=8,
                mat=mats["cyan_core"],
            )
        )

    # Longitudinal upper & lower structural spine rails running full length from mantlet to muzzle (`x = 2.10..5.45`)
    objs.append(
        kit.make_prism_z(
            "railgun_upper_rail",
            [(2.10, -0.17), (5.45, -0.14), (5.45, 0.14), (2.10, 0.17)],
            bz + 0.11,
            bz + 0.25,
            top_inset=0.14,
            mat=mats["armor_light"],
            bevel=0.018,
        )
    )
    objs.append(
        kit.make_prism_z(
            "railgun_lower_rail",
            [(2.10, -0.17), (5.45, -0.14), (5.45, 0.14), (2.10, 0.17)],
            bz - 0.25,
            bz - 0.11,
            top_inset=0.0,
            mat=mats["armor_primary"],
            bevel=0.018,
        )
    )

    # Forward recessed quantum particle accelerator channel (`x = 3.62..5.42`) + 6 vertical containment ribs!
    objs.append(
        kit.make_box("railgun_channel_deep", (3.62, -0.115, bz - 0.11), (5.42, 0.115, bz + 0.11), mat=mats["cyan_deep"], bevel=0.008)
    )
    objs.append(
        kit.make_box("railgun_channel_core", (3.64, -0.128, bz - 0.042), (5.42, 0.128, bz + 0.042), mat=mats["cyan_core"], bevel=0.005)
    )
    for r_i in range(6):
        cx_rib = 3.82 + r_i * 0.28
        objs.append(
            kit.make_box(
                f"railgun_channel_rib_{r_i}",
                (cx_rib - 0.025, -0.142, bz - 0.12),
                (cx_rib + 0.025, 0.142, bz + 0.12),
                mat=mats["gunmetal"],
                bevel=0.006,
            )
        )

    # Sleek Heavy Chamfered Muzzle Brake (`x = 5.36..6.16`) with 3 recessed side plasma vents & deep 500mm glowing bore!
    muzzle_rings = [
        _rect_ring_x(5.36, 0.0, 0.24, bz - 0.24, bz + 0.24, 0.09, 0.09),
        _rect_ring_x(5.48, 0.0, 0.28, bz - 0.27, bz + 0.27, 0.10, 0.10),
        _rect_ring_x(6.04, 0.0, 0.27, bz - 0.26, bz + 0.26, 0.10, 0.10),
        _rect_ring_x(6.16, 0.0, 0.22, bz - 0.22, bz + 0.22, 0.08, 0.08),
    ]
    muzzle_obj = kit.make_loft("railgun_muzzle_brake", muzzle_rings, mat=mats["gunmetal"], bevel=0.020)

    # Carve 3 vertical side exhaust vents per flank + deep bore cavity into muzzle brake
    for v_i in range(3):
        vx = 5.58 + v_i * 0.15
        v_cut = kit.make_box(f"railgun_muz_vcut_{v_i}", (vx - 0.035, -0.34, bz - 0.13), (vx + 0.035, 0.34, bz + 0.13), mat=mats["subframe_dark"], bevel=0.006)
        kit.boolean_cut(muzzle_obj, v_cut, delete_cutter=True)
    bore_cut = kit.make_lathe("railgun_bore_cut", [(5.86, 0.145), (6.22, 0.155)], axis_origin=(0.0, 0.0, bz), axis="X", segments=20, mat=mats["subframe_dark"])
    kit.boolean_cut(muzzle_obj, bore_cut, delete_cutter=True)
    objs.append(muzzle_obj)

    # Glowing plasma core inside muzzle vents & 500mm bore aperture
    objs.append(
        kit.make_box("railgun_muz_vent_glow", (5.52, -0.22, bz - 0.10), (5.94, 0.22, bz + 0.10), mat=mats["cyan_deep"], bevel=0.006)
    )
    objs.append(
        kit.make_lathe("railgun_bore_glow", [(5.85, 0.135), (6.06, 0.135)], axis_origin=(0.0, 0.0, bz), axis="X", segments=20, mat=mats["cyan_core"])
    )
    objs.append(
        kit.make_torus_ring("railgun_bore_rim", (6.08, 0.0, bz), 0.142, 0.018, axis="X", major_seg=24, minor_seg=8, mat=mats["steel_machined"])
    )

    print(f"[behemoth] Built {len(objs)} precision hard-surface Blender meshes", flush=True)
    bake_dir = output / "baked"
    baked = kit.smart_uv_and_bake_pbr(
        objs,
        bake_dir,
        tex_size=tex_size,
        glb_name="behemoth_t3000.glb",
        turret_pivot=(-0.28, 0.0, Z_SPLIT),
        default_smooth_angle=19.0,
        use_weighted_normals=True, **options,
    )

    if run_compile:
        from aaa_build import compile_recipe
        from aaa_recipe import MODELS
        compile_recipe(output, MODELS["behemoth"], tex_size)
        baked["studio_dir"] = output / "studio"

    return baked


def phase4(m):
    import numpy as np
    x, y, z = m.center.T
    m.dome(-.34,.06,3.051,.537,.422)
    # Clear the buried cylinders and lift both parallel actuators out of the
    # pod deck. Their common pin sits across the axis of extension.
    m.keep &= ~m.select("_pist_|trunnion_pin|nanite_drone|vls_(collar|missile)")
    m.keep &= ~((abs(x-.28)<.39) & (abs(abs(y)-.85)<.235) & (z>2.54) &
                np.isin(m.mat, ["cyan_core","cyan_deep"]))
    for s in (-1,1):
        for d, hx, px in [(1,1.24,2.16), (-1,-1.28,-2.20)]:
            m.tube((hx,1.30*s,1.146), (hx,1.59*s,1.146), .271,"gun",.145,20)
            m.tube((hx,1.56*s,1.146), (hx,1.64*s,1.146), .198,"steel",.092,20)
            m.tube((hx,1.61*s,1.146), (hx,1.65*s,1.146), .094,"well")
            for j in (-1,1):
                a = np.array([hx+j*.12*d, (1.45-j*.148)*s, 1.256+j*.008])
                b = np.array([px+j*.14*d, (1.74-j*.143)*s, 1.088+j*.041])
                def at(t):
                    return a+(b-a)*t
                for lo,hi,r,mat in [(0,.25,.147,"gun"),(.20,.29,.154,"steel"),
                                     (.29,.68,.101,"blue"),(.41,.49,.109,"ice"),
                                     (.68,.79,.124,"steel"),(.77,.85,.147,"gun"),
                                     (.84,1,.135,"steel")]:
                    m.tube(at(lo),at(hi),r,mat,segments=12)
        m.quad([(-.54,1.276*s,.82),(.38,1.276*s,.82),(.38,1.276*s,1.33),
                (-.54,1.276*s,1.33)][::-s], "bay")
        for h in (.85,1.302):
            m.beam((-.51,1.31*s,h),(.36,1.31*s,h),.037,.031,"blue")
        m.drone(-.06,1.49*s,1.087,s)
        # Reuse the boolean-cut coaming, with a bore wall and cap below the lip.
        for j in range(3):
            c = np.array([.52-.24*j,s*(.80+.045*j),2.697+.065*j])
            n = np.array([.24,.15*s,.959])
            for lo, hi, r, inner, mat in [(-.127,.012,.111,.077,"well"),
                                          (-.019,.021,.112,.088,"gun"),
                                          (-.063,-.048,.076,0,"steel"),
                                          (-.048,-.039,.055,.04,"blue")]:
                m.tube(c+lo*n,c+hi*n,r,mat,inner)
        # Brake port lips pick up a thin reflected highlight around each vent.
        for x0 in (5.55,5.73,5.91):
            m.beam((x0-.035,.258*s,2.305),(x0+.025,.258*s,2.498),.056,.058,"well")
            m.beam((x0-.035,.276*s,2.33),(x0+.025,.276*s,2.482),.028,.028,"blue")
    m.keep &= ~((x>3.74) & (x<5.35) & (abs(y)<.153) & (abs(z-2.40)<.116))
    m.tube((3.60,0,2.4),(5.43,0,2.4),.065,"blue")
    for s in (-1,1):
        m.beam((3.67,s*.066,2.4),(5.43,s*.066,2.4),.016,.031,"ice")
        for x0 in (3.85,4.31,4.77,5.23):
            m.beam((x0-.036,s*.128,2.288),(x0+.036,s*.128,2.512),.045,.047,"steel")


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--tex-size", type=int, default=4096)
    ap.add_argument("--no-compile", action="store_true")
    args = ap.parse_args()
    build_behemoth(tex_size=args.tex_size, run_compile=not args.no_compile)


if __name__ == "__main__":
    main()
