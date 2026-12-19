"""Build T-3000 "BEHEMOTH" — Experimental Quantum Siege Tank (AAA PBR VXM2 Showcase).

Matches concept `06_behemoth_quantum.jpg`:
- Quad articulated mag-lev track pods with glowing cyan track strips & individual tread cleats
- Twin blue-glowing quantum-hydraulic suspension pistons per pod
- Front energy ram blades + multi-layered beveled titanium carapace
- Recessed glowing Nanite Repair Drone launch bays on hull flanks
- Rear twin Quantum Fusion Core exhaust thrusters
- Rotating faceted stealth turret with flush VLS silos, geodesic Quantum Shield Dome,
  and 500mm Quantum Particle Railgun with 5 glowing accelerator rings & plasma channel.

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


def _rect_ring(x: float, hw: float, z0: float, z1: float, bevel_frac: float = 0.22) -> list[tuple[float, float, float]]:
    """8-point chamfered rectangular cross-section perpendicular to X."""
    h = z1 - z0
    cz = 0.5 * (z0 + z1)
    hh = 0.5 * h
    by = min(hw * 0.45, hh * bevel_frac * 2.0, hw * bevel_frac * 2.0)
    bz = min(hh * 0.45, hh * bevel_frac * 2.0)
    return [
        (x, -hw + by, z0),
        (x, hw - by, z0),
        (x, hw, z0 + bz),
        (x, hw, z1 - bz),
        (x, hw - by, z1),
        (x, -hw + by, z1),
        (x, -hw, z1 - bz),
        (x, -hw, z0 + bz),
    ]


def _oct_ring_z(z: float, cx: float, rx_fwd: float, rx_aft: float, ry: float, chamfer: float = 0.34) -> list[tuple[float, float, float]]:
    """8-point asymmetric stealth octagon ring perpendicular to Z (for turret & hull tiers)."""
    cf = rx_fwd * chamfer
    ca = rx_aft * chamfer
    cy = ry * chamfer
    return [
        (cx + rx_fwd, -ry + cy, z),
        (cx + rx_fwd, ry - cy, z),
        (cx + rx_fwd - cf, ry, z),
        (cx - rx_aft + ca, ry, z),
        (cx - rx_aft, ry - cy, z),
        (cx - rx_aft, -ry + cy, z),
        (cx - rx_aft + ca, -ry, z),
        (cx + rx_fwd - cf, -ry, z),
    ]


def build_track_pod(
    prefix: str,
    cx: float,
    cy: float,
    is_front: bool,
    mats: dict,
    objs: list,
) -> None:
    """Build one articulated mag-lev track pod with cleats, roadwheels, glowing strip & heavy fender."""
    side = 1.0 if cy >= 0 else -1.0
    half_len = 1.48
    half_w = 0.52
    # 1. Track belt core (sloped front & rear stadium profile extruded along Y)
    pts_xz = [
        (cx - half_len + 0.34, 0.04),
        (cx + half_len - 0.34, 0.04),
        (cx + half_len, 0.34),
        (cx + half_len - 0.14, 0.80),
        (cx - half_len + 0.14, 0.80),
        (cx - half_len, 0.34),
    ]
    rings = [
        [(x, cy - half_w, z) for x, z in pts_xz],
        [(x, cy + half_w, z) for x, z in pts_xz],
    ]
    objs.append(kit.make_loft(f"{prefix}_track_belt", rings, mat=mats["track"], bevel=0.03))

    # 2. Individual chunky tread cleats along bottom, sloped fronts, and top edge
    n_bot = 8
    for i in range(n_bot):
        t = -1.0 + 2.0 * (i + 0.5) / n_bot
        tx = cx + t * (half_len - 0.40)
        objs.append(kit.make_box(f"{prefix}_cleat_b{i}", (tx - 0.08, cy - half_w - 0.02, 0.00), (tx + 0.08, cy + half_w + 0.02, 0.08), mat=mats["dark_metal"], bevel=0.012, segs=1))
    # Front/rear angled cleats
    for sx in (-1.0, 1.0):
        for k, (dx, dz) in enumerate(((0.08, 0.14), (0.24, 0.28), (0.31, 0.48), (0.26, 0.67))):
            tx = cx + sx * (half_len - 0.34 + dx)
            objs.append(kit.make_box(f"{prefix}_cleat_e{int(sx+1)}_{k}", (tx - 0.07, cy - half_w - 0.02, dz - 0.04), (tx + 0.07, cy + half_w + 0.02, dz + 0.05), mat=mats["dark_metal"], bevel=0.012, segs=1))

    # 3. Glowing cyan mag-lev outline strips along both flanks of the track loop!
    glow_xz = [
        (cx - half_len + 0.38, 0.13),
        (cx + half_len - 0.38, 0.13),
        (cx + half_len - 0.06, 0.36),
        (cx + half_len - 0.18, 0.70),
        (cx - half_len + 0.18, 0.70),
        (cx - half_len + 0.06, 0.36),
    ]
    for s_off in (-half_w - 0.018, half_w + 0.018):
        for k in range(len(glow_xz)):
            x0, z0 = glow_xz[k]
            x1, z1 = glow_xz[(k + 1) % len(glow_xz)]
            c = kit.make_cylinder_between(
                f"{prefix}_maglev_{int(s_off*10)}_{k}",
                (x0, cy + s_off, z0),
                (x1, cy + s_off, z1),
                0.024,
                0.024,
                segments=8,
                mat=mats["cyan_glow"],
            )
            if c:
                objs.append(c)

    # 4. Roadwheels protruding slightly in recessed inner cavity
    for i, wx in enumerate((-0.82, -0.28, 0.28, 0.82)):
        w_obj = kit.make_lathe(
            f"{prefix}_wheel_{i}",
            [(-half_w - 0.03, 0.14), (-half_w - 0.03, 0.24), (half_w + 0.03, 0.24), (half_w + 0.03, 0.14)],
            axis_origin=(cx + wx, cy, 0.34),
            axis="Y",
            segments=16,
            mat=mats["gunmetal"],
        )
        objs.append(w_obj)

    # 5. Heavy interlocking beveled armored fender / pod cowl wrapping over the track
    fender_w = half_w + 0.09
    fender_rings = [
        _rect_ring(cx - half_len - 0.06, fender_w * 0.82, 0.42, 0.86, 0.28),
        _rect_ring(cx - half_len + 0.26, fender_w, 0.48, 1.18, 0.22),
        _rect_ring(cx - 0.25, fender_w + 0.03, 0.50, 1.24, 0.20),
        _rect_ring(cx + 0.35, fender_w + 0.03, 0.50, 1.22, 0.20),
        _rect_ring(cx + half_len - 0.24, fender_w, 0.46, 1.14, 0.22),
        _rect_ring(cx + half_len + 0.08, fender_w * 0.80, 0.38, 0.78, 0.28),
    ]
    # Shift rings cleanly to pod Y center
    fender_rings = [[(x, y + cy, z) for x, y, z in r] for r in fender_rings]
    objs.append(kit.make_loft(f"{prefix}_fender_main", fender_rings, mat=mats["armor_primary"], bevel=0.035))

    # Sleek tapered faceted armor hood on fender roof (replaces blocky slabs!)
    hood_rings = [
        _rect_ring(cx - 1.12, half_w * 0.78, 1.14, 1.24, 0.34),
        _rect_ring(cx - 0.52, half_w * 0.94, 1.15, 1.32, 0.30),
        _rect_ring(cx + 0.45, half_w * 0.94, 1.15, 1.31, 0.30),
        _rect_ring(cx + 1.08, half_w * 0.74, 1.12, 1.22, 0.34),
    ]
    hood_rings = [[(x, y + cy, z) for x, y, z in r] for r in hood_rings]
    objs.append(kit.make_loft(f"{prefix}_top_hood", hood_rings, mat=mats["armor_light"], bevel=0.025))
    # Transverse dark armor expansion seam ribs across fender roof
    for idx, rx in enumerate((-0.34, 0.34)):
        objs.append(kit.make_box(
            f"{prefix}_seam_rib_{idx}",
            (cx + rx - 0.04, cy - half_w * 0.96, 1.18),
            (cx + rx + 0.04, cy + half_w * 0.96, 1.335),
            mat=mats["gunmetal"],
            bevel=0.012,
            segs=1,
        ))

    # Outer side armor skirt panel + glowing energy vent
    oy = cy + side * (fender_w + 0.035)
    objs.append(kit.make_box(
        f"{prefix}_side_skirt",
        (cx - 0.92, min(oy, cy + side * (fender_w - 0.06)), 0.58),
        (cx + 0.92, max(oy, cy + side * (fender_w - 0.06)), 1.04),
        mat=mats["armor_dark"],
        bevel=0.022,
        segs=2,
    ))
    objs.append(kit.make_box(
        f"{prefix}_side_glow_vent",
        (cx - 0.24, min(oy + side * 0.02, oy - side * 0.01), 0.74),
        (cx + 0.24, max(oy + side * 0.02, oy - side * 0.01), 0.88),
        mat=mats["cyan_glow"],
        bevel=0.008,
        segs=1,
    ))

    # Inner suspension pivot bracket + twin blue-glowing quantum-hydraulic pistons to hull!
    hull_attach_y = side * 1.36
    pod_attach_y = cy - side * (half_w + 0.02)
    hull_x_base = 0.88 if is_front else -0.88
    # Heavy drum hub on hull flank
    objs.append(kit.make_lathe(
        f"{prefix}_susp_hub",
        [(-0.22, 0.26), (0.22, 0.26)],
        axis_origin=(hull_x_base, hull_attach_y, 1.02),
        axis="Y",
        segments=20,
        mat=mats["gunmetal"],
    ))
    # Twin parallel hydraulic cylinders (glowing cyan core + dark armored sleeves at both ends)
    for k, (dx_h, dz_h, dx_p, dz_p) in enumerate((
        (0.10 if is_front else -0.10, 0.14, -0.35 if is_front else 0.35, 0.10),
        (0.28 if is_front else -0.28, -0.12, -0.12 if is_front else 0.12, -0.10),
    )):
        p_hull = (hull_x_base + dx_h, hull_attach_y, 1.02 + dz_h)
        p_pod = (cx + dx_p, pod_attach_y, 0.88 + dz_p)
        # Full inner glowing cyan hydraulic rod
        rod = kit.make_cylinder_between(f"{prefix}_piston_glow_{k}", p_hull, p_pod, 0.085, 0.085, segments=16, mat=mats["cyan_glow"])
        if rod:
            objs.append(rod)
        # Armored collar sleeves near hull & pod joints
        mid1 = tuple(p_hull[i] * 0.68 + p_pod[i] * 0.32 for i in range(3))
        mid2 = tuple(p_hull[i] * 0.26 + p_pod[i] * 0.74 for i in range(3))
        s1 = kit.make_cylinder_between(f"{prefix}_piston_sleeve1_{k}", p_hull, mid1, 0.125, 0.125, segments=16, mat=mats["dark_metal"])
        s2 = kit.make_cylinder_between(f"{prefix}_piston_sleeve2_{k}", mid2, p_pod, 0.120, 0.120, segments=16, mat=mats["dark_metal"])
        if s1:
            objs.append(s1)
        if s2:
            objs.append(s2)


def build_behemoth(tex_size: int = 1024, run_compile: bool = True) -> dict:
    kit.reset_scene()

    albedo_armor = TEX_DIR / "behemoth_armor_albedo.jpg"
    height_armor = TEX_DIR / "scifi_armor_height.jpg"
    albedo_track = TEX_DIR / "track_tread_albedo.jpg"

    mats = {
        "armor_primary": kit.make_pbr_material(
            "armor_primary",
            albedo_path=albedo_armor,
            height_path=height_armor,
            base_tint=(0.30, 0.35, 0.42),
            metallic=0.76,
            roughness=0.40,
            tex_scale=0.95,
            edge_wear=0.78,
            ao_darken=0.76,
            bump_strength=0.92,
        ),
        "armor_light": kit.make_pbr_material(
            "armor_light",
            albedo_path=albedo_armor,
            height_path=height_armor,
            base_tint=(0.45, 0.50, 0.56),
            metallic=0.70,
            roughness=0.36,
            tex_scale=1.00,
            edge_wear=0.82,
            ao_darken=0.70,
            bump_strength=0.85,
        ),
        "armor_dark": kit.make_pbr_material(
            "armor_dark",
            albedo_path=albedo_armor,
            height_path=height_armor,
            base_tint=(0.15, 0.18, 0.23),
            metallic=0.82,
            roughness=0.42,
            tex_scale=1.10,
            edge_wear=0.68,
            ao_darken=0.78,
            bump_strength=0.88,
        ),
        "gunmetal": kit.make_pbr_material(
            "gunmetal",
            albedo_path=albedo_armor,
            height_path=height_armor,
            base_tint=(0.11, 0.13, 0.17),
            metallic=0.90,
            roughness=0.30,
            tex_scale=1.20,
            edge_wear=0.65,
            ao_darken=0.80,
            bump_strength=0.70,
        ),
        "dark_metal": kit.make_pbr_material(
            "dark_metal",
            albedo_path=albedo_track,
            height_path=height_armor,
            base_tint=(0.09, 0.11, 0.14),
            metallic=0.78,
            roughness=0.52,
            tex_scale=1.25,
            edge_wear=0.50,
            ao_darken=0.82,
            bump_strength=0.78,
        ),
        "track": kit.make_pbr_material(
            "track",
            albedo_path=albedo_track,
            height_path=height_armor,
            base_tint=(0.12, 0.14, 0.17),
            metallic=0.48,
            roughness=0.74,
            tex_scale=1.45,
            edge_wear=0.40,
            ao_darken=0.84,
            bump_strength=0.95,
        ),
        "cyan_glow": kit.make_pbr_material(
            "cyan_glow",
            emissive_rgb=(0.02, 0.50, 1.0),
            emissive_strength=1.0,
        ),
        "cyan_hot": kit.make_pbr_material(
            "cyan_hot",
            emissive_rgb=(0.08, 0.72, 1.0),
            emissive_strength=1.0,
        ),
        "shield_dome": kit.make_pbr_material(
            "shield_dome",
            emissive_rgb=(0.02, 0.46, 1.0),
            emissive_strength=0.95,
        ),
    }

    objs: list = []

    # =========================================================================
    # 1. QUAD ARTICULATED MAG-LEV DRIVE PODS + QUANTUM HYDRAULIC SUSPENSION
    # =========================================================================
    pod_specs = [
        ("hull_pod_fl", 2.08, 2.42, True),
        ("hull_pod_fr", 2.08, -2.42, True),
        ("hull_pod_rl", -2.22, 2.42, False),
        ("hull_pod_rr", -2.22, -2.42, False),
    ]
    for name, px, py, is_f in pod_specs:
        build_track_pod(name, px, py, is_f, mats, objs)

    # =========================================================================
    # 2. MAIN INTERLOCKING METAMATERIAL HULL CARAPACE
    # =========================================================================
    # Lower armored belly + chassis core
    hull_lower_rings = [
        _rect_ring(-3.55, 1.18, 0.62, 1.28, 0.26),
        _rect_ring(-2.40, 1.48, 0.56, 1.56, 0.22),
        _rect_ring(-0.80, 1.54, 0.54, 1.66, 0.20),
        _rect_ring(0.95, 1.52, 0.56, 1.62, 0.20),
        _rect_ring(2.35, 1.30, 0.58, 1.32, 0.24),
        _rect_ring(3.15, 0.96, 0.62, 0.98, 0.28),
    ]
    objs.append(kit.make_loft("hull_chassis_core", hull_lower_rings, mat=mats["armor_primary"], bevel=0.04))

    # Upper sloped glacis & interlocking dorsal deck plates (layered silhouette!)
    glacis_rings = [
        _oct_ring_z(1.48, -0.25, 2.65, 3.15, 1.48, 0.30),
        _oct_ring_z(1.74, -0.35, 2.15, 2.85, 1.32, 0.32),
        _oct_ring_z(1.86, -0.40, 1.60, 2.40, 1.16, 0.35),
    ]
    objs.append(kit.make_loft("hull_upper_carapace", glacis_rings, mat=mats["armor_light"], bevel=0.03))

    # Central raised nose armor spine + glacis optic slit
    objs.append(kit.make_box("hull_glacis_spine", (1.25, -0.46, 1.28), (2.72, 0.46, 1.58), mat=mats["armor_dark"], bevel=0.035, segs=2))
    objs.append(kit.make_box("hull_glacis_optic_glow", (1.68, -0.26, 1.54), (2.06, 0.26, 1.64), mat=mats["cyan_glow"], bevel=0.01, segs=1))

    # Interlocking left/right shoulder deck armor slabs + glowing accent seams
    for sy in (-1.0, 1.0):
        y0, y1 = sorted((sy * 0.54, sy * 1.28))
        objs.append(kit.make_box(f"hull_deck_slab_f_{int(sy+1)}", (0.75, y0, 1.44), (2.05, y1, 1.68), mat=mats["armor_primary"], bevel=0.028, segs=2))
        objs.append(kit.make_box(f"hull_deck_slab_r_{int(sy+1)}", (-2.65, y0, 1.54), (-1.10, y1, 1.82), mat=mats["armor_primary"], bevel=0.028, segs=2))
        # Subtle glowing cyan energy conduit seam along hull shoulder
        c = kit.make_cylinder_between(
            f"hull_seam_glow_{int(sy+1)}",
            (-1.20, sy * 1.36, 1.58),
            (1.65, sy * 1.24, 1.48),
            0.024,
            0.020,
            segments=8,
            mat=mats["cyan_glow"],
        )
        if c:
            objs.append(c)

    # =========================================================================
    # 3. FRONT ENERGY RAM PLOW BLADES (between front track pods)
    # =========================================================================
    for sy in (-1.0, 1.0):
        # Articulated heavy bumper arm
        arm = kit.make_cylinder_between(
            f"hull_ram_arm_{int(sy+1)}",
            (2.55, sy * 0.85, 0.86),
            (3.48, sy * 0.78, 0.50),
            0.14,
            0.11,
            segments=12,
            mat=mats["dark_metal"],
        )
        if arm:
            objs.append(arm)
        # Sloped armored tooth + glowing cyan energy edge blade
        objs.append(kit.make_box(
            f"hull_ram_base_{int(sy+1)}",
            (3.25, min(sy * 0.54, sy * 1.02), 0.36),
            (3.82, max(sy * 0.54, sy * 1.02), 0.64),
            mat=mats["armor_dark"],
            bevel=0.025,
            segs=2,
        ))
        objs.append(kit.make_box(
            f"hull_ram_blade_glow_{int(sy+1)}",
            (3.62, min(sy * 0.58, sy * 0.98), 0.38),
            (4.06, max(sy * 0.58, sy * 0.98), 0.49),
            mat=mats["cyan_hot"],
            bevel=0.014,
            segs=1,
        ))
    # Central forward sensor chin
    objs.append(kit.make_box("hull_front_chin", (2.85, -0.44, 0.52), (3.42, 0.44, 0.92), mat=mats["gunmetal"], bevel=0.025, segs=2))

    # =========================================================================
    # 4. RECESSED NANITE REPAIR DRONE LAUNCH BAYS (BOTH FLANKS)
    # =========================================================================
    for sy in (-1.0, 1.0):
        # Armored rectangular surround frame
        oy = sy * 1.52
        objs.append(kit.make_box(
            f"hull_bay_frame_top_{int(sy+1)}",
            (-0.62, min(oy, sy * 1.24), 1.32),
            (0.46, max(oy, sy * 1.24), 1.48),
            mat=mats["armor_dark"],
            bevel=0.02,
            segs=1,
        ))
        objs.append(kit.make_box(
            f"hull_bay_frame_bot_{int(sy+1)}",
            (-0.62, min(oy, sy * 1.24), 0.72),
            (0.46, max(oy, sy * 1.24), 0.86),
            mat=mats["armor_dark"],
            bevel=0.02,
            segs=1,
        ))
        # Bright glowing cyan hangar interior backdrop
        objs.append(kit.make_box(
            f"hull_bay_glow_{int(sy+1)}",
            (-0.52, min(sy * 1.46, sy * 1.36), 0.86),
            (0.36, max(sy * 1.46, sy * 1.36), 1.32),
            mat=mats["cyan_hot"],
            bevel=0.01,
            segs=1,
        ))
        # Mini nanite repair drone hovering inside the launch bay!
        dy = sy * 1.56
        objs.append(kit.make_box(f"hull_drone_body_{int(sy+1)}", (-0.18, dy - 0.08, 1.03), (0.08, dy + 0.08, 1.15), mat=mats["armor_light"], bevel=0.018, segs=1))
        objs.append(kit.make_box(f"hull_drone_wings_{int(sy+1)}", (-0.12, dy - 0.16, 1.07), (0.02, dy + 0.16, 1.11), mat=mats["dark_metal"], bevel=0.008, segs=1))

    # =========================================================================
    # 5. REAR QUANTUM FUSION CORE EXHAUSTS (SLEEK CHAMFERED STEALTH NACELLE)
    # =========================================================================
    rear_rings = [
        _rect_ring(-3.92, 0.96, 1.24, 1.72, 0.30),
        _rect_ring(-3.40, 1.26, 1.16, 1.88, 0.26),
        _rect_ring(-2.35, 1.32, 1.14, 1.90, 0.24),
    ]
    objs.append(kit.make_loft("hull_rear_reactor_deck", rear_rings, mat=mats["armor_dark"], bevel=0.035))
    for sy in (-1.0, 1.0):
        # Angled thruster nozzle cowl
        objs.append(kit.make_lathe(
            f"hull_thruster_cowl_{int(sy+1)}",
            [(-4.12, 0.24), (-3.85, 0.32), (-3.35, 0.34)],
            axis_origin=(0.0, sy * 0.68, 1.48),
            axis="X",
            segments=12,
            mat=mats["gunmetal"],
        ))
        # Glowing cyan-blue fusion exhaust core
        objs.append(kit.make_lathe(
            f"hull_thruster_glow_{int(sy+1)}",
            [(-4.16, 0.18), (-3.96, 0.20)],
            axis_origin=(0.0, sy * 0.68, 1.48),
            axis="X",
            segments=12,
            mat=mats["cyan_hot"],
        ))

    # =========================================================================
    # 6. ROTATING FACETED STEALTH TURRET (ALL NAMED `turret_*` / `railgun_*`)
    # =========================================================================
    # Turret ring collar (sits cleanly above hull upper deck Z=1.86)
    objs.append(kit.make_lathe(
        "turret_ring_collar",
        [(1.86, 1.28), (1.92, 1.34), (2.02, 1.30)],
        axis_origin=(-0.22, 0.0, 0.0),
        axis="Z",
        segments=28,
        mat=mats["gunmetal"],
    ))

    # Main swept multi-faceted octagonal stealth turret carapace
    turret_rings = [
        _oct_ring_z(1.96, -0.25, 1.56, 2.02, 1.52, 0.36),
        _oct_ring_z(2.28, -0.22, 1.72, 2.28, 1.66, 0.34),
        _oct_ring_z(2.68, -0.32, 1.40, 2.08, 1.40, 0.36),
        _oct_ring_z(2.94, -0.45, 0.96, 1.72, 1.06, 0.38),
    ]
    objs.append(kit.make_loft("turret_carapace_main", turret_rings, mat=mats["armor_primary"], bevel=0.038))

    # Interlocking angled cheek armor slabs + side reactive pods + glowing seams
    for sy in (-1.0, 1.0):
        # Front cheek faceted plate
        y0, y1 = sorted((sy * 0.72, sy * 1.56))
        objs.append(kit.make_box(f"turret_cheek_slab_{int(sy+1)}", (0.18, y0, 2.18), (1.28, y1, 2.66), mat=mats["armor_light"], bevel=0.035, segs=2))
        # Side bustle auxiliary pod (visible on turret flank in concept)
        ys0, ys1 = sorted((sy * 1.46, sy * 1.78))
        objs.append(kit.make_box(f"turret_side_pod_{int(sy+1)}", (-1.45, ys0, 2.22), (-0.42, ys1, 2.68), mat=mats["armor_dark"], bevel=0.03, segs=2))
        # Diagonal glowing cyan seam on turret flank
        c = kit.make_cylinder_between(
            f"turret_seam_glow_{int(sy+1)}",
            (-0.55, sy * 1.55, 2.48),
            (0.85, sy * 1.44, 2.38),
            0.022,
            0.018,
            segments=8,
            mat=mats["cyan_glow"],
        )
        if c:
            objs.append(c)

    # Sleek tapered rear turret bustle (matches octagonal stealth profile!)
    bustle_rings = [
        _rect_ring(-2.62, 0.88, 2.26, 2.72, 0.30),
        _rect_ring(-2.12, 1.24, 2.18, 2.86, 0.26),
        _rect_ring(-1.45, 1.32, 2.14, 2.88, 0.26),
    ]
    objs.append(kit.make_loft("turret_bustle_block", bustle_rings, mat=mats["armor_dark"], bevel=0.03))
    # Commander cupola (left-rear roof with cyan viewport ring)
    objs.append(kit.make_lathe(
        "turret_cupola_base",
        [(2.92, 0.42), (3.06, 0.38), (3.16, 0.28)],
        axis_origin=(-1.28, 0.52, 0.0),
        axis="Z",
        segments=20,
        mat=mats["armor_light"],
    ))
    objs.append(kit.make_torus_ring("turret_cupola_optic", (-1.28, 0.52, 3.04), 0.36, 0.028, axis="Z", major_seg=24, minor_seg=8, mat=mats["cyan_glow"]))
    # Twin comms antennas on rear bustle
    for k, (ax, ay, ah) in enumerate(((-2.05, 0.72, 0.95), (-1.92, -0.68, 1.12), (-2.18, 0.52, 0.70))):
        ant = kit.make_cylinder_between(f"turret_antenna_{k}", (ax, ay, 2.82), (ax - 0.04, ay, 2.82 + ah), 0.024, 0.010, segments=8, mat=mats["gunmetal"])
        if ant:
            objs.append(ant)

    # =========================================================================
    # 7. ACTIVE QUANTUM SHIELD GENERATOR DOME (TURRET ROOF)
    # =========================================================================
    dome_cx, dome_cy, dome_cz = -0.35, 0.0, 2.94
    # Heavy metallic emitter pedestal ring
    objs.append(kit.make_lathe(
        "turret_shield_pedestal",
        [(2.90, 0.62), (3.00, 0.65), (3.08, 0.56)],
        axis_origin=(dome_cx, dome_cy, 0.0),
        axis="Z",
        segments=24,
        mat=mats["gunmetal"],
    ))
    # Glowing cyan geodesic dome core
    objs.append(kit.make_dome("turret_shield_dome_glow", (dome_cx, dome_cy, dome_cz + 0.08), 0.50, 0.50, 0.46, subdivisions=2, mat=mats["shield_dome"]))
    # Metallic equatorial & meridian emitter ribs wrapping dome so it reads like a geodesic cage
    objs.append(kit.make_torus_ring("turret_shield_ring_base", (dome_cx, dome_cy, dome_cz + 0.11), 0.51, 0.025, axis="Z", major_seg=24, minor_seg=8, mat=mats["cyan_hot"]))
    for ang_deg in (0, 60, 120):
        ang = math.radians(ang_deg)
        pts = []
        for s in range(9):
            phi = math.pi * s / 8.0
            rx = 0.52 * math.cos(phi) * math.cos(ang)
            ry = 0.52 * math.cos(phi) * math.sin(ang)
            rz = 0.48 * math.sin(phi)
            pts.append((dome_cx + rx, dome_cy + ry, dome_cz + 0.08 + rz))
        for k in range(len(pts) - 1):
            rib = kit.make_cylinder_between(f"turret_shield_rib_{ang_deg}_{k}", pts[k], pts[k + 1], 0.015, 0.015, segments=6, mat=mats["dark_metal"])
            if rib:
                objs.append(rib)

    # =========================================================================
    # 8. FLUSH VLS QUANTUM MISSILE SILOS (LEFT & RIGHT TURRET SHOULDERS)
    # =========================================================================
    for sy in (-1.0, 1.0):
        vy0, vy1 = sorted((sy * 0.64, sy * 1.18))
        objs.append(kit.make_box(f"turret_vls_housing_{int(sy+1)}", (-0.05, vy0, 2.74), (0.82, vy1, 2.94), mat=mats["gunmetal"], bevel=0.02, segs=1))
        for m in range(3):
            mx = 0.10 + m * 0.26
            my = sy * 0.91
            objs.append(kit.make_lathe(
                f"turret_vls_cell_{int(sy+1)}_{m}",
                [(2.92, 0.09), (2.97, 0.09)],
                axis_origin=(mx, my, 0.0),
                axis="Z",
                segments=12,
                mat=mats["cyan_hot"],
            ))

    # =========================================================================
    # 9. SINGLE 500mm QUANTUM PARTICLE RAILGUN (`railgun_*`)
    # =========================================================================
    bz = 2.44
    # Heavy armored mantlet shroud + barrel root collar
    objs.append(kit.make_box("railgun_mantlet", (1.10, -0.58, 2.08), (1.98, 0.58, 2.82), mat=mats["armor_dark"], bevel=0.04, segs=2))
    objs.append(kit.make_lathe(
        "railgun_breech_collar",
        [(1.82, 0.38), (2.18, 0.35), (2.34, 0.30)],
        axis_origin=(0.0, 0.0, bz),
        axis="X",
        segments=24,
        mat=mats["gunmetal"],
    ))

    # Twin parallel armored upper & lower electromagnetic rails (creating authentic glowing plasma slot!)
    objs.append(kit.make_box("railgun_rail_upper", (2.05, -0.22, bz + 0.09), (5.05, 0.22, bz + 0.25), mat=mats["armor_light"], bevel=0.025, segs=2))
    objs.append(kit.make_box("railgun_rail_lower", (2.05, -0.22, bz - 0.25), (5.05, 0.22, bz - 0.09), mat=mats["armor_light"], bevel=0.025, segs=2))
    # Rear dark armored jacket wrapping side rails
    objs.append(kit.make_box("railgun_jacket_mid", (2.20, -0.25, bz - 0.14), (3.55, 0.25, bz + 0.14), mat=mats["gunmetal"], bevel=0.02, segs=1))

    # Intense luminous cyan plasma accelerator core running straight down the split rails!
    objs.append(kit.make_box("railgun_plasma_core", (2.15, -0.15, bz - 0.09), (5.38, 0.15, bz + 0.09), mat=mats["cyan_hot"], bevel=0.015, segs=1))

    # 5 Sculpted Electromagnetic Accelerator Rings wrapping the barrel!
    for i, rx in enumerate((2.42, 2.74, 3.06, 3.38, 3.70)):
        r_maj = 0.33 - i * 0.010
        objs.append(kit.make_torus_ring(f"railgun_coil_armor_{i}", (rx, 0.0, bz), r_maj, 0.052, axis="X", major_seg=28, minor_seg=10, mat=mats["gunmetal"]))
        objs.append(kit.make_torus_ring(f"railgun_coil_glow_{i}", (rx + 0.04, 0.0, bz), r_maj - 0.01, 0.026, axis="X", major_seg=28, minor_seg=8, mat=mats["cyan_glow"]))

    # Heavy chamfered muzzle brake shroud with glowing side exhaust slots + luminous bore
    objs.append(kit.make_box("railgun_muzzle_top", (4.72, -0.28, bz + 0.11), (5.52, 0.28, bz + 0.29), mat=mats["armor_primary"], bevel=0.028, segs=2))
    objs.append(kit.make_box("railgun_muzzle_bot", (4.72, -0.28, bz - 0.29), (5.52, 0.28, bz - 0.11), mat=mats["armor_primary"], bevel=0.028, segs=2))
    for sy in (-1.0, 1.0):
        y0, y1 = sorted((sy * 0.16, sy * 0.29))
        objs.append(kit.make_box(f"railgun_muzzle_side_f_{int(sy+1)}", (5.32, y0, bz - 0.24), (5.52, y1, bz + 0.24), mat=mats["armor_primary"], bevel=0.02, segs=1))
        objs.append(kit.make_box(f"railgun_muzzle_side_r_{int(sy+1)}", (4.72, y0, bz - 0.24), (4.92, y1, bz + 0.24), mat=mats["armor_primary"], bevel=0.02, segs=1))
        # Muzzle recoil slot dividers
        for sx in (5.04, 5.18):
            objs.append(kit.make_box(f"railgun_muzzle_rib_{int(sy+1)}_{int(sx*100)}", (sx - 0.03, y0, bz - 0.18), (sx + 0.03, y1, bz + 0.18), mat=mats["dark_metal"], bevel=0.008, segs=1))
    # Bright glowing bore ring at tip
    objs.append(kit.make_torus_ring("railgun_muzzle_bore_glow", (5.50, 0.0, bz), 0.14, 0.038, axis="X", major_seg=24, minor_seg=8, mat=mats["cyan_hot"]))

    print(f"[behemoth] Built {len(objs)} parametric Blender meshes", flush=True)
    bake_dir = OUT_ROOT / "baked"
    baked = kit.smart_uv_and_bake_pbr(objs, bake_dir, tex_size=tex_size, glb_name="behemoth_t3000.glb")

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
            "--target-length", "9.6",
            "--mm", "200",
            "--tex-size", str(tex_size),
            "--turret-y-frac", "0.53",
            "--emissive-strength", "8.5",
        ]
        print("[behemoth] Compiling VXM2:", " ".join(cmd), flush=True)
        subprocess.run(cmd, check=True)
        baked["studio_dir"] = studio_dir

    return baked


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--tex-size", type=int, default=1024)
    ap.add_argument("--no-compile", action="store_true")
    args = ap.parse_args()
    build_behemoth(tex_size=args.tex_size, run_compile=not args.no_compile)


if __name__ == "__main__":
    main()
