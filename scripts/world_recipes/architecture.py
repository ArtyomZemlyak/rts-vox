"""UV-mapped, vertex-AO-shaded architectural modules. Interior tile seams stay flush in [0, 1]."""
from .geometry import box, quad, shade, triangle


PALETTE = dict(
    wall=0xb3a592,
    wall_plain=0xb3a592,
    hangar=0x7f8b8d,
    hangar_plain=0x7f8b8d,
    masonry=0x988976,
    masonry_plain=0x988976,
    brick=0x8f5b48,
    stone=0x7e7a72,
    chimney=0x786f66,
    window=0x9e9383,
    door=0x583e2d,
    roof=0x8b4837,
    gable_roof=0x8b4837,
    hip_roof=0x8b4837,
    zinc=0x566570,
    gable_zinc=0x566570,
    hip_zinc=0x566570,
    deck=0x5c5e62,
    deck_center=0x5c5e62,
    deck_line=0x5c5e62,
    deck_edge=0x5c5e62,
    pier=0x8d887e,
    rail=0x73797b,
    frame=0x4e5558,
)


def _casement_window(out, x0, y0, w, h, z_face, frame_col, sill_col, glass_col=0x233642):
    """Outward (+Z) architectural window with frame, stone sill, hood mold, and mullions."""
    # Outer stone/timber frame surround
    box(out, (x0, y0, z_face), (x0 + w, y0 + h, z_face + 0.010), frame_col,
        uv_scale=(3.0, 3.0), ao_bottom=0.88, ao_top=1.02)
    # Dark glazed multi-pane inset
    gx0, gy0 = x0 + w * 0.08, y0 + h * 0.07
    gx1, gy1 = x0 + w * 0.92, y0 + h * 0.92
    box(out, (gx0, gy0, z_face + 0.010), (gx1, gy1, z_face + 0.015), glass_col,
        uv_scale=(2.0, 2.0), ao_bottom=0.78, ao_top=1.06)
    # Central vertical mullion & upper transom bar
    mx = 0.5 * (gx0 + gx1)
    mw = max(w * 0.038, 0.008)
    box(out, (mx - mw * 0.5, gy0, z_face + 0.015), (mx + mw * 0.5, gy1, z_face + 0.020),
        sill_col, uv_scale=(2.0, 2.0))
    ty = gy0 + (gy1 - gy0) * 0.64
    th = max(h * 0.036, 0.008)
    box(out, (gx0, ty - th * 0.5, z_face + 0.015), (gx1, ty + th * 0.5, z_face + 0.019),
        sill_col, uv_scale=(2.0, 2.0))
    # Projecting windowsill & upper lintel drip hood (clamped strictly inside [0.004, 0.996])
    sx0, sx1 = max(0.004, x0 - w * 0.06), min(0.996, x0 + w + w * 0.06)
    box(out, (sx0, max(0.0, y0 - h * 0.075), z_face), (sx1, y0, z_face + 0.022),
        sill_col, uv_scale=(3.0, 3.0), ao_bottom=0.74, ao_top=1.04)
    box(out, (sx0, y0 + h, z_face), (sx1, min(0.99, y0 + h + h * 0.065), z_face + 0.018),
        shade(sill_col, 0.94), uv_scale=(3.0, 3.0), ao_bottom=0.78, ao_top=1.02)


