"""UV-mapped, vertex-AO-shaded architectural modules. Interior tile seams stay flush in [0, 1]."""
import math

from .geometry import box, quad, shade, triangle


PALETTE = dict(
    wall=0xfff4e5,
    wall_plain=0xfff4e5,
    masonry=0xf4ece2,
    masonry_plain=0xf4ece2,
    brick=0xe5a487,
    stone=0xdededb,
    chimney=0xcdc3b5,
    roof=0xfff3e8,
    gable_roof=0xfff3e8,
    hip_roof=0xfff3e8,
    zinc=0xdceaf5,
    gable_zinc=0xdceaf5,
    hip_zinc=0xdceaf5,
    deck=0xeeeeee,
    deck_center=0xeeeeee,
    deck_line=0xeeeeee,
    deck_edge=0xeeeeee,
    pier=0xded8d2,
    rail=0xdce1e4,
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


def _eaves(out, z0, z1, height, color):
    # Recessed soffit, shadow line and projecting drip edge within the old overhang.
    for inset, bottom, top, value in ((.021, 0, height-.064, .67),
                                      (.009, height-.064, height-.021, 1.0),
                                      (0, height-.021, height, 1.34)):
        box(out, (-.025+inset, bottom, z0+inset), (1.025-inset, top, z1-inset),
            shade(color, value), uv_scale=(4, 1), ao_bottom=.72,
            skip_faces=((1, 1),) if top < height else ())


def _ridge(out, start, end, width, rise, color):
    """Fold a metal or tile cap over a horizontal ridge or sloping hip."""
    dx, dz = end[0]-start[0], end[2]-start[2]
    length = math.hypot(dx, dz)
    # The section runs from the left skirt over the crown to the right skirt.
    def section(x, y, z):
        return [(x+dz*w/length, y+h, z-dx*w/length)
                for w, h in ((-width, -.055), (-width, .004), (0, rise),
                             (width, .004), (width, -.055))]

    a, b = section(*start), section(*end)
    for i in range(4):
        quad(out, a[i], b[i], b[i+1], a[i+1], shade(color, (.78, 1.17, 1.08, .83)[i]),
             uv_scale=(4, 1))
    for i in range(1, 4):
        triangle(out, a[0], a[i], a[i+1], color)
        triangle(out, b[0], b[i+1], b[i], color)


def _stack(out, x, z, bottom, top, metal):
    # Corbel, throat and projecting coping around a dark flue. WKM3 assigns
    # one surface per roof, so masonry and flashing use vertex tints.
    shaft = 0x929DA2 if metal else 0xC68A6F
    for radius, y0, y1, color in (
            (.041, bottom, top-.103, shaft), (.048, top-.103, top-.076, shade(shaft, .76)),
            (.040, top-.076, top-.037, shaft), (.054, top-.037, top-.008, 0xC3BAB0),
            (.029, top-.008, top, 0x29292B)):
        box(out, (x-radius, y0, z-radius), (x+radius, y1, z+radius),
            color, uv_scale=(3, 3), ao_bottom=.66)


def _dormer(out, gable, metal):
    # Local +Z points down the roof pitch. Bury the rear edge in the slope.
    def p(x, y, z):
        return (.5+z, y, .31-x) if gable else (.53-x, y, .5-z)

    casing = 0x96A3AA if metal else 0xB99D83
    cap = 0x46525B if metal else 0x914932
    face = .328
    left, right = p(-.085, .43, face), p(.085, .43, face)
    a, b = p(-.085, .702, face), p(.085, .702, face)
    quad(out, left, right, b, a, casing)
    triangle(out, a, b, p(0, .802, face), casing)
    for side in (-1, 1):
        x = .085*side
        panel = [p(x, .43, face), p(x, .43, .105), p(x, .702, .105), p(x, .702, face)]
        slope = [p(0, .802, .352), p(.102*side, .682, .352),
                 p(.102*side, .682, .105), p(0, .802, .105)]
        quad(out, *(panel if side > 0 else panel[::-1]), casing)
        quad(out, *(slope if side > 0 else slope[::-1]), cap, uv_scale=(4, 3))
    for w, y0, y1, depth, tint in ((.058, .52, .677, .332, 0x303C42),
                                    (.061, .557, .571, .339, casing),
                                    (.061, .612, .626, .339, casing)):
        corners = list(zip(p(-w, y0, face), p(w, y1, depth)))
        box(out, tuple(map(min, corners)), tuple(map(max, corners)), tint,
            skip_faces=((0, 0),) if gable else ((2, 1),))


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
    _eaves(out, zF, zB, y_eave, eaves_col)
    # Triangular gable end walls at z = 0.004 and z = 0.996
    g_lo = shade(gable_col, 0.86)
    g_hi = shade(gable_col, 1.02)
    triangle(out, (xL, y_eave, 0.004), (0.50, y_peak, 0.004), (xR, y_eave, 0.004),
             gable_col, colors=(g_lo, g_hi, g_lo), uv_scale=(3.0, 2.5))
    triangle(out, (xL, y_eave, 0.996), (xR, y_eave, 0.996), (0.50, y_peak, 0.996),
             gable_col, colors=(g_lo, g_lo, g_hi), uv_scale=(3.0, 2.5))
    # Attic louver vent on both gable ends
    for z_v, dz in ((0.004, -0.012), (0.996, 0.008)):
        z0, z1 = min(z_v, z_v + dz), max(z_v, z_v + dz)
        box(out, (0.455, 0.44, z0), (0.545, 0.66, z1), 0x353c40, uv_scale=(1.0, 1.0))
    # Continuous left (-X) and right (+X) pitched roof slopes with slope-aligned tile/seam UVs
    c_eave = shade(roof_col, 0.86)
    c_peak = shade(roof_col, 1.06, warm=0.2)
    quad(
        out,
        (xL, y_eave, zF), (xL, y_eave, zB), (0.50, y_peak, zB), (0.50, y_peak, zF),
        roof_col,
        uvs=((0.0, 0.0), (4.0, 0.0), (4.0, -3.0), (0.0, -3.0)),
        colors=(c_eave, c_eave, c_peak, c_peak),
    )
    quad(
        out,
        (1.0 - xL, y_eave, zB), (1.0 - xL, y_eave, zF), (0.50, y_peak, zF), (0.50, y_peak, zB),
        roof_col,
        uvs=((0.0, 0.0), (4.0, 0.0), (4.0, -3.0), (0.0, -3.0)),
        colors=(c_eave, c_eave, c_peak, c_peak),
    )
    # Gable raking bargeboards along front and back slopes
    c_barge = shade(eaves_col, 0.82)
    for z in (zF, zB):
        for x in (xL, xR):
            foot = x + (.5-x)*.04/(y_peak-y_eave)
            board = [(x, y_eave, z), (.5, y_peak, z), (.5, y_peak-.04, z), (foot, y_eave, z)]
            if (x == xL) == (z == zB):
                board.reverse()
            quad(out, *board, c_barge)
    # Raised ridge cap / zinc ridge vent
    _ridge(out, (.5, y_peak, zF+.002), (.5, y_peak, zB-.002), .029, .04, ridge_col)


def _pitched_hip(out, is_zinc):
    roof_col = PALETTE["hip_zinc" if is_zinc else "hip_roof"]
    ridge_col = 0x3e4950 if is_zinc else 0x6e3527
    eaves_col = 0x41494f if is_zinc else 0x543c32
    xL, xR = -0.025, 1.025
    zF, zB = -0.025, 1.025
    y_eave = 0.18
    y_peak = 0.98
    _eaves(out, zF, zB, y_eave, eaves_col)
    c_eave = shade(roof_col, 0.86)
    c_peak = shade(roof_col, 1.06, warm=0.2)
    r0 = (0.38, y_peak, 0.50)
    r1 = (0.62, y_peak, 0.50)
    # Front (-Z) and Back (+Z) trapezoidal hip slopes
    quad(out, (xL, y_eave, zF), (r0[0], y_peak, r0[2]), (r1[0], y_peak, r1[2]), (xR, y_eave, zF),
         roof_col, uvs=((0.0, 0.0), (1.4, -2.6), (2.6, -2.6), (4.0, 0.0)),
         colors=(c_eave, c_peak, c_peak, c_eave))
    quad(out, (xR, y_eave, zB), (r1[0], y_peak, r1[2]), (r0[0], y_peak, r0[2]), (xL, y_eave, zB),
         roof_col, uvs=((0.0, 0.0), (1.4, -2.6), (2.6, -2.6), (4.0, 0.0)),
         colors=(c_eave, c_peak, c_peak, c_eave))
    # Left (-X) and Right (+X) triangular hip slopes
    triangle(out, (xL, y_eave, zB), (r0[0], y_peak, r0[2]), (xL, y_eave, zF),
             roof_col, uvs=((0.0, 0.0), (2.0, -2.6), (4.0, 0.0)),
             colors=(c_eave, c_peak, c_eave))
    triangle(out, (xR, y_eave, zF), (r1[0], y_peak, r1[2]), (xR, y_eave, zB),
             roof_col, uvs=((0.0, 0.0), (2.0, -2.6), (4.0, 0.0)),
             colors=(c_eave, c_peak, c_eave))
    _ridge(out, (.36, y_peak, .5), (.64, y_peak, .5), .028, .04, ridge_col)
    for x, end in ((-.011, r0), (1.011, r1)):
        for z in (-.007, 1.007):
            _ridge(out, (x, .207, z), end, .016, .023, ridge_col)


# Rectangles are inset from the five measured horizontal strip boundaries.
PLINTH = (.008, .008, .992, .192)
ARMOR = (.008, .206, .992, .394)
BAY = (.008, .407, .992, .594)
CONDUIT = (.008, .608, .992, .648)
HAZARD = (.008, .664, .992, .690)
TRUSS = (.008, .709, .992, .748)
CAP = (.008, .807, .992, .992)


def _industrial(kind):
    out = []

    def part(lo, hi, rect, bottom=.89, tint=0xFFFFFF):
        box(out, lo, hi, tint, uv_rect=rect, ao_bottom=bottom)

    if kind == "frame":
        part((0, 0, 0), (1, .84, 1), TRUSS, .74)
        part((0, .84, 0), (1, 1, 1), HAZARD)
    elif kind == "door":
        part((0, 0, 0), (1, .075, 1), PLINTH, .59)
        part((.07, .075, .07), (.93, .91, .93), (.013, .417, .229, .592))
        for x in (0, .93):
            part((x, .075, 0), (x+.07, .91, 1), (.235, .21, .262, .39))
        part((0, .91, 0), (1, 1, 1), HAZARD)
    else:
        part((0, 0, 0), (1, .165, 1.012), PLINTH, .51)
        part((0, .165, 0), (1, .84, 1), ARMOR, .79)
        part((0, .84, 0), (1, .88, 1.012), CONDUIT)
        part((0, .88, 0), (1, .921, 1.009), TRUSS)
        part((0, .921, 0), (1, .951, 1.018), CAP)
        # A continuous raised monitor, with a recessed grille under its hood.
        part((.12, .951, .35), (.88, .964, .65), TRUSS, .63)
        part((.14, .964, .37), (.86, .988, .63), BAY, .56, 0x79868C)
        part((.11, .988, .34), (.89, 1, .66), CAP)
        # Buttresses flank the shutter. Keep the module mating edges flush.
        rib = (.235, .21, .262, .39)
        depth = 1.021 if kind == "hangar" else 1.018
        for x in (.012, .206, .756, .95):
            part((x, .165, 1), (x+.038, .84, depth-.005), rib, .68)
            part((x-.006, .165, 1), (x+.044, .274, depth), PLINTH, .64, 0xB6B8B8)
        part((.192, .778, 1), (.808, .835, depth-.001), TRUSS, .70)
        part((.188, .835, 1), (.812, .852, depth), CAP, .81)
        if kind == "hangar":
            part((.249, .165, 1), (.751, .746, 1.014), (.249, BAY[1], .75, BAY[3]))
            part((.246, .746, 1), (.754, .778, 1.019), HAZARD)
            part((.486, .165, 1.012), (.514, .746, depth), rib)
    return out


def _window():
    out = []
    # The single-material casing samples a non-emitting plaster patch inside
    # the ruined row. Both faces get a complete room behind physical mullions.
    def frame(lo, hi):
        box(out, lo, hi, 0xD4DAD8, uv_rect=(.304, .909, .334, .927), ao_bottom=.77)

    frame((0, 0, 0), (1, .09, 1.014))
    frame((0, .91, .01), (1, 1, 1))
    for x in (0, .925):
        frame((x, .09, .04), (x+.075, .91, .96))
    frame((.481, .09, .10), (.519, .91, .90))
    frame((.075, .625, .12), (.925, .66, .88))
    for front, cell in ((True, (2, 0)), (False, (1, 1))):
        x0, x1, z = (.075, .925, .73) if front else (.925, .075, .27)
        u, v = (c * .25 for c in cell)
        quad(out, (x0, .09, z), (x1, .09, z), (x1, .91, z), (x0, .91, z), 0xFFFFFF,
             uvs=((u+.006, v+.244), (u+.244, v+.244), (u+.244, v+.006), (u+.006, v+.006)))
    return out


def _vent(out, y, z):
    box(out, (.405, y, z), (.48, y+.17, z+.105), 0xB9B7AD, ao_bottom=.59)
    for h in (.17, .218):
        box(out, (.415, y+h, z+.01), (.47, y+h+.048, z+.095), 0x5D6767)
        box(out, (.394, y+h+.029, z-.009), (.49, y+h+.049, z+.114), 0xDDD9CF)


def module(kind):
    out = []
    if kind in ("hangar", "hangar_plain", "frame", "door"):
        return _industrial(kind)
    if kind == "window":
        return _window()
    color = PALETTE[kind]

    if kind.startswith(("gable_", "hip_")):
        gable = kind.startswith("gable_")
        is_zinc = kind.endswith("_zinc")
        (_pitched_gable if gable else _pitched_hip)(out, is_zinc)
        if is_zinc:
            # The scanned corrugations run along U. Turn only the roof slopes
            # so their ridges drain towards the eaves, leaving fascias intact.
            for i, v in enumerate(out):
                if .1 < v[4] < .99:
                    out[i] = (*v[:6], -v[7], v[6], v[8])
        if gable:
            _stack(out, .371, .73, .66, 1.082, is_zinc)
        else:
            _stack(out, .41, .661, .61, 1.094, is_zinc)
        _dormer(out, gable, is_zinc)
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

    if kind == "stone":
        box(out, (0.0, 0.0, 0.0), (1.0, 0.86, 1.0), color,
            uv_scale=(3.0, 1.5), ao_bottom=0.72, ao_top=0.98)
        box(out, (0.0, 0.86, 0.0), (1.0, 1.0, 1.0), shade(color, 1.08),
            uv_scale=(3.0, 0.6), ao_bottom=0.90, ao_top=1.04)
        return out

    # Base structural volume with vertical ground-contact AO gradient
    box(out, (0.0, 0.0, 0.0), (1.0, 1.0, 1.0), color,
        uv_scale=(2.5, 2.5), ao_bottom=0.63, ao_top=1.02)

    if kind in ("roof", "zinc"):
        if kind == "zinc":
            for i, v in enumerate(out):
                if v[4] > .99:
                    out[i] = (*v[:6], -v[7], v[6], v[8])
        if kind == "roof":
            _stack(out, .395, .67, 1, 1.267, False)
            for z0, z1 in ((-.004, .002), (.998, 1.004)):
                box(out, (0, .81, z0), (1, .94, z1), 0x7C5844,
                    uv_scale=(4, 1), ao_bottom=.63)
            _ridge(out, (.02, 1.041, .49), (.98, 1.041, .49), .038, .053, 0x9B5641)
        else:
            _vent(out, 1, .62)
        rib_col = 0x41494e if kind == "zinc" else 0x693528
        for i in range(5):
            rx = 0.08 + i * 0.205
            box(out, (rx, 1.0, 0.0), (rx + 0.016, 1.024, 1.0), rib_col, uv_scale=(1.0, 3.0))
        box(out, (0.0, 1.0, 0.0), (1.0, 1.015, 0.016), 0x383e44, uv_scale=(3.0, 1.0))
        for z0, z1 in ((-0.004, 0.0), (1.0, 1.004)):
            box(out, (0.0, 0.04, z0), (1.0, 0.30, z1), 0x4a3d36, uv_scale=(3.0, 1.0))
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

    # Full-story and plain wall modules.
    # Local +Z (`z = 1.0`) is ALWAYS oriented outward by `world_bindings.rs`; `-Z` faces interior rooms!
    plinth_h = 0.14
    plinth_col = 0x958D81
    cornice_col = 0xCDBBA8 if kind == "brick" else 0xA29D93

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

    # Full-story outward (+Z) windowed bay (`wall`, `masonry`)
    pilaster_col = 0x7b7163
    sill_col = 0xc4b8a3
    frame_col = 0x524e48
    win_y = 0.34
    win_h = 0.42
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
