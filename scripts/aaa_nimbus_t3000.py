"""Build T-3000 "NIMBUS" — Experimental Droplet-Siege Tank (AAA PBR VXM2 Showcase).

Matches concept `01_nimbus.jpg` — proves smooth organic Catmull-Clark Subsurf
geometry + Nano Banana liquid-titanium metamaterial textures + glowing cyan
energy seams + floating accelerator rings + quad fluidic mag-lev pods!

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


def _oval_ring_x(x: float, cy: float, cz: float, ry: float, rz: float, segs: int = 20, flat_bottom: float = 0.0) -> list[tuple[float, float, float]]:
    ring = []
    for i in range(segs):
        ang = 2.0 * math.pi * i / segs
        y = cy + ry * math.cos(ang)
        z = cz + rz * math.sin(ang)
        if flat_bottom > 0.0 and z < cz - rz * (1.0 - flat_bottom):
            z = cz - rz * (1.0 - flat_bottom)
        ring.append((x, y, z))
    return ring


def _droplet_ring_z(z: float, cx: float, rx_fwd: float, rx_aft: float, ry: float, segs: int = 28) -> list[tuple[float, float, float]]:
    """Smooth teardrop/droplet horizontal cross-section (wide rounded front, sleek swept tail)."""
    ring = []
    for i in range(segs):
        ang = 2.0 * math.pi * i / segs
        ca = math.cos(ang)
        sa = math.sin(ang)
        if ca >= 0.0:
            x = cx + rx_fwd * ca
            y = ry * sa
        else:
            # Taper smoothly toward swept aerodynamic tail
            t = -ca  # 0..1 toward rear
            x = cx - rx_aft * t
            pinch = (1.0 - 0.72 * (t ** 1.65))
            y = ry * sa * pinch
        ring.append((x, y, z))
    return ring


def build_fluidic_pod(prefix: str, cx: float, cy: float, is_front: bool, mats: dict, objs: list) -> None:
    """Smooth aerodynamic teardrop fluidic mag-lev pod with glowing track loop & cowl."""
    side = 1.0 if cy >= 0 else -1.0
    half_len = 1.52
    half_w = 0.54

    # 1. Dark sculpted track belt underneath
    pts_xz = [
        (cx - half_len + 0.42, 0.04),
        (cx + half_len - 0.42, 0.04),
        (cx + half_len - 0.06, 0.34),
        (cx + half_len - 0.22, 0.78),
        (cx - half_len + 0.22, 0.78),
        (cx - half_len + 0.06, 0.34),
    ]
    rings = [
        [(x, cy - half_w * 0.86, z) for x, z in pts_xz],
        [(x, cy + half_w * 0.86, z) for x, z in pts_xz],
    ]
    objs.append(kit.make_loft(f"{prefix}_belt", rings, mat=mats["track"], bevel=0.03))

    # 2. Glowing cyan mag-lev loop around both sides of pod track
    glow_xz = [
        (cx - half_len + 0.44, 0.14),
        (cx + half_len - 0.44, 0.14),
        (cx + half_len - 0.12, 0.36),
        (cx + half_len - 0.26, 0.68),
        (cx - half_len + 0.26, 0.68),
        (cx - half_len + 0.12, 0.36),
    ]
    for s_off in (-half_w * 0.88, half_w * 0.88):
        for k in range(len(glow_xz)):
            x0, z0 = glow_xz[k]
            x1, z1 = glow_xz[(k + 1) % len(glow_xz)]
            c = kit.make_cylinder_between(
                f"{prefix}_maglev_{int(s_off*10)}_{k}",
                (x0, cy + s_off, z0),
                (x1, cy + s_off, z1),
                0.028,
                0.028,
                segments=8,
                mat=mats["cyan_glow"],
            )
            if c:
                objs.append(c)

    # 3. Sleek Catmull-Clark curved metamaterial aerodynamic fender arch!
    cowl_rings = [
        _oval_ring_x(cx - half_len - 0.06, cy, 0.62, half_w * 0.56, 0.18, segs=18, flat_bottom=0.35),
        _oval_ring_x(cx - half_len + 0.32, cy, 0.84, half_w * 1.04, 0.42, segs=18, flat_bottom=0.30),
        _oval_ring_x(cx + 0.05, cy, 0.94, half_w * 1.12, 0.48, segs=18, flat_bottom=0.30),
        _oval_ring_x(cx + half_len - 0.34, cy, 0.82, half_w * 1.04, 0.40, segs=18, flat_bottom=0.30),
        _oval_ring_x(cx + half_len + 0.14, cy, 0.48, half_w * 0.68, 0.16, segs=18, flat_bottom=0.40),
    ]
    objs.append(kit.make_loft(f"{prefix}_fluidic_cowl", cowl_rings, mat=mats["carapace"], subsurf=2))

    # Glowing cyan leading-edge bumper lip + dorsal accent ribbon!
    objs.append(kit.make_box(
        f"{prefix}_lip_glow",
        (cx + half_len - 0.02, cy - half_w * 0.58, 0.38),
        (cx + half_len + 0.20, cy + half_w * 0.58, 0.50),
        mat=mats["cyan_hot"],
        bevel=0.02,
        segs=1,
    ))
    c_top = kit.make_cylinder_between(
        f"{prefix}_dorsal_seam",
        (cx - half_len + 0.35, cy, 1.24),
        (cx + half_len - 0.35, cy, 1.20),
        0.024,
        0.020,
        segments=8,
        mat=mats["cyan_glow"],
    )
    if c_top:
        objs.append(c_top)

    # Smooth curved suspension arm linking pod to central hull
    hull_y = side * 1.28
    pod_y = cy - side * (half_w * 0.82)
    hx = 0.85 if is_front else -0.95
    arm = kit.make_cylinder_between(f"{prefix}_susp_arm", (hx, hull_y, 0.92), (cx * 0.88, pod_y, 0.82), 0.19, 0.16, segments=14, mat=mats["dark_metal"])
    if arm:
        objs.append(arm)
    glow_pipe = kit.make_cylinder_between(f"{prefix}_susp_glow", (hx + (0.12 if is_front else -0.12), hull_y, 1.04), (cx * 0.92, pod_y, 0.96), 0.042, 0.042, segments=10, mat=mats["cyan_glow"])
    if glow_pipe:
        objs.append(glow_pipe)


def build_nimbus(tex_size: int = 1024, run_compile: bool = True) -> dict:
    kit.reset_scene()

    albedo_nimbus = TEX_DIR / "nimbus_carapace_albedo.jpg"
    height_armor = TEX_DIR / "scifi_armor_height.jpg"
    albedo_track = TEX_DIR / "track_tread_albedo.jpg"

    mats = {
        "carapace": kit.make_pbr_material(
            "carapace",
            albedo_path=albedo_nimbus,
            height_path=height_armor,
            base_tint=(0.44, 0.52, 0.62),
            metallic=0.84,
            roughness=0.28,
            tex_scale=0.82,
            edge_wear=0.38,
            ao_darken=0.66,
            bump_strength=0.62,
        ),
        "carapace_dark": kit.make_pbr_material(
            "carapace_dark",
            albedo_path=albedo_nimbus,
            height_path=height_armor,
            base_tint=(0.16, 0.21, 0.28),
            metallic=0.88,
            roughness=0.32,
            tex_scale=0.95,
            edge_wear=0.45,
            ao_darken=0.74,
            bump_strength=0.68,
        ),
        "dark_metal": kit.make_pbr_material(
            "dark_metal",
            albedo_path=albedo_track,
            height_path=height_armor,
            base_tint=(0.11, 0.14, 0.19),
            metallic=0.82,
            roughness=0.44,
            tex_scale=1.10,
            edge_wear=0.42,
            ao_darken=0.78,
            bump_strength=0.72,
        ),
        "track": kit.make_pbr_material(
            "track",
            albedo_path=albedo_track,
            height_path=height_armor,
            base_tint=(0.14, 0.17, 0.22),
            metallic=0.48,
            roughness=0.70,
            tex_scale=1.35,
            edge_wear=0.30,
            ao_darken=0.82,
            bump_strength=0.85,
        ),
        "cyan_glow": kit.make_pbr_material("cyan_glow", emissive_rgb=(0.02, 0.50, 1.0), emissive_strength=1.0),
        "cyan_hot": kit.make_pbr_material("cyan_hot", emissive_rgb=(0.08, 0.72, 1.0), emissive_strength=1.0),
        "shield_dome": kit.make_pbr_material("shield_dome", emissive_rgb=(0.02, 0.46, 1.0), emissive_strength=0.95),
    }

    objs: list = []

    # 1. Quad Fluidic Mag-Lev Pods
    for name, px, py, is_f in (
        ("hull_pod_fl", 1.85, 2.25, True),
        ("hull_pod_fr", 1.85, -2.25, True),
        ("hull_pod_rl", -2.10, 2.25, False),
        ("hull_pod_rr", -2.10, -2.25, False),
    ):
        build_fluidic_pod(name, px, py, is_f, mats, objs)

    # 2. Smooth Organic Droplet Hull Carapace (Catmull-Clark Subsurf = 2!)
    hull_rings = [
        _droplet_ring_z(0.62, 0.10, 2.25, 2.95, 1.24),
        _droplet_ring_z(0.95, 0.05, 2.75, 3.55, 1.56),
        _droplet_ring_z(1.36, -0.05, 2.45, 3.45, 1.48),
        _droplet_ring_z(1.72, -0.15, 1.75, 2.80, 1.18),
        _droplet_ring_z(1.88, -0.25, 1.15, 1.95, 0.92),
    ]
    objs.append(kit.make_loft("hull_droplet_body", hull_rings, mat=mats["carapace"], subsurf=2))

    # Glowing cyan contour trim lines wrapping the droplet hull shoulders!
    for sy in (-1.0, 1.0):
        pts = [
            (2.45, sy * 0.42, 1.06),
            (1.65, sy * 1.18, 1.38),
            (0.25, sy * 1.48, 1.46),
            (-1.35, sy * 1.34, 1.44),
            (-2.65, sy * 0.82, 1.32),
        ]
        for k in range(len(pts) - 1):
            seg = kit.make_cylinder_between(f"hull_trim_glow_{int(sy+1)}_{k}", pts[k], pts[k + 1], 0.028, 0.026, segments=8, mat=mats["cyan_glow"])
            if seg:
                objs.append(seg)

        # Recessed glowing side nanite drone bay on hull flank
        oy = sy * 1.44
        objs.append(kit.make_box(f"hull_drone_bay_glow_{int(sy+1)}", (-0.85, min(oy, sy * 1.24), 1.12), (-0.02, max(oy, sy * 1.24), 1.44), mat=mats["cyan_hot"], bevel=0.02, segs=1))

    # Rear quantum fusion thruster vents tucked cleanly inside the droplet tail
    for sy in (-1.0, 1.0):
        objs.append(kit.make_lathe(
            f"hull_exhaust_cowl_{int(sy+1)}",
            [(-3.45, 0.22), (-2.95, 0.30)],
            axis_origin=(0.0, sy * 0.42, 1.18),
            axis="X",
            segments=18,
            mat=mats["carapace_dark"],
        ))
        objs.append(kit.make_lathe(
            f"hull_exhaust_glow_{int(sy+1)}",
            [(-3.52, 0.17), (-3.38, 0.19)],
            axis_origin=(0.0, sy * 0.42, 1.18),
            axis="X",
            segments=16,
            mat=mats["cyan_hot"],
        ))

    # 3. Smooth Droplet-Shaped Metamaterial Turret (`turret_*` above Z = 1.88)
    objs.append(kit.make_lathe(
        "turret_neck_collar",
        [(1.88, 1.12), (2.02, 1.24)],
        axis_origin=(-0.15, 0.0, 0.0),
        axis="Z",
        segments=28,
        mat=mats["carapace_dark"],
    ))
    turret_rings = [
        _droplet_ring_z(1.98, 0.05, 1.38, 2.20, 1.36),
        _droplet_ring_z(2.26, 0.02, 1.65, 2.95, 1.56),
        _droplet_ring_z(2.60, -0.08, 1.40, 3.15, 1.28),
        _droplet_ring_z(2.92, -0.25, 0.92, 1.85, 0.88),
        _droplet_ring_z(3.08, -0.35, 0.45, 0.95, 0.48),
    ]
    objs.append(kit.make_loft("turret_droplet_carapace", turret_rings, mat=mats["carapace"], subsurf=2))

    # Glowing cyan contour stripes hugging smooth turret flanks + flush VLS bezels
    for sy in (-1.0, 1.0):
        pts = [
            (1.22, sy * 0.62, 2.34),
            (0.45, sy * 1.34, 2.34),
            (-0.78, sy * 1.18, 2.44),
            (-2.15, sy * 0.46, 2.52),
        ]
        for k in range(len(pts) - 1):
            seg = kit.make_cylinder_between(f"turret_trim_glow_{int(sy+1)}_{k}", pts[k], pts[k + 1], 0.024, 0.022, segments=8, mat=mats["cyan_glow"])
            if seg:
                objs.append(seg)
        # 3 Flush VLS quantum missile ports with dark titanium bezels
        for m in range(3):
            mx = -0.25 - m * 0.28
            my = sy * (0.68 + m * 0.06)
            objs.append(kit.make_lathe(
                f"turret_vls_bezel_{int(sy+1)}_{m}",
                [(2.72, 0.14), (2.85, 0.13)],
                axis_origin=(mx, my, 0.0),
                axis="Z",
                segments=14,
                mat=mats["carapace_dark"],
            ))
            objs.append(kit.make_lathe(
                f"turret_vls_port_{int(sy+1)}_{m}",
                [(2.80, 0.09), (2.88, 0.08)],
                axis_origin=(mx, my, 0.0),
                axis="Z",
                segments=14,
                mat=mats["cyan_hot"],
            ))

    # 4. Active Quantum Forcefield Generator Dome on Turret Crown (with geodesic ribs!)
    dome_c = (-0.28, 0.0, 3.04)
    objs.append(kit.make_lathe("turret_dome_collar", [(2.98, 0.54), (3.10, 0.56)], axis_origin=(dome_c[0], dome_c[1], 0.0), axis="Z", segments=24, mat=mats["carapace_dark"]))
    objs.append(kit.make_dome("turret_shield_dome", (dome_c[0], dome_c[1], dome_c[2] + 0.06), 0.48, 0.48, 0.44, subdivisions=2, mat=mats["shield_dome"]))
    objs.append(kit.make_torus_ring("turret_dome_equator", (dome_c[0], dome_c[1], dome_c[2] + 0.09), 0.49, 0.024, axis="Z", major_seg=24, minor_seg=8, mat=mats["cyan_hot"]))
    for ang_deg in (0, 60, 120):
        ang = math.radians(ang_deg)
        dpts = []
        for s in range(9):
            phi = math.pi * s / 8.0
            dpts.append((dome_c[0] + 0.50 * math.cos(phi) * math.cos(ang), dome_c[1] + 0.50 * math.cos(phi) * math.sin(ang), dome_c[2] + 0.06 + 0.46 * math.sin(phi)))
        for k in range(len(dpts) - 1):
            rib = kit.make_cylinder_between(f"turret_dome_rib_{ang_deg}_{k}", dpts[k], dpts[k + 1], 0.014, 0.014, segments=6, mat=mats["carapace_dark"])
            if rib:
                objs.append(rib)

    # 5. Single 550mm Quantum Railgun with 4 Floating Electromagnetic Accelerator Rings
    bz = 2.42
    objs.append(kit.make_lathe(
        "railgun_shroud",
        [(1.10, 0.46), (1.75, 0.40), (2.20, 0.30)],
        axis_origin=(0.0, 0.0, bz),
        axis="X",
        segments=24,
        mat=mats["carapace_dark"],
    ))
    # Upper/lower split aerodynamic rail fins
    objs.append(kit.make_box("railgun_upper_rail", (2.05, -0.20, bz + 0.11), (5.28, 0.20, bz + 0.24), mat=mats["carapace"], bevel=0.03, segs=2))
    objs.append(kit.make_box("railgun_lower_rail", (2.05, -0.20, bz - 0.24), (5.28, 0.20, bz - 0.11), mat=mats["carapace"], bevel=0.03, segs=2))
    # Glowing plasma core channel between rails
    objs.append(kit.make_box("railgun_plasma_core", (2.10, -0.14, bz - 0.10), (5.32, 0.14, bz + 0.10), mat=mats["cyan_hot"], bevel=0.015, segs=1))
    # 4 prominent floating quantum accelerator rings!
    for i, rx in enumerate((2.65, 3.05, 3.45, 3.85)):
        r_maj = 0.38 - i * 0.012
        objs.append(kit.make_torus_ring(f"railgun_ring_metal_{i}", (rx, 0.0, bz), r_maj, 0.056, axis="X", major_seg=32, minor_seg=12, mat=mats["carapace"]))
        objs.append(kit.make_torus_ring(f"railgun_ring_glow_{i}", (rx, 0.0, bz), r_maj - 0.052, 0.025, axis="X", major_seg=32, minor_seg=8, mat=mats["cyan_hot"]))
    # Smooth cylindrical muzzle collar + glowing bore
    objs.append(kit.make_lathe(
        "railgun_muzzle_collar",
        [(4.75, 0.30), (5.38, 0.28), (5.44, 0.22)],
        axis_origin=(0.0, 0.0, bz),
        axis="X",
        segments=24,
        mat=mats["carapace_dark"],
    ))
    objs.append(kit.make_torus_ring("railgun_muzzle_glow", (5.44, 0.0, bz), 0.16, 0.040, axis="X", major_seg=24, minor_seg=8, mat=mats["cyan_hot"]))

    print(f"[nimbus] Built {len(objs)} smooth Subsurf Blender meshes", flush=True)
    bake_dir = OUT_ROOT / "baked"
    baked = kit.smart_uv_and_bake_pbr(objs, bake_dir, tex_size=tex_size, glb_name="nimbus_t3000.glb")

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
            "--target-length", "9.6",
            "--mm", "200",
            "--tex-size", str(tex_size),
            "--turret-y-frac", "0.54",
            "--emissive-strength", "8.8",
        ]
        print("[nimbus] Compiling VXM2:", " ".join(cmd), flush=True)
        subprocess.run(cmd, check=True)
        baked["studio_dir"] = studio_dir

    return baked


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--tex-size", type=int, default=1024)
    ap.add_argument("--no-compile", action="store_true")
    args = ap.parse_args()
    build_nimbus(tex_size=args.tex_size, run_compile=not args.no_compile)


if __name__ == "__main__":
    main()