def _bridge_deck(out, kind, base):
    # Flush interior asphalt/concrete slab with subtle expansion groove
    box(out, (0.0, 0.0, 0.0), (1.0, 1.0, 1.0), base, uv_scale=(3.0, 3.0), ao_bottom=0.74, ao_top=1.0)
    box(out, (0.0, 1.0, 0.0), (1.0, 1.005, 0.012), 0x3b3e42, uv_scale=(3.0, 1.0))
    # Dashed yellow centerline ONLY on center/divider modules (never repeated across 8 lanes!)
    if kind in ("deck_center", "deck_line"):
        lx0, lx1 = (0.486, 0.514) if kind == "deck_center" else (0.964, 0.988)
        for z0, z1 in ((0.08, 0.38), (0.58, 0.88)):
            box(out, (lx0, 1.001, z0), (lx1, 1.009, z1), 0xd8b15a, uv_scale=(1.0, 2.0))
    # Outer bridge fascia girder, raised concrete curb & white shoulder stripe ONLY on true outer edge (+X)
    if kind == "deck_edge":
        box(out, (0.885, 1.001, 0.02), (0.910, 1.008, 0.98), 0xd8d5ca, uv_scale=(1.0, 3.0))
        box(out, (0.942, 1.0, 0.0), (1.0, 1.09, 1.0), 0x8c887e,
            uv_scale=(2.0, 3.0), ao_bottom=0.84, ao_top=1.03)
        box(out, (1.0, 0.06, 0.0), (1.014, 0.24, 1.0), 0x3d4349, uv_scale=(2.0, 3.0))
        box(out, (1.0, 0.76, 0.0), (1.014, 0.94, 1.0), 0x999386, uv_scale=(2.0, 3.0))
        for z in (0.12, 0.48, 0.84):
            box(out, (1.0, 0.24, z), (1.016, 0.76, z + 0.045), 0x485056, uv_scale=(1.0, 2.0))


def _pitched_gable(out, is_zinc):
    roof_col = PALETTE["gable_zinc" if is_zinc else "gable_roof"]
    ridge_col = 0x3e4950 if is_zinc else 0x6e3527
    eaves_col = 0x41494f if is_zinc else 0x543c32
    gable_col = 0x899294 if is_zinc else 0xa69885
    # Overhanging eaves fascia & dark soffit underside AO
    xL, xR = -0.025, 1.025
    zF, zB = -0.018, 1.018
    y_eave = 0.16
    y_peak = 0.98
    box(out, (xL, 0.0, zF), (xR, y_eave, zB), eaves_col,
        uv_scale=(4.0, 1.0), ao_bottom=0.62, ao_top=0.94)
    # Triangular gable end walls at z = 0.004 and z = 0.996
    g_lo = shade(gable_col, 0.86)
    g_hi = shade(gable_col, 1.02)
    triangle(out, (0.01, y_eave, 0.004), (0.50, y_peak - 0.02, 0.004), (0.99, y_eave, 0.004),
             gable_col, colors=(g_lo, g_hi, g_lo), uv_scale=(3.0, 2.5))
    triangle(out, (0.01, y_eave, 0.996), (0.99, y_eave, 0.996), (0.50, y_peak - 0.02, 0.996),
             gable_col, colors=(g_lo, g_lo, g_hi), uv_scale=(3.0, 2.5))
    # Attic louver vent on both gable ends
    for z_v, dz in ((0.0, -0.008), (0.996, 0.008)):
        z0, z1 = min(z_v, z_v + dz), max(z_v, z_v + dz)
        box(out, (0.455, 0.44, z0), (0.545, 0.66, z1), 0x353c40, uv_scale=(1.0, 1.0))
    # Continuous left (-X) and right (+X) pitched roof slopes with slope-aligned tile/seam UVs
    c_eave = shade(roof_col, 0.86)
    c_peak = shade(roof_col, 1.06, warm=0.2)
    quad(
        out,
        (xL, y_eave, zF), (xL, y_eave, zB), (0.50, y_peak, zB), (0.50, y_peak, zF),
        roof_col,
        uvs=((0.0, 0.0), (4.0, 0.0), (4.0, 3.0), (0.0, 3.0)),
        colors=(c_eave, c_eave, c_peak, c_peak),
    )
    quad(
        out,
        (1.0 - xL, y_eave, zB), (1.0 - xL, y_eave, zF), (0.50, y_peak, zF), (0.50, y_peak, zB),
        roof_col,
        uvs=((0.0, 0.0), (4.0, 0.0), (4.0, 3.0), (0.0, 3.0)),
        colors=(c_eave, c_eave, c_peak, c_peak),
    )
    # Gable raking bargeboards along front and back slopes
    c_barge = shade(eaves_col, 0.82)
    for z0, z1, front in ((zF, 0.004, True), (0.996, zB, False)):
        if front:
            quad(out, (xL, y_eave - 0.03, z0), (0.50, y_peak - 0.04, z0),
                 (0.50, y_peak, z0), (xL, y_eave, z0), eaves_col, colors=(c_barge,) * 4)
            quad(out, (0.50, y_peak - 0.04, z0), (xR, y_eave - 0.03, z0),
                 (xR, y_eave, z0), (0.50, y_peak, z0), eaves_col, colors=(c_barge,) * 4)
        else:
            quad(out, (0.50, y_peak - 0.04, z1), (xL, y_eave - 0.03, z1),
                 (xL, y_eave, z1), (0.50, y_peak, z1), eaves_col, colors=(c_barge,) * 4)
            quad(out, (xR, y_eave - 0.03, z1), (0.50, y_peak - 0.04, z1),
                 (0.50, y_peak, z1), (xR, y_eave, z1), eaves_col, colors=(c_barge,) * 4)
    # Raised ridge cap / zinc ridge vent
    box(out, (0.474, y_peak - 0.03, zF), (0.526, 1.02, zB), ridge_col,
        uv_scale=(1.0, 4.0), ao_bottom=0.84, ao_top=1.06)


