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
    D:/rts-vox-tools/venv/Scripts/python.exe scripts/aaa_behemoth_t3000.py [--tex-size 1024|2048]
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

    # 2. 5 detailed roadwheels + front/rear drive sprockets protruding cleanly on both sides of the track
    wheel_specs = [
        (-1.20, 0.38, 0.20, True),   # rear sprocket
        (-0.78, 0.25, 0.19, False),
        (-0.39, 0.25, 0.19, False),
        (0.00, 0.25, 0.19, False),
        (0.39, 0.25, 0.19, False),
        (0.78, 0.25, 0.19, False),
        (1.20, 0.38, 0.20, True),    # front idler/sprocket
    ]
    for idx, (dx, wz, wr, is_sprocket) in enumerate(wheel_specs):
        # Outer & inner wheel drums with recessed hub step
        hw_wheel = half_w * 0.97
        w_mat = mats["gunmetal"] if is_sprocket else mats["steel_machined"]
        objs.append(
            kit.make_lathe(
                f"{prefix}_wheel_{idx}",
                [
                    (-hw_wheel, wr * 0.55),
                    (-hw_wheel, wr),
                    (-hw_wheel + 0.08, wr),
                    (-hw_wheel + 0.10, wr * 0.72),
                    (hw_wheel - 0.10, wr * 0.72),
                    (hw_wheel - 0.08, wr),
                    (hw_wheel, wr),
                    (hw_wheel, wr * 0.55),
                ],
                axis_origin=(cx + dx, cy, wz),
                axis="Y",
                segments=18,
                mat=w_mat,
            )
        )
        # Central armored hub cap bolt on outer visible flank
        y_cap_0 = cy + side * (hw_wheel - 0.02)
        y_cap_1 = cy + side * (hw_wheel + 0.035)
        objs.append(
            kit.make_lathe(
                f"{prefix}_hubcap_{idx}",
                [(min(y_cap_0, y_cap_1), wr * 0.38), (max(y_cap_0, y_cap_1), wr * 0.32)],
                axis_origin=(cx + dx, 0.0, wz),
                axis="Y",
                segments=12,
                mat=mats["subframe_dark"],
            )
        )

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

    # Sleek tapered flank framing plates + visible recessed Quantum Fusion Core Exhaust vent on pod outer flank
    for sx_p, (xa, xb) in enumerate(((-0.76, -0.32), (0.32, 0.76))):
        objs.append(
            kit.make_box(
                f"{prefix}_flank_plate_{sx_p}",
                (cx + xa, min(y_cut_in, y_outer - side * 0.018), 0.65),
                (cx + xb, max(y_cut_in, y_outer - side * 0.018), 1.01),
                mat=mats["armor_dark"],
                bevel=0.014,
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

    # Twin parallel telescoping quantum-hydraulic cylinders positioned clearly across the shoulder gap!
    dir_x = 1.0 if is_front else -1.0
    piston_pairs = (
        ((hx_knuckle - dir_x * 0.12, side * 1.50, 1.21), (cx - dir_x * 0.22, hy_pod, 1.05)),
        ((hx_knuckle + dir_x * 0.18, side * 1.50, 0.99), (cx + dir_x * 0.10, hy_pod, 0.85)),
    )
    for k, (p_a, p_b) in enumerate(piston_pairs):
        def _lerp(t: float) -> tuple[float, float, float]:
            return (p_a[0] + (p_b[0] - p_a[0]) * t, p_a[1] + (p_b[1] - p_a[1]) * t, p_a[2] + (p_b[2] - p_a[2]) * t)

        c_core = kit.make_cylinder_between(f"{prefix}_pist_core_{k}", _lerp(0.16), _lerp(0.84), 0.062, 0.062, segments=14, mat=mats["cyan_core"])
        c_deep = kit.make_cylinder_between(f"{prefix}_pist_glow_{k}", _lerp(0.20), _lerp(0.80), 0.088, 0.088, segments=16, mat=mats["cyan_deep"])
        s_hi = kit.make_cylinder_between(f"{prefix}_pist_upper_{k}", _lerp(0.0), _lerp(0.24), 0.122, 0.118, segments=16, mat=mats["gunmetal"])
        c_hi = kit.make_cylinder_between(f"{prefix}_pist_col1_{k}", _lerp(0.23), _lerp(0.30), 0.130, 0.130, segments=16, mat=mats["steel_machined"])
        c_mid = kit.make_cylinder_between(f"{prefix}_pist_colM_{k}", _lerp(0.47), _lerp(0.53), 0.110, 0.110, segments=16, mat=mats["gunmetal"])
        c_lo = kit.make_cylinder_between(f"{prefix}_pist_col2_{k}", _lerp(0.70), _lerp(0.77), 0.124, 0.124, segments=16, mat=mats["steel_machined"])
        s_lo = kit.make_cylinder_between(f"{prefix}_pist_lower_{k}", _lerp(0.76), _lerp(1.0), 0.116, 0.112, segments=16, mat=mats["gunmetal"])
        for part in (c_core, c_deep, s_hi, c_hi, c_mid, c_lo, s_lo):
            if part is not None:
                objs.append(part)


def build_behemoth(tex_size: int = 1024, run_compile: bool = True) -> dict:
    kit.reset_scene()

    reg_cache = OUT_ROOT / "baked" / "_reg_cache"
    albedo_armor = kit.generate_clean_stealth_armor_tile(reg_cache / "behemoth_stealth_clean.png", size=2048)
    albedo_track = TEX_DIR / "track_tread_albedo.jpg"

    mats = {
        "armor_primary": kit.make_pbr_material(
            "armor_primary",
            albedo_path=albedo_armor,
            reg_cache_dir=reg_cache,
            base_srgb=(0.30, 0.33, 0.37),
            metallic=0.34,
            roughness=0.38,
            tex_scale=0.38,
            albedo_contrast=0.60,
            edge_wear=0.10,
            edge_srgb=(0.58, 0.63, 0.69),
            cavity_darken=0.30,
            bump_strength=0.22,
        ),
        "armor_light": kit.make_pbr_material(
            "armor_light",
            albedo_path=albedo_armor,
            reg_cache_dir=reg_cache,
            base_srgb=(0.38, 0.42, 0.46),
            metallic=0.38,
            roughness=0.34,
            tex_scale=0.42,
            albedo_contrast=0.55,
            edge_wear=0.11,
            edge_srgb=(0.66, 0.70, 0.76),
            cavity_darken=0.26,
            bump_strength=0.20,
        ),
        "armor_dark": kit.make_pbr_material(
            "armor_dark",
            albedo_path=albedo_armor,
            reg_cache_dir=reg_cache,
            base_srgb=(0.20, 0.23, 0.27),
            metallic=0.36,
            roughness=0.42,
            tex_scale=0.45,
            albedo_contrast=0.55,
            edge_wear=0.08,
            edge_srgb=(0.50, 0.55, 0.61),
            cavity_darken=0.28,
            bump_strength=0.20,
        ),
        "subframe_dark": kit.make_pbr_material(
            "subframe_dark",
            albedo_path=albedo_armor,
            reg_cache_dir=reg_cache,
            base_srgb=(0.12, 0.14, 0.17),
            metallic=0.28,
            roughness=0.54,
            tex_scale=0.55,
            albedo_contrast=0.45,
            edge_wear=0.04,
            cavity_darken=0.24,
            bump_strength=0.16,
        ),
        "gunmetal": kit.make_pbr_material(
            "gunmetal",
            albedo_path=albedo_armor,
            reg_cache_dir=reg_cache,
            base_srgb=(0.35, 0.39, 0.44),
            metallic=0.86,
            roughness=0.27,
            tex_scale=0.52,
            albedo_contrast=0.50,
            edge_wear=0.09,
            edge_srgb=(0.66, 0.71, 0.77),
            cavity_darken=0.24,
            bump_strength=0.18,
        ),
        "steel_machined": kit.make_pbr_material(
            "steel_machined",
            albedo_path=albedo_armor,
            reg_cache_dir=reg_cache,
            base_srgb=(0.56, 0.60, 0.65),
            metallic=0.90,
            roughness=0.24,
            tex_scale=0.58,
            albedo_contrast=0.42,
            edge_wear=0.06,
            cavity_darken=0.20,
            bump_strength=0.15,
        ),
        "track_rubber": kit.make_pbr_material(
            "track_rubber",
            albedo_path=albedo_track,
            reg_cache_dir=reg_cache,
            base_srgb=(0.11, 0.12, 0.13),
            metallic=0.03,
            roughness=0.85,
            tex_scale=1.15,
            albedo_contrast=0.60,
            edge_wear=0.03,
            cavity_darken=0.32,
            bump_strength=0.30,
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
            emissive_srgb=(0.0, 0.28, 0.88),
            emissive_strength=0.46,
        ),
    }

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

    # Sculpted sloped front glacis wedge armor plates (center spine + left/right interlocking cheek shields)
    objs.append(
        kit.make_prism_y(
            "hull_glacis_center_plate",
            [(1.55, 1.44), (2.65, 1.18), (3.42, 0.88), (3.28, 0.72), (1.55, 1.24)],
            -0.50,
            0.50,
            end_inset=0.08,
            mat=mats["armor_light"],
            bevel=0.022,
        )
    )
    # Recessed glowing driver optic slit angled clearly toward forward 3/4 view under armored brow
    objs.append(
        kit.make_box("hull_visor_hood", (1.46, -0.44, 1.57), (1.96, 0.44, 1.67), mat=mats["armor_dark"], bevel=0.016)
    )
    objs.append(
        kit.make_box("hull_visor_glow", (1.82, -0.32, 1.48), (2.18, 0.32, 1.57), mat=mats["cyan_core"], bevel=0.006)
    )

    for sy in (-1.0, 1.0):
        # Left/right sloped forward cheek armor plates + recessed glowing tactical accent slots
        p_cheek = kit.make_oriented_box(
            f"hull_glacis_cheek_{int(sy+1)}",
            (1.12, sy * 1.06, 1.40),
            (2.94, sy * 0.74, 0.94),
            width=0.74,
            height=0.24,
            mat=mats["armor_primary"],
            bevel=0.020,
            up_hint=(0.24, sy * 0.22, 0.94),
        )
        if p_cheek:
            objs.append(p_cheek)
        # Recessed glowing cyan quantum seam tucked into cheek gap (flush, NOT a floating rod!)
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

        # Twin swept-forward triangular plasma-edged ram fangs under nose (matches 06_behemoth_quantum.jpg!)
        fang_spine = kit.make_prism_y(
            f"hull_ram_fang_{int(sy+1)}",
            [
                (2.55, 0.86),
                (3.38, 0.64),
                (3.92, 0.34),
                (3.52, 0.32),
                (2.48, 0.64),
            ],
            min(sy * 0.56, sy * 0.80),
            max(sy * 0.56, sy * 0.80),
            end_inset=0.18,
            mat=mats["armor_dark"],
            bevel=0.016,
        )
        objs.append(fang_spine)
        fang_edge = kit.make_prism_y(
            f"hull_ram_plasma_{int(sy+1)}",
            [
                (3.16, 0.49),
                (3.98, 0.31),
                (3.50, 0.27),
                (2.96, 0.42),
            ],
            min(sy * 0.62, sy * 0.74),
            max(sy * 0.62, sy * 0.74),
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
    # 3. ROTATING MULTI-FACETED STEALTH TURRET (STRICTLY Z >= Z_SPLIT = 1.84)
    # =========================================================================
    # Armored recessed turret bearing ring (`Z = 1.84..1.98`)
    objs.append(
        kit.make_lathe(
            "turret_bearing_ring",
            [(Z_SPLIT, 1.24), (Z_SPLIT + 0.14, 1.32)],
            axis_origin=(-0.28, 0.0, 0.0),
            axis="Z",
            segments=28,
            mat=mats["subframe_dark"],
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

        # 3 Flush VLS Quantum Missile Silos on sloped upper turret cheek (flush glowing cyan launch collars + emerging missiles!)
        for m in range(3):
            t_m = m / 2.0
            mx = 0.52 * (1.0 - t_m) + 0.04 * t_m
            my = sy * (0.80 * (1.0 - t_m) + 0.89 * t_m)
            mz = 2.62 * (1.0 - t_m) + 2.75 * t_m
            objs.append(
                kit.make_lathe(
                    f"turret_vls_collar_{int(sy+1)}_{m}",
                    [(mz - 0.06, 0.106), (mz + 0.045, 0.100)],
                    axis_origin=(mx, my, 0.0),
                    axis="Z",
                    segments=16,
                    mat=mats["gunmetal"],
                )
            )
            objs.append(
                kit.make_torus_ring(
                    f"turret_vls_glow_{int(sy+1)}_{m}",
                    (mx, my, mz + 0.048),
                    0.074,
                    0.020,
                    axis="Z",
                    major_seg=18,
                    minor_seg=8,
                    mat=mats["cyan_core"],
                )
            )
            # Sleek bright quantum missile warhead emerging from flush glowing launch cell
            objs.append(
                kit.make_lathe(
                    f"turret_vls_missile_{int(sy+1)}_{m}",
                    [(mz + 0.02, 0.044), (mz + 0.16, 0.032), (mz + 0.30, 0.004)],
                    axis_origin=(mx, my, 0.0),
                    axis="Z",
                    segments=14,
                    mat=mats["steel_machined"],
                )
            )

        # Outboard Cheek Sensor / ERA Armor Module (`x = -1.45..-0.42` on turret flank, matches concept callout!)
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
        objs.append(
            kit.make_box(
                f"turret_era_pip_{int(sy+1)}",
                (-0.62, min(sy * 1.74, sy * 1.80), 2.31),
                (-0.48, max(sy * 1.74, sy * 1.80), 2.38),
                mat=mats["cyan_deep"],
                bevel=0.004,
            )
        )

    # Rear Turret Bustle Rack + Twin Whip Antennas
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
    # Low-profile octagonal Commander Cupola on right-rear crown (`y = -0.52` in Blender -> right side in 3/4 view!)
    cup_c = (-1.22, -0.48, 2.94)
    objs.append(
        kit.make_lathe(
            "turret_cupola_base",
            [(cup_c[2], 0.38), (cup_c[2] + 0.16, 0.34), (cup_c[2] + 0.22, 0.26)],
            axis_origin=(cup_c[0], cup_c[1], 0.0),
            axis="Z",
            segments=8,
            mat=mats["armor_dark"],
            bevel=0.014,
        )
    )
    # 6 individual discrete glowing cyan armored vision periscopes around cupola perimeter (NOT a solid ring!)
    for vp in range(6):
        vang = math.radians(vp * 60.0 + 15.0)
        vx0 = cup_c[0] + 0.33 * math.cos(vang)
        vy0 = cup_c[1] + 0.33 * math.sin(vang)
        tan_x = -math.sin(vang) * 0.065
        tan_y = math.cos(vang) * 0.065
        v_blk = kit.make_oriented_box(
            f"turret_cupola_optic_{vp}",
            (vx0 - tan_x, vy0 - tan_y, cup_c[2] + 0.10),
            (vx0 + tan_x, vy0 + tan_y, cup_c[2] + 0.10),
            width=0.06,
            height=0.05,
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
            mat=mats["subframe_dark"],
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
    bake_dir = OUT_ROOT / "baked"
    baked = kit.smart_uv_and_bake_pbr(
        objs,
        bake_dir,
        tex_size=tex_size,
        glb_name="behemoth_t3000.glb",
        turret_pivot=(-0.28, 0.0, Z_SPLIT),
        default_smooth_angle=19.0,
        use_weighted_normals=True,
    )

    if run_compile:
        studio_dir = OUT_ROOT / "studio"
        cmd = [
            sys.executable,
            str(ROOT / "vxm2_compile.py"),
            "--glb", str(baked["glb"]),
            "--albedo", str(baked["albedo"]),
            "--normal", str(baked["normal"]),
            "--orm", str(baked["orm"]),
            "--emissive", str(baked["emissive"]),
            "--out", str(studio_dir),
            "--title", "T-3000 BEHEMOTH",
            "--callsign", "BHM-3K",
            "--target-length", "9.8",
            "--mm", "200",
            "--tex-size", str(tex_size),
            "--turret-y-glb", str(Z_SPLIT),
            "--emissive-strength", "6.5",
        ]
        print("[behemoth] Compiling VXM2:", " ".join(cmd), flush=True)
        subprocess.run(cmd, check=True)
        baked["studio_dir"] = studio_dir

    return baked


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--tex-size", type=int, default=2048)
    ap.add_argument("--no-compile", action="store_true")
    args = ap.parse_args()
    build_behemoth(tex_size=args.tex_size, run_compile=not args.no_compile)


if __name__ == "__main__":
    main()
