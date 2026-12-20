"""Build T-3000 "NIMBUS" — Experimental Droplet-Siege Tank (AAA PBR VXM2 Showcase).

Faithful organic Catmull-Clark Subsurf + precision mechanical reconstruction of `01_nimbus.jpg`:
- Clean horizontal turret bearing plane at `Z_SPLIT = 1.82` (0 hull/turret cross-bleed)
- Calibrated satin liquid-titanium silver-blue metamaterial palette (`sRGB -> Linear` exact,
  zero negative `BrightContrast` dark-navy corruption!)
- Quad fluidic mag-lev pods with crescent-arch Subsurf upper cowls (leaving lower tracks & 7 discrete
  glowing cyan mag-lev stator pads cleanly visible!), glowing cyan aero leading-edge splitter lips,
  sculpted outer flank hub blisters, and twin-ribbed articulated swing-arms
- Compound-curved Manta-droplet central hull carapace with Boolean-recessed cyan contour grooves,
  streamlined upper glacis sensor blisters, recessed lower intake louvers, Boolean-carved flank
  Nanite Drone Launch Bays (with docked quad-drone), and rear twin Quantum Fusion thruster nacelles
- Swept stingray-droplet turret carapace tapering to a sharp aerodynamic tail spine, with Boolean-recessed
  cheek quantum grooves, 4-slat glowing rear cheek radiator gills, 3 flush circular VLS missile silos
  per side with pointed warheads, true Goldberg hexagonal geodesic Quantum Forcefield Dome, and
  faired teardrop mantlet + pre-accelerator coil chamber + 4-ring 550mm Quantum Railgun.

Usage:
    D:/rts-vox-tools/venv/Scripts/python.exe scripts/aaa_nimbus_t3000.py [--tex-size 1024|2048]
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
OUT_ROOT = Path("D:/rts-vox-aaa-20261219/nimbus")
Z_SPLIT = 1.82  # Exact hull (< 1.82) / rotating turret (>= 1.82) bearing plane in Blender Z (GLB Y)


def _crescent_arch_ring_x(
    x: float,
    cy: float,
    z_base: float,
    z_crown: float,
    hw_outer: float,
    hw_inner: float,
    arch_lift: float,
) -> list[tuple[float, float, float]]:
    """12-point inverted-U crescent fender cross-section wrapping OVER the track without hiding lower wheels/stators."""
    z_mid = 0.5 * (z_base + z_crown)
    z_under = z_base + arch_lift
    return [
        (x, cy - hw_outer, z_base),
        (x, cy - hw_outer * 1.03, z_mid),
        (x, cy - hw_outer * 0.76, z_crown * 0.94 + z_base * 0.06),
        (x, cy, z_crown),
        (x, cy + hw_outer * 0.76, z_crown * 0.94 + z_base * 0.06),
        (x, cy + hw_outer * 1.03, z_mid),
        (x, cy + hw_outer, z_base),
        (x, cy + hw_inner, z_base + 0.04),
        (x, cy + hw_inner * 0.85, z_under * 0.85 + z_crown * 0.15),
        (x, cy, z_under * 0.65 + z_crown * 0.35),
        (x, cy - hw_inner * 0.85, z_under * 0.85 + z_crown * 0.15),
        (x, cy - hw_inner, z_base + 0.04),
    ]


def _droplet_ring_z(
    z: float,
    cx: float,
    rx_fwd: float,
    rx_aft: float,
    ry: float,
    tail_pinch: float = 0.78,
    segs: int = 28,
) -> list[tuple[float, float, float]]:
    """Smooth aerodynamic Manta/stingray droplet horizontal cross-section (wide rounded front, sharp swept tail)."""
    ring = []
    for i in range(segs):
        ang = 2.0 * math.pi * i / segs
        ca = math.cos(ang)
        sa = math.sin(ang)
        if ca >= 0.0:
            # Slightly fuller rounded nose shoulders
            x = cx + rx_fwd * (ca ** 0.92)
            y = ry * sa * (0.94 + 0.06 * (1.0 - ca))
        else:
            t = -ca  # 0..1 toward tail
            x = cx - rx_aft * t
            pinch = max(0.08, 1.0 - tail_pinch * (t ** 1.55))
            y = ry * sa * pinch
        ring.append((x, y, z))
    return ring


def build_fluidic_pod(prefix: str, cx: float, cy: float, is_front: bool, mats: dict, objs: list) -> None:
    """Build one sculpted fluidic mag-lev pod (crescent cowl + aero splitter + flank blister + lower track/stators)."""
    side = 1.0 if cy >= 0.0 else -1.0
    half_len = 1.54
    half_w = 0.52

    # 1. Lower sculpted dark track loop (`z = 0.03..0.68`) visible underneath the fluidic fender arch!
    track_pts_xz = [
        (cx - half_len + 0.42, 0.03),
        (cx + half_len - 0.42, 0.03),
        (cx + half_len - 0.06, 0.32),
        (cx + half_len - 0.24, 0.66),
        (cx - half_len + 0.24, 0.66),
        (cx - half_len + 0.06, 0.32),
    ]
    objs.append(
        kit.make_prism_y(
            f"{prefix}_track_belt",
            track_pts_xz,
            cy - half_w * 0.84,
            cy + half_w * 0.84,
            mat=mats["track_rubber"],
            bevel=0.022,
        )
    )
    # Recessed dark graphite stator frame + drive drums inside track loop
    objs.append(
        kit.make_box(
            f"{prefix}_stator_frame",
            (cx - 0.98, cy - half_w * 0.90, 0.16),
            (cx + 0.98, cy + half_w * 0.90, 0.46),
            mat=mats["graphite_mech"],
            bevel=0.016,
        )
    )
    for idx_d, dx_d in enumerate((-0.96, -0.32, 0.32, 0.96)):
        objs.append(
            kit.make_lathe(
                f"{prefix}_roller_{idx_d}",
                [(-half_w * 0.93, 0.17), (half_w * 0.93, 0.17)],
                axis_origin=(cx + dx_d, cy, 0.28),
                axis="Y",
                segments=16,
                mat=mats["carapace_slate"],
            )
        )

    # Individual matte rubber tread shoes + 7 discrete glowing cyan mag-lev stator pads along lower track!
    for i in range(8):
        tx = cx - 1.00 + 2.00 * i / 7.0
        objs.append(
            kit.make_box(
                f"{prefix}_tread_pad_{i}",
                (tx - 0.08, cy - half_w * 0.88, 0.00),
                (tx + 0.08, cy + half_w * 0.88, 0.055),
                mat=mats["track_rubber"],
                bevel=0.010,
            )
        )
    for i in range(7):
        tx = cx - 0.90 + 1.80 * i / 6.0
        objs.append(
            kit.make_box(
                f"{prefix}_maglev_stator_{i}",
                (tx - 0.085, cy - half_w * 0.92, 0.09),
                (tx + 0.085, cy + half_w * 0.92, 0.165),
                mat=mats["cyan_core" if i % 2 == 1 else "cyan_deep"],
                bevel=0.006,
            )
        )
    # Curved front/rear lower mag-lev stator pads
    for sx in (-1.0, 1.0):
        for k, (ox, oz) in enumerate(((1.12, 0.16), (1.28, 0.28))):
            p_pad = kit.make_oriented_box(
                f"{prefix}_maglev_end_{int(sx+1)}_{k}",
                (cx + sx * (ox - 0.06), cy, oz - 0.03),
                (cx + sx * (ox + 0.06), cy, oz + 0.04),
                width=half_w * 1.82,
                height=0.048,
                mat=mats["cyan_deep"],
                bevel=0.006,
                up_hint=(-sx * 0.65, 0.0, 0.75),
            )
            if p_pad:
                objs.append(p_pad)

    # 2. Sleek Crescent-Arch Fluidic Fender Cowl (`Subsurf = 2`) with deeper arch reveal + exposed mechanical hub!
    cowl_rings = [
        _crescent_arch_ring_x(cx - half_len - 0.06, cy, 0.44, 0.76, half_w * 0.66, half_w * 0.46, 0.18),
        _crescent_arch_ring_x(cx - half_len + 0.34, cy, 0.44, 1.14, half_w * 1.08, half_w * 0.80, 0.44),
        _crescent_arch_ring_x(cx - 0.15, cy, 0.48, 1.28, half_w * 1.16, half_w * 0.84, 0.56),
        _crescent_arch_ring_x(cx + 0.42, cy, 0.46, 1.22, half_w * 1.14, half_w * 0.82, 0.52),
        _crescent_arch_ring_x(cx + half_len - 0.26, cy, 0.38, 0.98, half_w * 1.00, half_w * 0.74, 0.34),
        _crescent_arch_ring_x(cx + half_len + 0.14, cy, 0.32, 0.56, half_w * 0.68, half_w * 0.48, 0.12),
    ]
    cowl_obj = kit.make_loft(f"{prefix}_fluidic_cowl", cowl_rings, mat=mats["carapace_silver"], subsurf=2)

    # Carve a deep, clean, continuous dorsal contour channel along the pod crown (5 smooth segments -> no kinks!)
    arc_pts = [
        (cx - 0.92, cy, 1.04),
        (cx - 0.48, cy, 1.17),
        (cx - 0.02, cy, 1.23),
        (cx + 0.44, cy, 1.18),
        (cx + 0.86, cy, 1.02),
    ]
    for k in range(len(arc_pts) - 1):
        d_cut = kit.make_oriented_box(
            f"{prefix}_dorsal_cut_{k}",
            arc_pts[k],
            arc_pts[k + 1],
            width=0.072,
            height=0.11,
            mat=mats["graphite_mech"],
            bevel=0.006,
        )
        if d_cut:
            kit.boolean_cut(cowl_obj, d_cut, delete_cutter=True)
    objs.append(cowl_obj)

    # Dark carbon-composite channel liner + recessed continuous cyan filament seated INSIDE the channel!
    for k in range(len(arc_pts) - 1):
        p0 = (arc_pts[k][0], arc_pts[k][1], arc_pts[k][2] + 0.014)
        p1 = (arc_pts[k + 1][0], arc_pts[k + 1][1], arc_pts[k + 1][2] + 0.014)
        d_fil = kit.make_oriented_box(
            f"{prefix}_dorsal_glow_{k}",
            p0,
            p1,
            width=0.032,
            height=0.030,
            mat=mats["cyan_core"],
            bevel=0.004,
        )
        if d_fil:
            objs.append(d_fil)

    # Sleek faction team-color livery panel sweeping along the outer shoulder of each fluidic pod!
    team_arc = [
        (cx - 0.62, cy + side * (half_w * 0.86), 1.00),
        (cx + 0.02, cy + side * (half_w * 0.94), 1.07),
        (cx + 0.58, cy + side * (half_w * 0.84), 0.98),
    ]
    for k in range(len(team_arc) - 1):
        t_seg = kit.make_oriented_box(
            f"{prefix}_team_pod_band_{k}",
            team_arc[k],
            team_arc[k + 1],
            width=0.22,
            height=0.08,
            mat=mats["carapace_team"],
            bevel=0.012,
            up_hint=(0.0, side * 0.65, 0.76),
        )
        if t_seg:
            objs.append(t_seg)

    # 3. Signature Glowing Cyan Aero Leading-Edge Splitter Lip wrapping pod nose (`01_nimbus.jpg`!)
    lip_pts = [
        (cx + half_len - 0.24, cy - half_w * 0.84),
        (cx + half_len + 0.16, cy - half_w * 0.54),
        (cx + half_len + 0.26, cy),
        (cx + half_len + 0.16, cy + half_w * 0.54),
        (cx + half_len - 0.24, cy + half_w * 0.84),
    ]
    objs.append(
        kit.make_prism_z(
            f"{prefix}_aero_splitter_base",
            lip_pts,
            0.30,
            0.41,
            top_inset=0.10,
            mat=mats["carapace_slate"],
            bevel=0.016,
        )
    )
    objs.append(
        kit.make_prism_z(
            f"{prefix}_aero_splitter_glow",
            [
                (cx + half_len - 0.14, cy - half_w * 0.74),
                (cx + half_len + 0.20, cy - half_w * 0.48),
                (cx + half_len + 0.30, cy),
                (cx + half_len + 0.20, cy + half_w * 0.48),
                (cx + half_len - 0.14, cy + half_w * 0.74),
            ],
            0.325,
            0.385,
            top_inset=0.06,
            mat=mats["cyan_core"],
            bevel=0.008,
        )
    )

    # 4. Sculpted Deep Arch Mechanical Hub + Stepped Drive Rotor + Crisp Cyan Arch Contour (`01_nimbus.jpg`!)
    by_in = cy + side * (half_w * 0.90)
    by_out = cy + side * (half_w * 1.18)
    # Recessed dark carbon-composite wheel-arch bezel framing the exposed mechanical drive hub
    objs.append(
        kit.make_lathe(
            f"{prefix}_arch_hub_housing",
            [
                (min(by_in, by_out - side * 0.04), 0.36),
                (max(by_in, by_out - side * 0.04), 0.34),
            ],
            axis_origin=(cx, 0.0, 0.56),
            axis="Y",
            segments=24,
            mat=mats["graphite_mech"],
        )
    )
    # Machined titanium central drive hub rotor + optical sensor center cap
    objs.append(
        kit.make_lathe(
            f"{prefix}_arch_hub_rotor",
            [
                (min(by_in + side * 0.04, by_out + side * 0.03), 0.22),
                (max(by_in + side * 0.04, by_out + side * 0.03), 0.16),
            ],
            axis_origin=(cx, 0.0, 0.56),
            axis="Y",
            segments=20,
            mat=mats["steel_machined"],
        )
    )
    objs.append(
        kit.make_torus_ring(
            f"{prefix}_arch_hub_glow",
            (cx, by_out - side * 0.02, 0.56),
            0.27,
            0.022,
            axis="Y",
            major_seg=24,
            minor_seg=8,
            mat=mats["cyan_core"],
        )
    )
    # Sleek flanking dark anodized aero fairings fore/aft of the mechanical hub
    for sx_f, (xa, xb) in enumerate(((-0.98, -0.34), (0.34, 0.98))):
        objs.append(
            kit.make_box(
                f"{prefix}_flank_fairing_{sx_f}",
                (cx + xa, min(by_in, by_out - side * 0.03), 0.50),
                (cx + xb, max(by_in, by_out - side * 0.03), 0.78),
                mat=mats["carapace_slate"],
                bevel=0.022,
            )
        )
    # Crisp glowing cyan lower arch contour bar framing the track well
    objs.append(
        kit.make_box(
            f"{prefix}_arch_contour_glow",
            (cx - 0.88, min(by_in + side * 0.04, by_out - side * 0.01), 0.45),
            (cx + 0.88, max(by_in + side * 0.04, by_out - side * 0.01), 0.50),
            mat=mats["cyan_deep"],
            bevel=0.006,
        )
    )

    # 5. Articulated Streamlined Swing-Arm Struts linking pod to central droplet hull
    hx = 0.98 if is_front else -1.08
    hy_hull = side * 1.32
    hy_pod = cy - side * (half_w * 0.92)
    objs.append(
        kit.make_lathe(
            f"{prefix}_hull_socket",
            [(-0.26, 0.22), (0.26, 0.22)],
            axis_origin=(hx, hy_hull, 0.88),
            axis="X",
            segments=16,
            mat=mats["graphite_mech"],
        )
    )
    arm_main = kit.make_oriented_box(
        f"{prefix}_swing_arm",
        (hx, hy_hull, 0.88),
        (cx - (0.18 if is_front else -0.18), hy_pod, 0.76),
        width=0.38,
        height=0.22,
        mat=mats["graphite_mech"],
        bevel=0.022,
    )
    if arm_main:
        objs.append(arm_main)
    arm_glow = kit.make_oriented_box(
        f"{prefix}_swing_conduit",
        (hx, hy_hull, 0.99),
        (cx - (0.18 if is_front else -0.18), hy_pod, 0.87),
        width=0.07,
        height=0.045,
        mat=mats["cyan_deep"],
        bevel=0.006,
    )
    if arm_glow:
        objs.append(arm_glow)


def build_nimbus(tex_size: int = 1024, run_compile: bool = True) -> dict:
    kit.reset_scene()

    albedo_nimbus = TEX_DIR / "nimbus_carapace_albedo.jpg"
    albedo_track = TEX_DIR / "track_tread_albedo.jpg"
    reg_cache = OUT_ROOT / "baked" / "_reg_cache"

    mats = {
        # High-sheen satin liquid-titanium carapace (radically sleeker & more metallic than Behemoth's battle steel!)
        "carapace_silver": kit.make_pbr_material(
            "carapace_silver",
            albedo_path=albedo_nimbus,
            reg_cache_dir=reg_cache,
            base_srgb=(0.64, 0.70, 0.78),
            metallic=0.84,
            roughness=0.22,
            tex_scale=0.38,
            albedo_contrast=0.62,
            texture_blend=0.72,
            edge_wear=0.14,
            edge_srgb=(0.86, 0.90, 0.96),
            cavity_darken=0.34,
            bump_strength=0.42,
            bump_distance=0.010,
        ),
        # Darker anodized aerospace titanium for dorsal spine, secondary shells & turret trim
        "carapace_slate": kit.make_pbr_material(
            "carapace_slate",
            albedo_path=albedo_nimbus,
            reg_cache_dir=reg_cache,
            base_srgb=(0.30, 0.36, 0.45),
            metallic=0.76,
            roughness=0.28,
            tex_scale=0.44,
            albedo_contrast=0.58,
            texture_blend=0.68,
            edge_wear=0.12,
            edge_srgb=(0.70, 0.76, 0.84),
            cavity_darken=0.36,
            bump_strength=0.40,
            bump_distance=0.010,
        ),
        # Faction-tinted metallic livery panels (name contains 'team' -> VXM2 TEAM_TINT_FLAG=1!)
        "carapace_team": kit.make_pbr_material(
            "carapace_team",
            albedo_path=albedo_nimbus,
            reg_cache_dir=reg_cache,
            base_srgb=(0.82, 0.86, 0.90),
            metallic=0.56,
            roughness=0.26,
            tex_scale=0.44,
            albedo_contrast=0.48,
            texture_blend=0.48,
            edge_wear=0.10,
            edge_srgb=(0.92, 0.95, 0.98),
            cavity_darken=0.26,
            bump_strength=0.32,
            bump_distance=0.008,
        ),
        # Matte dark carbon-composite in shoulder cutouts, bays & mechanical frames (high contrast vs liquid titanium!)
        "graphite_mech": kit.make_pbr_material(
            "graphite_mech",
            albedo_path=albedo_nimbus,
            reg_cache_dir=reg_cache,
            base_srgb=(0.09, 0.11, 0.14),
            metallic=0.14,
            roughness=0.68,
            tex_scale=0.58,
            albedo_contrast=0.50,
            texture_blend=0.52,
            edge_wear=0.06,
            cavity_darken=0.32,
            bump_strength=0.34,
        ),
        # Glossy dark optical glass for recessed sensor blisters & visor slits
        "optic_glass": kit.make_pbr_material(
            "optic_glass",
            base_srgb=(0.04, 0.09, 0.16),
            metallic=0.12,
            roughness=0.08,
            edge_wear=0.0,
            bump_strength=0.0,
        ),
        "steel_machined": kit.make_pbr_material(
            "steel_machined",
            albedo_path=albedo_nimbus,
            reg_cache_dir=reg_cache,
            base_srgb=(0.72, 0.77, 0.83),
            metallic=0.94,
            roughness=0.18,
            tex_scale=0.60,
            albedo_contrast=0.44,
            texture_blend=0.52,
            edge_wear=0.08,
            cavity_darken=0.20,
            bump_strength=0.24,
        ),
        "track_rubber": kit.make_pbr_material(
            "track_rubber",
            albedo_path=albedo_track,
            reg_cache_dir=reg_cache,
            base_srgb=(0.10, 0.11, 0.12),
            metallic=0.02,
            roughness=0.88,
            tex_scale=1.15,
            albedo_contrast=0.62,
            texture_blend=0.70,
            edge_wear=0.03,
            cavity_darken=0.36,
            bump_strength=0.54,
            bump_distance=0.014,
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

    objs: list = []

    # =========================================================================
    # 1. QUAD FLUIDIC MAG-LEV PODS (Z <= 1.28 < Z_SPLIT)
    # =========================================================================
    for name, px, py, is_f in (
        ("hull_pod_fl", 1.94, 2.24, True),
        ("hull_pod_fr", 1.94, -2.24, True),
        ("hull_pod_rl", -2.12, 2.20, False),
        ("hull_pod_rr", -2.12, -2.20, False),
    ):
        build_fluidic_pod(name, px, py, is_f, mats, objs)

    # =========================================================================
    # 2. COMPOUND-CURVED MANTA-DROPLET HULL CARAPACE (STRICTLY Z <= 1.815)
    # =========================================================================
    hull_rings = [
        _droplet_ring_z(0.50, 0.08, 2.35, 2.95, 1.18, tail_pinch=0.76),
        _droplet_ring_z(0.88, 0.12, 3.05, 3.55, 1.66, tail_pinch=0.74),
        _droplet_ring_z(1.32, 0.00, 2.68, 3.45, 1.62, tail_pinch=0.76),
        _droplet_ring_z(1.62, -0.14, 1.92, 2.85, 1.28, tail_pinch=0.78),
        _droplet_ring_z(1.79, -0.22, 1.30, 2.05, 0.96, tail_pinch=0.80),
    ]
    hull_body = kit.make_loft("hull_droplet_carapace", hull_rings, mat=mats["carapace_silver"], subsurf=2)

    # Boolean-carve Flank Nanite Drone Launch Bays + Recessed Shoulder Quantum Seam Grooves!
    # Note: Catmull-Clark Subsurf pulls the nose cage inward by ~9%, so groove points hug the true subdivided surface!
    for sy in (-1.0, 1.0):
        # Swept almond-shaped Nanite Drone Bay recess (`x = -1.08..0.14, z = 0.98..1.44`)
        bay_cut = kit.make_prism_y(
            f"hull_drone_bay_cut_{int(sy+1)}",
            [
                (-1.08, 1.08),
                (-0.78, 0.98),
                (0.14, 1.02),
                (-0.10, 1.42),
                (-0.88, 1.40),
            ],
            min(sy * 1.14, sy * 1.72),
            max(sy * 1.14, sy * 1.72),
            mat=mats["graphite_mech"],
            bevel=0.015,
        )
        kit.boolean_cut(hull_body, bay_cut, delete_cutter=True)

        # Boolean-carve sleek recessed S-contour groove hugging the true Subsurf nose & upper shoulder!
        groove_pts = [
            (2.54, sy * 0.42, 0.98),
            (1.94, sy * 1.04, 1.28),
            (0.98, sy * 1.38, 1.42),
        ]
        for k in range(len(groove_pts) - 1):
            g_cut = kit.make_oriented_box(
                f"hull_seam_cut_{int(sy+1)}_{k}",
                groove_pts[k],
                groove_pts[k + 1],
                width=0.14,
                height=0.09,
                mat=mats["graphite_mech"],
                bevel=0.008,
            )
            if g_cut:
                kit.boolean_cut(hull_body, g_cut, delete_cutter=True)

    objs.append(hull_body)

    # Central sculpted dorsal armor spine + matte carbon shoulder cutouts (`01_nimbus.jpg`!)
    glacis_inset_rings = [
        _droplet_ring_z(1.42, 0.85, 1.44, 0.96, 0.72, tail_pinch=0.45, segs=20),
        _droplet_ring_z(1.63, 0.65, 1.14, 0.86, 0.56, tail_pinch=0.45, segs=20),
    ]
    objs.append(kit.make_loft("hull_glacis_panel", glacis_inset_rings, mat=mats["carapace_slate"], subsurf=1))

    # Central raised armored spine crest tapering down the droplet nose + optical glass nose slit
    objs.append(
        kit.make_prism_y(
            "hull_dorsal_spine_crest",
            [
                (0.55, 1.66),
                (1.75, 1.54),
                (2.74, 1.06),
                (2.60, 0.94),
                (1.62, 1.38),
                (0.55, 1.48),
            ],
            -0.24,
            0.24,
            end_inset=0.22,
            mat=mats["graphite_mech"],
            bevel=0.018,
        )
    )
    objs.append(
        kit.make_prism_y(
            "hull_nose_optic_glass",
            [(2.08, 1.38), (2.56, 1.14), (2.48, 1.08), (2.02, 1.32)],
            -0.16,
            0.16,
            end_inset=0.10,
            mat=mats["optic_glass"],
            bevel=0.008,
        )
    )

    for sy in (-1.0, 1.0):
        # Characteristic matte carbon-composite mechanical shoulder cutout pocket (`01_nimbus.jpg`!)
        sh_cut_liner = kit.make_oriented_box(
            f"hull_shoulder_recess_{int(sy+1)}",
            (2.20, sy * 0.78, 1.24),
            (0.92, sy * 1.36, 1.48),
            width=0.26,
            height=0.14,
            mat=mats["graphite_mech"],
            bevel=0.016,
            up_hint=(0.15, sy * 0.35, 0.92),
        )
        if sh_cut_liner:
            objs.append(sh_cut_liner)

        # Smooth 4-point continuous recessed cyan shoulder contour filament (no abrupt jagged breaks!)
        fil_pts = [
            (2.50, sy * 0.41, 0.97),
            (2.14, sy * 0.80, 1.18),
            (1.64, sy * 1.16, 1.34),
            (1.00, sy * 1.35, 1.41),
        ]
        for k in range(len(fil_pts) - 1):
            f_seg = kit.make_oriented_box(
                f"hull_seam_fil_{int(sy+1)}_{k}",
                fil_pts[k],
                fil_pts[k + 1],
                width=0.036,
                height=0.036,
                mat=mats["cyan_core"],
                bevel=0.004,
            )
            if f_seg:
                objs.append(f_seg)

        # Upper glacis streamlined teardrop sensor blister + optical glass lens + glowing optic core
        sx_b, sy_b, sz_b = 1.48, sy * 0.84, 1.38
        objs.append(
            kit.make_lathe(
                f"hull_sensor_pod_{int(sy+1)}",
                [(-0.26, 0.06), (-0.08, 0.135), (0.16, 0.115), (0.24, 0.075)],
                axis_origin=(sx_b, sy_b, sz_b),
                axis="X",
                segments=16,
                mat=mats["graphite_mech"],
            )
        )
        objs.append(
            kit.make_lathe(
                f"hull_sensor_glass_{int(sy+1)}",
                [(0.14, 0.085), (0.23, 0.068)],
                axis_origin=(sx_b, sy_b, sz_b),
                axis="X",
                segments=14,
                mat=mats["optic_glass"],
            )
        )
        objs.append(
            kit.make_lathe(
                f"hull_sensor_eye_{int(sy+1)}",
                [(0.20, 0.052), (0.265, 0.042)],
                axis_origin=(sx_b, sy_b, sz_b),
                axis="X",
                segments=14,
                mat=mats["cyan_core"],
            )
        )

        # Lower forward flank recessed louver vents (`x = 0.35..0.85, z = 0.72..0.90`)
        objs.append(
            kit.make_box(
                f"hull_intake_bezel_{int(sy+1)}",
                (0.32, min(sy * 1.40, sy * 1.54), 0.72),
                (0.86, max(sy * 1.40, sy * 1.54), 0.92),
                mat=mats["graphite_mech"],
                bevel=0.012,
            )
        )
        for lv in range(3):
            lz = 0.755 + lv * 0.052
            objs.append(
                kit.make_box(
                    f"hull_intake_slat_{int(sy+1)}_{lv}",
                    (0.40, min(sy * 1.46, sy * 1.555), lz),
                    (0.78, max(sy * 1.46, sy * 1.555), lz + 0.022),
                    mat=mats["cyan_deep"],
                    bevel=0.003,
                )
            )

        # Flank Nanite Drone Launch Bay interior + docked sleek quad-rotor repair drone!
        objs.append(
            kit.make_box(
                f"hull_bay_back_{int(sy+1)}",
                (-0.92, min(sy * 1.15, sy * 1.22), 1.03),
                (-0.02, max(sy * 1.15, sy * 1.22), 1.37),
                mat=mats["cyan_deep"],
                bevel=0.006,
            )
        )
        objs.append(
            kit.make_box(
                f"hull_bay_core_{int(sy+1)}",
                (-0.78, min(sy * 1.20, sy * 1.25), 1.16),
                (-0.14, max(sy * 1.20, sy * 1.25), 1.24),
                mat=mats["cyan_core"],
                bevel=0.004,
            )
        )
        # Miniature streamlined Nanite Drone inside bay
        objs.append(
            kit.make_lathe(
                f"hull_drone_disc_{int(sy+1)}",
                [(1.15, 0.14), (1.22, 0.17), (1.27, 0.09)],
                axis_origin=(-0.45, sy * 1.38, 0.0),
                axis="Z",
                segments=14,
                mat=mats["steel_machined"],
            )
        )
        objs.append(
            kit.make_torus_ring(
                f"hull_drone_ring_{int(sy+1)}",
                (-0.45, sy * 1.38, 1.20),
                0.15,
                0.016,
                axis="Z",
                major_seg=16,
                minor_seg=6,
                mat=mats["cyan_core"],
            )
        )

    # Streamlined Tucked Rear Quantum Fusion Core Exhaust Cowls (`x = -3.18..-2.28`, hollowed with blazing open fusion cores!)
    for sy in (-1.0, 1.0):
        ey = sy * 0.40
        ez = 1.02
        nacelle = kit.make_lathe(
            f"hull_exhaust_nacelle_{int(sy+1)}",
            [(-3.16, 0.19), (-3.06, 0.225), (-2.68, 0.245), (-2.25, 0.20)],
            axis_origin=(0.0, ey, ez),
            axis="X",
            segments=22,
            mat=mats["graphite_mech"],
        )
        nac_cut = kit.make_lathe(
            f"hull_exhaust_cut_{int(sy+1)}",
            [(-3.24, 0.16), (-2.96, 0.145)],
            axis_origin=(0.0, ey, ez),
            axis="X",
            segments=18,
            mat=mats["graphite_mech"],
        )
        kit.boolean_cut(nacelle, nac_cut, delete_cutter=True)
        objs.append(nacelle)
        objs.append(
            kit.make_lathe(
                f"hull_exhaust_deep_{int(sy+1)}",
                [(-3.15, 0.152), (-2.98, 0.14)],
                axis_origin=(0.0, ey, ez),
                axis="X",
                segments=18,
                mat=mats["cyan_deep"],
            )
        )
        objs.append(
            kit.make_lathe(
                f"hull_exhaust_core_{int(sy+1)}",
                [(-3.18, 0.095), (-3.02, 0.11)],
                axis_origin=(0.0, ey, ez),
                axis="X",
                segments=16,
                mat=mats["cyan_core"],
            )
        )

    # =========================================================================
    # 2B. INTERNAL STRUCTURAL RIBS, REACTOR CORE & HULL BEARING WELL (Z <= 1.815)
    # =========================================================================
    for b_idx, bx in enumerate((-1.65, -0.45, 0.80)):
        objs.append(
            kit.make_box(
                f"hull_internal_bulkhead_{b_idx}",
                (bx - 0.07, -0.88, 0.62),
                (bx + 0.07, 0.88, 1.48),
                mat=mats["graphite_mech"],
                bevel=0.010,
            )
        )
    for sy_p in (-1.0, 1.0):
        c_pipe = kit.make_cylinder_between(
            f"hull_internal_conduit_{int(sy_p+1)}",
            (-2.35, sy_p * 0.36, 1.06),
            (0.65, sy_p * 0.36, 1.06),
            0.085,
            0.085,
            segments=10,
            mat=mats["steel_machined"],
        )
        if c_pipe:
            objs.append(c_pipe)
    objs.append(
        kit.make_lathe(
            "hull_internal_quantum_core",
            [(0.72, 0.40), (1.42, 0.40)],
            axis_origin=(-0.18, 0.0, 0.0),
            axis="Z",
            segments=16,
            mat=mats["carapace_slate"],
        )
    )
    # Dark carbon-composite hull bearing well collar meeting turret neck ring cleanly
    objs.append(
        kit.make_lathe(
            "hull_turret_neck_well",
            [(1.68, 1.32), (1.76, 1.26), (1.815, 1.18)],
            axis_origin=(-0.18, 0.0, 0.0),
            axis="Z",
            segments=28,
            mat=mats["graphite_mech"],
        )
    )

    # =========================================================================
    # 3. STINGRAY-DROPLET TURRET CARAPACE (STRICTLY Z >= Z_SPLIT + 0.005)
    # =========================================================================
    objs.append(
        kit.make_lathe(
            "turret_neck_ring",
            [
                (Z_SPLIT + 0.005, 1.18),
                (Z_SPLIT + 0.06, 1.22),
                (Z_SPLIT + 0.11, 1.15),
                (Z_SPLIT + 0.17, 1.26),
            ],
            axis_origin=(-0.18, 0.0, 0.0),
            axis="Z",
            segments=28,
            mat=mats["graphite_mech"],
        )
    )

    # Compound-curved Stingray-Droplet Turret with uplifted swept tail fin (`x -> -3.22, z = 2.66`!)
    t_rings = [
        _droplet_ring_z(1.94, 0.04, 1.38, 2.05, 1.34, tail_pinch=0.84),
        _droplet_ring_z(2.24, 0.02, 1.66, 2.85, 1.64, tail_pinch=0.82),
        [
            (x, y, 2.58 + (0.10 * max(0.0, (-x - 1.2) / 2.0)))
            for x, y, _ in _droplet_ring_z(2.58, -0.08, 1.36, 3.16, 1.32, tail_pinch=0.88)
        ],
        _droplet_ring_z(2.84, -0.22, 0.88, 2.15, 0.86, tail_pinch=0.86),
        _droplet_ring_z(2.96, -0.26, 0.52, 1.12, 0.54, tail_pinch=0.84),
    ]
    turret_shell = kit.make_loft("turret_stingray_carapace", t_rings, mat=mats["carapace_silver"], subsurf=2)

    # Boolean-carve recessed cheek quantum channels, rear cheek radiator gill pockets & 6 flush VLS wells!
    vls_coords = []
    for sy in (-1.0, 1.0):
        # Sweeping C-curve cheek quantum channel recess
        c_pts = [
            (1.18, sy * 0.72, 2.24),
            (0.45, sy * 1.44, 2.28),
            (-0.42, sy * 1.48, 2.38),
        ]
        for k in range(len(c_pts) - 1):
            c_cut = kit.make_oriented_box(
                f"turret_cheek_cut_{int(sy+1)}_{k}",
                c_pts[k],
                c_pts[k + 1],
                width=0.14,
                height=0.065,
                mat=mats["graphite_mech"],
                bevel=0.008,
            )
            if c_cut:
                kit.boolean_cut(turret_shell, c_cut, delete_cutter=True)

        # Rear-lower cheek radiator gill recess (`x = -1.62..-0.92, z = 2.22..2.46`)
        gill_cut = kit.make_oriented_box(
            f"turret_gill_cut_{int(sy+1)}",
            (-0.92, sy * 1.24, 2.30),
            (-1.62, sy * 0.92, 2.40),
            width=0.28,
            height=0.18,
            mat=mats["graphite_mech"],
            bevel=0.012,
        )
        if gill_cut:
            kit.boolean_cut(turret_shell, gill_cut, delete_cutter=True)

        # 3 Flush Circular VLS Missile Silos per side on upper turret shoulder
        for m in range(3):
            mx = -0.10 - m * 0.31
            my = sy * (0.72 + m * 0.04)
            mz = 2.74 - m * 0.04
            vls_coords.append((sy, m, mx, my, mz))
            silo_cut = kit.make_lathe(
                f"turret_vls_cut_{int(sy+1)}_{m}",
                [(mz - 0.14, 0.115), (mz + 0.18, 0.115)],
                axis_origin=(mx, my, 0.0),
                axis="Z",
                segments=16,
                mat=mats["graphite_mech"],
            )
            kit.boolean_cut(turret_shell, silo_cut, delete_cutter=True)

    objs.append(turret_shell)

    # Populate recessed turret cheek filaments, glowing radiator gill slats & flush VLS missiles
    for sy in (-1.0, 1.0):
        c_pts_in = [
            (1.14, sy * 0.68, 2.24),
            (0.44, sy * 1.38, 2.28),
            (-0.40, sy * 1.42, 2.38),
        ]
        for k in range(len(c_pts_in) - 1):
            c_fil = kit.make_oriented_box(
                f"turret_cheek_fil_{int(sy+1)}_{k}",
                c_pts_in[k],
                c_pts_in[k + 1],
                width=0.045,
                height=0.034,
                mat=mats["cyan_core"],
                bevel=0.004,
            )
            if c_fil:
                objs.append(c_fil)

        # Sweeping faction team-color aerodynamic livery accent along turret upper cheek!
        t_cheek_pts = [
            (0.94, sy * 0.88, 2.38),
            (0.18, sy * 1.40, 2.44),
            (-0.76, sy * 1.28, 2.50),
        ]
        for k in range(len(t_cheek_pts) - 1):
            tc_seg = kit.make_oriented_box(
                f"turret_team_cheek_stripe_{int(sy+1)}_{k}",
                t_cheek_pts[k],
                t_cheek_pts[k + 1],
                width=0.22,
                height=0.08,
                mat=mats["carapace_team"],
                bevel=0.014,
                up_hint=(0.0, sy * 0.72, 0.69),
            )
            if tc_seg:
                objs.append(tc_seg)

        # 4 glowing angled gill slats inside the rear-cheek radiator pocket (`01_nimbus.jpg`!)
        for g_i in range(4):
            t_g = (g_i + 0.5) / 4.0
            gx = -0.96 * (1.0 - t_g) + (-1.56) * t_g
            gy = sy * (1.16 * (1.0 - t_g) + 0.88 * t_g)
            gz = 2.30 * (1.0 - t_g) + 2.39 * t_g
            slat = kit.make_oriented_box(
                f"turret_gill_slat_{int(sy+1)}_{g_i}",
                (gx + 0.03, gy, gz - 0.065),
                (gx - 0.03, gy, gz + 0.065),
                width=0.14,
                height=0.024,
                mat=mats["cyan_core"],
                bevel=0.003,
            )
            if slat:
                objs.append(slat)

    for sy, m, mx, my, mz in vls_coords:
        # Flush circular silo rim + bright glowing cyan torus launch ring right at carapace shoulder!
        objs.append(
            kit.make_lathe(
                f"turret_vls_ring_{int(sy+1)}_{m}",
                [(mz - 0.04, 0.112), (mz + 0.075, 0.106)],
                axis_origin=(mx, my, 0.0),
                axis="Z",
                segments=18,
                mat=mats["graphite_mech"],
            )
        )
        objs.append(
            kit.make_torus_ring(
                f"turret_vls_glow_{int(sy+1)}_{m}",
                (mx, my, mz + 0.078),
                0.082,
                0.022,
                axis="Z",
                major_seg=20,
                minor_seg=8,
                mat=mats["cyan_core"],
            )
        )
        # Forward-pitched bright machined quantum missile nosecone emerging from glowing VLS ring (`01_nimbus.jpg`!)
        w_body = kit.make_cylinder_between(
            f"turret_vls_warhead_base_{int(sy+1)}_{m}",
            (mx - 0.01, my, mz + 0.03),
            (mx + 0.04, my, mz + 0.17),
            0.042,
            0.030,
            segments=14,
            mat=mats["steel_machined"],
        )
        w_tip = kit.make_cylinder_between(
            f"turret_vls_warhead_tip_{int(sy+1)}_{m}",
            (mx + 0.04, my, mz + 0.17),
            (mx + 0.08, my, mz + 0.29),
            0.030,
            0.004,
            segments=14,
            mat=mats["steel_machined"],
        )
        if w_body:
            objs.append(w_body)
        if w_tip:
            objs.append(w_tip)

    # =========================================================================
    # 4. GOLDBERG HEXAGONAL GEODESIC QUANTUM FORCEFIELD GENERATOR DOME
    # =========================================================================
    dome_c = (-0.24, 0.0, 2.90)
    objs.append(
        kit.make_lathe(
            "turret_forcefield_collar",
            [(dome_c[2] - 0.02, 0.58), (dome_c[2] + 0.07, 0.55), (dome_c[2] + 0.11, 0.50)],
            axis_origin=(dome_c[0], dome_c[1], 0.0),
            axis="Z",
            segments=28,
            mat=mats["carapace_slate"],
            bevel=0.012,
        )
    )
    objs.append(
        kit.make_torus_ring(
            "turret_forcefield_rim",
            (dome_c[0], dome_c[1], dome_c[2] + 0.09),
            0.49,
            0.020,
            axis="Z",
            major_seg=28,
            minor_seg=8,
            mat=mats["cyan_core"],
        )
    )
    objs.append(
        kit.make_geodesic_shield_dome(
            "turret_forcefield_geodesic",
            (dome_c[0], dome_c[1], dome_c[2] + 0.09),
            0.48,
            0.48,
            0.41,
            mat_lattice=mats["cyan_core"],
            mat_pane=mats["shield_pane"],
            subdivisions=2,
            rib_thickness=0.016,
            pane_recess=-0.013,
        )
    )

    # =========================================================================
    # 5. SINGLE 550mm QUANTUM RAILGUN + 4 FLOATING ACCELERATOR RINGS
    # =========================================================================
    bz = 2.38
    # Smooth organic teardrop mantlet shroud flowing from turret nose (`x = 0.85..2.08`)
    objs.append(
        kit.make_lathe(
            "railgun_organic_mantlet",
            [(0.85, 0.48), (1.28, 0.45), (1.76, 0.37), (2.06, 0.29)],
            axis_origin=(0.0, 0.0, bz),
            axis="X",
            segments=28,
            mat=mats["carapace_slate"],
        )
    )
    # Recessed mechanical pre-accelerator coil chamber right ahead of mantlet (`x = 2.02..2.58`, matches 01_nimbus.jpg!)
    objs.append(
        kit.make_lathe(
            "railgun_prechamber_core",
            [(2.02, 0.23), (2.60, 0.21)],
            axis_origin=(0.0, 0.0, bz),
            axis="X",
            segments=22,
            mat=mats["graphite_mech"],
        )
    )
    for pc in range(5):
        px_c = 2.12 + pc * 0.09
        objs.append(
            kit.make_torus_ring(
                f"railgun_precoil_{pc}",
                (px_c, 0.0, bz),
                0.225,
                0.014,
                axis="X",
                major_seg=22,
                minor_seg=6,
                mat=mats["cyan_deep"],
            )
        )

    # Sculpted upper & lower liquid-titanium barrel guide rails (`x = 2.05..5.28`)
    objs.append(
        kit.make_prism_z(
            "railgun_upper_guide",
            [(2.05, -0.18), (5.28, -0.15), (5.28, 0.15), (2.05, 0.18)],
            bz + 0.105,
            bz + 0.245,
            top_inset=0.18,
            mat=mats["carapace_silver"],
            bevel=0.022,
        )
    )
    objs.append(
        kit.make_prism_z(
            "railgun_lower_guide",
            [(2.05, -0.18), (5.28, -0.15), (5.28, 0.15), (2.05, 0.18)],
            bz - 0.245,
            bz - 0.105,
            top_inset=0.0,
            mat=mats["carapace_slate"],
            bevel=0.022,
        )
    )

    # Recessed glowing quantum plasma accelerator core (`x = 2.55..5.25`) + 7 internal containment ribs!
    objs.append(
        kit.make_box("railgun_plasma_deep", (2.55, -0.115, bz - 0.105), (5.25, 0.115, bz + 0.105), mat=mats["cyan_deep"], bevel=0.008)
    )
    objs.append(
        kit.make_box("railgun_plasma_filament", (2.56, -0.130, bz - 0.040), (5.25, 0.130, bz + 0.040), mat=mats["cyan_core"], bevel=0.005)
    )
    for r_i in range(7):
        rx_rib = 2.70 + r_i * 0.36
        objs.append(
            kit.make_box(
                f"railgun_containment_rib_{r_i}",
                (rx_rib - 0.022, -0.142, bz - 0.11),
                (rx_rib + 0.022, 0.142, bz + 0.11),
                mat=mats["graphite_mech"],
                bevel=0.005,
            )
        )

    # 4 Prominent Floating Electromagnetic Accelerator Rings (`x = 2.86, 3.28, 3.70, 4.12`)
    for i, rx in enumerate((2.86, 3.28, 3.70, 4.12)):
        r_maj = 0.36 - i * 0.010
        # Outer machined brushed-titanium torus collar
        objs.append(
            kit.make_lathe(
                f"railgun_float_ring_{i}",
                [
                    (rx - 0.065, r_maj - 0.04),
                    (rx - 0.050, r_maj + 0.03),
                    (rx + 0.050, r_maj + 0.03),
                    (rx + 0.065, r_maj - 0.04),
                ],
                axis_origin=(0.0, 0.0, bz),
                axis="X",
                segments=28,
                mat=mats["steel_machined"],
                bevel=0.010,
            )
        )
        # Inner glowing quantum plasma ring
        objs.append(
            kit.make_torus_ring(
                f"railgun_float_glow_{i}",
                (rx, 0.0, bz),
                r_maj - 0.045,
                0.024,
                axis="X",
                major_seg=28,
                minor_seg=8,
                mat=mats["cyan_core"],
            )
        )

    # Streamlined Cylindrical Muzzle Shroud (`x = 5.16..5.90`) + deep glowing 550mm bore!
    muzzle_shroud = kit.make_lathe(
        "railgun_muzzle_shroud",
        [(5.16, 0.25), (5.26, 0.285), (5.80, 0.275), (5.90, 0.225)],
        axis_origin=(0.0, 0.0, bz),
        axis="X",
        segments=28,
        mat=mats["carapace_slate"],
        bevel=0.012,
    )
    bore_cut = kit.make_lathe("railgun_muzzle_bore_cut", [(5.62, 0.155), (5.96, 0.165)], axis_origin=(0.0, 0.0, bz), axis="X", segments=24, mat=mats["graphite_mech"])
    kit.boolean_cut(muzzle_shroud, bore_cut, delete_cutter=True)
    objs.append(muzzle_shroud)

    objs.append(
        kit.make_lathe("railgun_muzzle_bore_glow", [(5.60, 0.145), (5.84, 0.145)], axis_origin=(0.0, 0.0, bz), axis="X", segments=24, mat=mats["cyan_core"])
    )
    objs.append(
        kit.make_torus_ring("railgun_muzzle_rim", (5.86, 0.0, bz), 0.155, 0.020, axis="X", major_seg=24, minor_seg=8, mat=mats["steel_machined"])
    )

    print(f"[nimbus] Built {len(objs)} organic Subsurf + mechanical Blender meshes", flush=True)
    bake_dir = OUT_ROOT / "baked"
    baked = kit.smart_uv_and_bake_pbr(
        objs,
        bake_dir,
        tex_size=tex_size,
        glb_name="nimbus_t3000.glb",
        turret_pivot=(-0.18, 0.0, Z_SPLIT),
        default_smooth_angle=38.0,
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
            "--title", "T-3000 NIMBUS",
            "--callsign", "NMB-3K",
            "--target-length", "9.8",
            "--mm", "200",
            "--tex-size", str(tex_size),
            "--turret-y-glb", str(Z_SPLIT),
            "--turret-pivot-x", "-0.18",
            "--turret-pivot-z", "0.0",
            "--emissive-strength", "6.6",
        ]
        print("[nimbus] Compiling VXM2:", " ".join(cmd), flush=True)
        subprocess.run(cmd, check=True)
        baked["studio_dir"] = studio_dir

    return baked


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--tex-size", type=int, default=2048)
    ap.add_argument("--no-compile", action="store_true")
    args = ap.parse_args()
    build_nimbus(tex_size=args.tex_size, run_compile=not args.no_compile)


if __name__ == "__main__":
    main()