def _pitched_hip(out, is_zinc):
    roof_col = PALETTE["hip_zinc" if is_zinc else "hip_roof"]
    ridge_col = 0x3e4950 if is_zinc else 0x6e3527
    eaves_col = 0x41494f if is_zinc else 0x543c32
    xL, xR = -0.025, 1.025
    zF, zB = -0.025, 1.025
    y_eave = 0.18
    y_peak = 0.98
    box(out, (xL, 0.0, zF), (xR, y_eave, zB), eaves_col,
        uv_scale=(4.0, 1.0), ao_bottom=0.62, ao_top=0.94)
    c_eave = shade(roof_col, 0.86)
    c_peak = shade(roof_col, 1.06, warm=0.2)
    r0 = (0.38, y_peak, 0.50)
    r1 = (0.62, y_peak, 0.50)
    # Front (-Z) and Back (+Z) trapezoidal hip slopes
    quad(out, (xL, y_eave, zF), (r0[0], y_peak, r0[2]), (r1[0], y_peak, r1[2]), (xR, y_eave, zF),
         roof_col, uvs=((0.0, 0.0), (1.4, 2.6), (2.6, 2.6), (4.0, 0.0)),
         colors=(c_eave, c_peak, c_peak, c_eave))
    quad(out, (xR, y_eave, zB), (r1[0], y_peak, r1[2]), (r0[0], y_peak, r0[2]), (xL, y_eave, zB),
         roof_col, uvs=((0.0, 0.0), (1.4, 2.6), (2.6, 2.6), (4.0, 0.0)),
         colors=(c_eave, c_peak, c_peak, c_eave))
    # Left (-X) and Right (+X) triangular hip slopes
    triangle(out, (xL, y_eave, zB), (r0[0], y_peak, r0[2]), (xL, y_eave, zF),
             roof_col, uvs=((0.0, 0.0), (2.0, 2.6), (4.0, 0.0)),
             colors=(c_eave, c_peak, c_eave))
    triangle(out, (xR, y_eave, zF), (r1[0], y_peak, r1[2]), (xR, y_eave, zB),
             roof_col, uvs=((0.0, 0.0), (2.0, 2.6), (4.0, 0.0)),
             colors=(c_eave, c_peak, c_eave))
    box(out, (0.35, y_peak - 0.03, 0.472), (0.65, 1.02, 0.528), ridge_col,
        uv_scale=(2.0, 1.0), ao_bottom=0.84, ao_top=1.06)


def module(kind):
    out = []
    color = PALETTE[kind]

    if kind in ("gable_roof", "gable_zinc"):
        _pitched_gable(out, kind == "gable_zinc")
        return out
    if kind in ("hip_roof", "hip_zinc"):
        _pitched_hip(out, kind == "hip_zinc")
        return out
    if kind.startswith("deck"):
        _bridge_deck(out, kind, color)
        return out

    if kind == "rail":
        # Concrete Jersey barrier base + twin galvanized steel bridge rails on stanchions
        box(out, (0.0, 0.0, 0.06), (1.0, 0.46, 0.94), 0x868279,
            uv_scale=(3.0, 1.5), ao_bottom=0.76, ao_top=1.02)
        for i in range(4):
            px = 0.08 + i * 0.26
            box(out, (px, 0.46, 0.34), (px + 0.055, 1.0, 0.66), 0x555d62,
                uv_scale=(1.0, 2.0), ao_bottom=0.84, ao_top=1.02)
        for y0, y1 in ((0.64, 0.75), (0.88, 1.0)):
            box(out, (0.0, y0, 0.28), (1.0, y1, 0.72), color,
                uv_scale=(3.0, 1.0), ao_bottom=0.88, ao_top=1.05)
        return out

    if kind == "chimney":
        box(out, (0.0, 0.0, 0.0), (1.0, 0.84, 1.0), color,
            uv_scale=(2.0, 2.4), ao_bottom=0.74, ao_top=1.0)
        # Corbeled stone cap + dark recessed flue interior
        box(out, (-0.05, 0.84, -0.05), (1.05, 0.95, 1.05), 0x8e867b,
            uv_scale=(2.0, 1.0), ao_bottom=0.78, ao_top=1.04)
        box(out, (0.18, 0.95, 0.18), (0.82, 1.04, 0.82), 0x824738,
            uv_scale=(1.5, 1.0), ao_bottom=0.85, ao_top=1.02)
        box(out, (0.28, 1.02, 0.28), (0.72, 1.055, 0.72), 0x222326, uv_scale=(1.0, 1.0))
        return out

    if kind == "window":
        # Explicit 3D protruding window casement block (Kamenets)
        box(out, (0.0, 0.0, 0.0), (1.0, 1.0, 0.42), 0x9b9080,
            uv_scale=(2.0, 2.0), ao_bottom=0.82, ao_top=1.02)
        for side in (0, 1):
            zf = 0.42 if side else -0.018
            if side:
                box(out, (0.08, 0.10, 0.42), (0.92, 0.90, 0.78), 0x243844,
                    uv_scale=(2.0, 2.0), ao_bottom=0.78, ao_top=1.05)
                box(out, (0.47, 0.10, 0.78), (0.53, 0.90, 0.92), 0xcac0ad, uv_scale=(1.0, 2.0))
                box(out, (0.08, 0.58, 0.78), (0.92, 0.64, 0.90), 0xcac0ad, uv_scale=(2.0, 1.0))
                # Top & side casing + bottom projecting stone sill
                box(out, (0.0, 0.90, 0.42), (1.0, 1.0, 0.96), 0xa89c8a, uv_scale=(2.0, 1.0))
                box(out, (0.0, 0.0, 0.42), (1.0, 0.11, 1.02), 0xb8ac98,
                    uv_scale=(2.0, 1.0), ao_bottom=0.72, ao_top=1.05)
                box(out, (0.0, 0.10, 0.42), (0.09, 0.90, 0.92), 0xa09483, uv_scale=(1.0, 2.0))
                box(out, (0.91, 0.10, 0.42), (1.0, 0.90, 0.92), 0xa09483, uv_scale=(1.0, 2.0))
            else:
                # Symmetric glass & mullions so either block orientation renders cleanly
                box(out, (0.08, 0.10, zf), (0.92, 0.90, 0.0), 0x243844, uv_scale=(2.0, 2.0))
                box(out, (0.47, 0.10, zf - 0.01), (0.53, 0.90, zf), 0xcac0ad, uv_scale=(1.0, 2.0))
        return out

    if kind == "door":
        # Explicit 3D paneled timber door with stone architrave & threshold
        box(out, (0.0, 0.0, 0.0), (1.0, 1.0, 1.0), 0x968b7c,
            uv_scale=(2.0, 2.5), ao_bottom=0.76, ao_top=1.02)
        for z0, z1 in ((-0.015, 0.005), (0.92, 1.02)):
            box(out, (0.10, 0.05, z0), (0.90, 0.91, z1), color,
                uv_scale=(2.0, 2.5), ao_bottom=0.74, ao_top=1.0)
            for px0, px1 in ((0.16, 0.46), (0.54, 0.84)):
                box(out, (px0, 0.11, z0 - 0.004), (px1, 0.46, z1 + 0.004),
                    shade(color, 0.84), uv_scale=(1.0, 1.5))
                box(out, (px0, 0.53, z0 - 0.004), (px1, 0.74, z1 + 0.004),
                    shade(color, 0.88), uv_scale=(1.0, 1.0))
            # Upper glazed transom light
            box(out, (0.16, 0.79, z0 - 0.004), (0.84, 0.88, z1 + 0.004),
                0x263944, uv_scale=(2.0, 0.5))
        box(out, (-0.02, 0.0, -0.02), (1.02, 0.055, 1.03), 0x7c7870, uv_scale=(2.0, 1.0))
        return out

    if kind == "stone":
        box(out, (0.0, 0.0, 0.0), (1.0, 0.86, 1.0), color,
            uv_scale=(3.0, 1.5), ao_bottom=0.72, ao_top=0.98)
        box(out, (0.0, 0.86, 0.0), (1.0, 1.0, 1.0), shade(color, 1.08),
            uv_scale=(3.0, 0.6), ao_bottom=0.90, ao_top=1.04)
        return out

    # Base structural volume with vertical ground-contact AO gradient
    box(out, (0.0, 0.0, 0.0), (1.0, 1.0, 1.0), color,
        uv_scale=(2.5, 2.5), ao_bottom=0.80, ao_top=1.02)

    if kind in ("roof", "zinc"):
        rib_col = 0x41494e if kind == "zinc" else 0x693528
        for i in range(5):
            rx = 0.08 + i * 0.205
            box(out, (rx, 1.0, 0.0), (rx + 0.016, 1.024, 1.0), rib_col, uv_scale=(1.0, 3.0))
        box(out, (0.0, 1.0, 0.0), (1.0, 1.015, 0.016), 0x383e44, uv_scale=(3.0, 1.0))
        for z0, z1 in ((-0.004, 0.0), (1.0, 1.004)):
            box(out, (0.0, 0.04, z0), (1.0, 0.30, z1), 0x4a3d36, uv_scale=(3.0, 1.0))
        return out

    if kind == "frame":
        box(out, (0.0, 0.88, 0.0), (1.0, 1.004, 1.0), shade(color, 1.10), uv_scale=(2.0, 2.0))
        return out

    if kind == "pier":
        box(out, (0.0, 0.0, 0.0), (1.0, 0.14, 1.004), 0x69655d,
            uv_scale=(2.5, 1.0), ao_bottom=0.72, ao_top=0.95)
        box(out, (0.0, 0.90, 0.0), (1.0, 1.0, 1.006), 0x706e68, uv_scale=(2.5, 1.0))
        for side in (0, 1):
            zf = 1.0 if side else -0.008
            box(out, (0.0, 0.75, zf), (1.0, 0.81, zf + 0.008), 0xb5843c, uv_scale=(2.0, 0.5))
            for px in (0.03, 0.87):
                box(out, (px, 0.14, zf), (px + 0.10, 0.90, zf + 0.007), 0x77736b, uv_scale=(1.0, 2.5))
        return out

    # Building wall modules (`wall`, `wall_plain`, `hangar`, `hangar_plain`, `masonry`, `masonry_plain`, `brick`):
    # Local +Z (`z = 1.0`) is ALWAYS oriented outward by `world_bindings.rs`; `-Z` faces interior rooms!
    plinth_h = 0.20 if kind.startswith("hangar") else 0.14
    plinth_col = 0x5d6162 if kind.startswith("hangar") else 0x6a655d
    cornice_col = 0x4b5256 if kind.startswith("hangar") else (0xa89d8c if kind == "brick" else 0x5e5a53)

    # Exterior (+Z) plinth, cornice, and flush corner pilasters (clamped strictly to x in [0.004, 0.996])
    box(out, (0.002, 0.0, 1.0), (0.998, plinth_h, 1.008), plinth_col,
        uv_scale=(3.0, 1.0), ao_bottom=0.72, ao_top=0.96)
    box(out, (0.002, 0.91, 1.0), (0.998, 1.0, 1.012), cornice_col,
        uv_scale=(3.0, 0.6), ao_bottom=0.82, ao_top=1.04)

    # Clean interior (-Z) dado & ceiling beam (zero exterior windows inside open hangars!)
    box(out, (0.002, 0.0, -0.004), (0.998, plinth_h * 0.8, 0.0), shade(plinth_col, 0.86),
        uv_scale=(3.0, 1.0), ao_bottom=0.70, ao_top=0.92)

    if kind in ("masonry_plain", "brick"):
        # Historic stone stringcourse & corner quoins without colliding fake windows
        box(out, (0.002, 0.52, 1.0), (0.998, 0.555, 1.007),
            0xa89d8c if kind == "brick" else 0x827768, uv_scale=(3.0, 0.4))
        for qx in (0.004, 0.946):
            box(out, (qx, plinth_h, 1.0), (qx + 0.050, 0.91, 1.007),
                0xa29787 if kind == "brick" else 0x817667, uv_scale=(0.6, 2.5))
        return out

    if kind.endswith("_plain"):
        # Lintel / spandrel / subdivided damaged wall remnant: clean architectural belt course, no squished windows
        box(out, (0.004, plinth_h, 1.0), (0.044, 0.91, 1.006), shade(color, 0.86), uv_scale=(0.5, 2.0))
        box(out, (0.956, plinth_h, 1.0), (0.996, 0.91, 1.006), shade(color, 0.86), uv_scale=(0.5, 2.0))
        return out

    # Full-story outward (+Z) windowed bay (`wall`, `hangar`, `masonry`)
    pilaster_col = 0x616a6d if kind == "hangar" else 0x7b7163
    sill_col = 0x9aa2a4 if kind == "hangar" else 0xc4b8a3
    frame_col = 0x454c4f if kind == "hangar" else 0x524e48
    win_y = 0.50 if kind == "hangar" else 0.34
    win_h = 0.33 if kind == "hangar" else 0.42
    for px in (0.004, 0.482, 0.960):
        box(out, (px, plinth_h, 1.0), (px + 0.036, 0.91, 1.010), pilaster_col,
            uv_scale=(0.5, 2.5), ao_bottom=0.84, ao_top=1.0)
    for wx in (0.125, 0.605):
        _casement_window(out, wx, win_y, 0.27, win_h, 1.0, frame_col, sill_col)
    # Freestanding solid masonry blocks (e.g. cupolas/towers) also carry end-face windows when deep
    if kind == "masonry":
        for wx in (0.125, 0.605):
            _casement_window(out, wx, win_y, 0.27, win_h, -0.020, frame_col, sill_col)
    return out
