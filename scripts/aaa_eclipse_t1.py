"""Eclipse T1. Run with the tools venv: python scripts/aaa_eclipse_t1.py
+X forward, +Y port, Z up. Dimensions in metres. No external mesh assets.
--out and --tex-size allow independent iteration builds. --audit-only reads VXM2.
"""
from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
import struct

import numpy as np
from PIL import Image
from scipy import ndimage

import aaa_blender_kit as kit
import vxm2_compile as vx

ROOT = Path("D:/rts-vox-aaa-20261219")
PIVOT_X, SPLIT = -.125, 1.4
BORE_Y, BORE_Z = 1.1, 1.7
LENGTH, MM = 6.84, 200
PITCH = MM / 1000
TITLE, CALLSIGN = "ECLIPSE T1", "ECL-01"
EMISSION = 5.4
MAPS = ("albedo", "normal", "orm", "emissive")


def materials(tiles, cache):
    import bpy
    armor = tiles / "eclipse_obsidian_albedo.jpg"
    tread = tiles / "track_tread_albedo.jpg"
    relief = tiles / "scifi_armor_height.jpg"
    for path in (armor, tread, relief):
        if not path.is_file():
            raise FileNotFoundError(path)
    # Reserve the second relief pattern for the power pack and recessed machinery.
    height, _ = kit.prepare_registered_detail_maps(relief, cache)

    def alloy(name, rgb, metal, rough, blend=.68, wear=.12, scale=.33,
              texture=armor, depth=.009):
        return kit.make_pbr_material(
            name, texture, cache, base_srgb=rgb, metallic=metal, roughness=rough,
            tex_scale=scale, texture_blend=blend, edge_wear=wear,
            edge_srgb=(.61, .64, .68), bump_strength=.5, bump_distance=depth)

    def light(name, green, blue, power):
        return kit.make_pbr_material(name, emissive_srgb=(1, green/255, blue/255),
                                     emissive_strength=power)

    m = {
        "shell": alloy("obsidian", (.277, .266, .265), .37, .53, .72, .092, .27, depth=.014),
        "facet": alloy("titanium", (.353, .343, .342), .48, .44, .68, .12, .29, depth=.013),
        "shadow": alloy("black_oxide", (.159, .146, .143), .38, .56, .69, .063),
        "steel": alloy("brushed_gunmetal", (.48, .49, .505), .78, .29, .45, .16, .54),
        "iron": alloy("machinery", (.29, .285, .29), .63, .41, .56, .11, .65),
        "well": alloy("recess", (.077, .081, .092), .31, .68, .58, .03, .57),
        "track": alloy("tread_steel", (.235, .226, .22), .56, .48, .72, .12, .48, tread),
        "pad": alloy("vulcanized", (.101, .108, .116), .08, .83, .61, .03, .53, tread),
        "team": alloy("team_iff", (.86, .88, .91), .23, .42, .25, .055),
        "red": light("fracture", 34, 20, .92),
        "hot": light("optronic", 69, 24, 1),
        "dim": light("induction", 16, 8, .136),
        "hub": light("rotor_heat", 10, 5, .059),
    }
    nodes = m["iron"].node_tree.nodes
    bump = next(n for n in nodes if n.type == "BUMP")
    sampler = bump.inputs["Height"].links[0].from_node
    sampler.image = bpy.data.images.load(str(height), check_existing=True)
    sampler.image.colorspace_settings.name = "Non-Color"
    return m


class Tank:
    def __init__(self, mats):
        self.m = mats
        self.parts = []
        self.group = "hull_"

    def add(self, obj):
        self.parts.append(obj)
        return obj

    def box(self, name, mat, center, size, b=.009):
        lo = tuple(p - s/2 for p, s in zip(center, size))
        hi = tuple(p + s/2 for p, s in zip(center, size))
        return self.add(kit.make_box(self.group + name, lo, hi, self.m[mat], b))

    def beam(self, name, mat, a, b, w, h, bevel=.004, up=(0, 0, 1)):
        return self.add(kit.make_oriented_box(self.group + name, a, b, w, h,
                                              self.m[mat], bevel, up_hint=up))

    def spin(self, name, mat, origin, axis, profile, n=16, cap=True):
        return self.add(kit.make_lathe(self.group + name, profile, origin, axis,
                                       n, self.m[mat], cap_ends=cap))

    def shell(self, name, mat, rings, bevel=.016):
        return self.add(kit.make_loft(self.group + name, rings, self.m[mat], bevel=bevel))

    def plate(self, name, mat, face, delta, bevel=.006):
        back = [tuple(a+b for a, b in zip(p, delta)) for p in face]
        return self.shell(name, mat, [back, face], bevel)

    def disk(self, name, mat, xy, profile, n=32):
        return self.spin(name, mat, (*xy, 0), "Z", profile, n)

    def running_gear(self, s):
        y = 1.433*s
        # The link pitch is uniform on the two straight runs and the two half arcs.
        a, r, h = 2.36, .384, .446
        self.box("bogie_rail", "well", (0, y, .515), (4.87, .43, .53), .07)
        self.beam("return", "pad", (-a, y, .8), (a, y, .8), .682, .115)
        for i in range(26):
            x = -a + (i+.5)*2*a/26
            self.box("shoe", "track", (x, y, .05), (.173, .712, .10), .009)
        for end in (-1, 1):
            for i in range(8):
                t = (i+.5)*math.pi/8
                u, v = end*math.sin(t), -math.cos(t)
                x, z = a*end+r*u, h+r*v
                # Extruded link lies tangent to the belt, with a chevron rubber insert.
                def at(d, side, lift):
                    return (x-v*d+u*lift, y+side, z+u*d+v*lift)
                self.beam("wrap_link", "track", at(-.074, 0, 0), at(.074, 0, 0),
                          .71, .085, .009, (u, 0, v))
                for j in (-1, 1):
                    self.beam("chevron", "pad", at(.016, .012*j, .046),
                              at(-.015, .266*j, .046), .088, .027, .005, (u, 0, v))
                    self.beam("hinge", "iron", at(-.052, .314*j, .043),
                              at(.054, .314*j, .043), .063, .034, .005, (u, 0, v))
        for i, x in enumerate((-a, -1.6, -.96, -.32, .32, .96, 1.6, a)):
            end = i in (0, 7)
            z, rad = (h, .349) if end else (.383, .29)
            def wheel(name, mat, profile, n=16, cap=True):
                return self.spin(name, mat, (x, y, z), "Y",
                                 [(s*d, k*rad) for d, k in profile], n, cap)
            wheel("tyre", "pad", [(-.31, .96), (-.27, 1), (.27, 1), (.317, .95)])
            wheel("rim", "iron", [(.299, .86), (.336, .87), (.344, .76), (.328, .69)])
            wheel("dish", "shadow", [(.324, .7), (.34, .66), (.34, .49), (.354, .43)])
            wheel("rotor", "dim" if end else "hub",
                  [(.339, .64), (.343, .632), (.343, .585), (.339, .58)], 20, False)
            wheel("hub", "steel", [(.342, .41), (.373, .37), (.38, .285)], 10)
            wheel("lock", "well", [(.379, .22), (.39, .21)], 6)
            if end:
                wheel("idler", "iron", [(-.343, .77), (-.317, .86), (-.304, .8)])
                wheel("drive", "dim", [(-.351, .62), (-.352, .53)], cap=False)
                for k in range(8):
                    t = k*math.pi/4
                    self.spin("lug", "steel", (x+.26*math.cos(t), y, z+.26*math.sin(t)),
                              "Y", [(s*.328, .026), (s*.351, .023)], 6)
            self.beam("arm", "iron", (x-.17, s*1.14, .64), (x, s*1.395, z), .14, .12)
        self.box("track_shadow", "well", (0, s*1.72, .79), (4.95, .18, .24))

    def skirt(self, s):
        # Skewed section planes leave a deep, faceted gap for the luminous gasket.
        stations = [(-2.87, .95, .725, 1.72, .04), (-2.03, 1.235, .51, 1.91, .39),
                    (-.91, 1.315, .445, 1.94, -.29), (.59, 1.318, .44, 1.94, .46),
                    (1.84, 1.216, .525, 1.915, -.34), (2.99, .892, .758, 1.755, -.13)]

        def section(st, shift=0, inset=0):
            x, top, low, w, skew = st
            def pt(f, y, z):
                return (x + shift + f*skew, s*y, z)
            return [pt(0, .963, top-.086), pt(.12, 1.216, top-inset),
                    pt(.39, w-.246, top-.036-inset),
                    pt(.59, w-inset, top-.228 if top-low > .25 else top-.064),
                    pt(1, w-.098-inset, low), pt(.7, 1.619-inset, low+.006),
                    pt(.19, 1.51, min(top-.09, .865)), pt(0, .963, min(top-.12, .794))]
        for i, (a, b) in enumerate(zip(stations, stations[1:])):
            self.shell("swept_skirt", ("shadow", "shell", "facet", "shell", "facet")[i],
                       [section(a, .019), section(b, -.019)], .012)
            if 1 <= i <= 3:
                # Triangular applique facets converge along a shallow outboard knuckle.
                a0, a1 = np.array(section(a, .042)[3:5])
                b0, b1 = np.array(section(b, -.042)[3:5])
                def flank(u, v, depth):
                    left = (1-v)*a0 + v*a1
                    right = (1-v)*b0 + v*b1
                    return (1-u)*left + u*right + [0, s*depth, 0]
                corners = [flank(u,v,.01) for u,v in
                           ((.015,.042),(.985,.042),(.985,.881),(.015,.881))]
                peak = flank(.66 if i%2 else .34, .395, .095)
                for j, mat in enumerate(("shell", "facet", "shadow", "shell")):
                    self.plate("diamond", mat, [corners[j], corners[(j+1)%4], peak],
                               (0, -s*.061, 0), .006)
                for u in (.09,.91):
                    self.spin("fastener", "iron", flank(u,.13,.028), "Y",
                              [(-s*.024,.022),(s*.011,.021)], 6)
                if i == 2:
                    for j in range(3):
                        u = .62 + .067*j
                        self.beam("service_notch", "well", flank(u,.699,.045),
                                  flank(u+.032,.811,.03), .037,.013,.002,(0,s,0))
        for i, st in enumerate(stations[1:-1]):
            self.shell("joint", "well", [section(st, -.044, .014), section(st, .044, .014)], .003)
            ring = section(st, inset=.008)
            for k in ([1, 2, 3] if i in (0, 3) else [2, 3]):
                a, b = np.array(ring[k]), np.array(ring[k+1])
                self.beam("plasma_joint", "red" if i in (0, 3) else "dim",
                          a+.045*(b-a), b-.10*(b-a), .015, .014, .002)
        for x, z, direction in [(2.907, .804, 1), (-2.829, .819, -1)]:
            self.box("marker_socket", "well", (x+.045*direction, s*1.413, z),
                     (.084, .47, .08), .012)
            self.box("marker", "hot", (x+.088*direction, s*1.413, z), (.012, .302, .019), .003)


    def hull(self):
        def cross(x, w, low, high):
            return [(x, y, z) for y, z in
                    [(-w+.18, low), (w-.18, low), (w, low+.14), (w, high-.115),
                     (w-.19, high), (-w+.19, high), (-w, high-.115), (-w, low+.14)]]
        self.shell("citadel", "shadow",
                   [cross(-2.885, .998, .425, 1.037), cross(-2.19, 1.108, .27, 1.16),
                    cross(1.71, 1.118, .265, 1.176), cross(2.94, .855, .492, .842)], .027)
        # Interleaved armoured diaphragms, floor, battery trunks and longitudinal spars.
        self.box("keel", "iron", (0, 0, .35), (4.72, 1.78, .135), .022)
        for i in range(13):
            x = -2.46 + .4*i
            self.box("bulkhead", "iron" if i%2 else "steel", (x, 0, .733),
                     (.107, 1.898, .648 if abs(x)<2 else .473), .024)
        for s in (-1, 1):
            self.box("spar", "shadow", (0, s*.832, .693), (5.27, .146, .508), .02)
            self.box("inner_pack", "iron", (-.24, s*.365, .677), (4.41, .61, .484), .036)
            for y in (.22, .58, .921):
                self.spin("conduit", "steel", (0, s*y, .966), "X", [(-2.36, .061), (1.96, .061)], 10)
            self.running_gear(s)
            self.skirt(s)
        # The crown ridge falls 310 mm per metre towards the knife-edge nose.
        self.shell("upper_glacis", "shell", [cross(-2.28, 1.17, .81, 1.217),
                    cross(-1.22, 1.183, .8, 1.302), cross(1.204, 1.184, .8, 1.307),
                    cross(2.973, .869, .598, .874)], .015)
        for s in (-1, 1):
            def plane(x, y, dz=0):
                return (x, s*y, 1.361 - .258*(x-1.21) - .052*y + dz)
            def panel(name, mat, points, lift=0, thickness=.087):
                self.plate(name, mat, [plane(x, y, lift) for x, y in points],
                           (-.016, 0, -thickness), min(.009, thickness*.23))
            panel("spear", "facet", [(1.24, .009), (1.24, .36), (2.12, .642),
                                    (3.027, .143), (3.055, .009)])
            panel("wing", "shell", [(1.24, .387), (1.24, 1.09), (2.59, 1.052),
                                   (2.162, .666)])
            panel("chin", "shell", [(2.146, .638), (2.616, 1.025),
                                   (2.962, .805), (3.04, .153)])
            for a, b in [((1.36, .412), (2.12, .654)), ((2.142, .649), (2.849, .257))]:
                self.beam("gasket", "well", plane(*a, -.022), plane(*b, -.022), .057, .026)
                self.beam("wedge_seam", "red", plane(*a, -.008), plane(*b, -.008), .014, .012, .002)
            panel("iff_arrow", "team", [(1.52, .723), (1.52, .944),
                                         (2.303, .938), (2.128, .82)], .009, .018)
            for i in range(4):
                x = 1.46+i*.109
                self.beam("recess", "well", plane(x, .12), plane(x+.035, .328), .062, .021, .003)
                self.beam("rib", "steel", plane(x-.022, .12, .014),
                          plane(x+.013, .328, .014), .018, .013, .002)
            # Louvers face backwards and downward, with hot ceramic throats under the blades.
            self.box("deck_well", "well", (-2.32, s*.593, 1.153), (1.106, .803, .129), .032)
            for i in range(9):
                x = -2.793+i*.117
                self.beam("louver", "iron", (x-.052, s*.589, 1.265),
                          (x+.042, s*.589, 1.22), .74, .041, .006)
                if i%3 == 0:
                    self.box("thermal", "dim", (x-.063, s*.583, 1.226), (.021, .613, .016), .002)
            self.box("exhaust", "well", (-2.877, s*.559, .831), (.099, .758, .41), .035)
            for i in range(4):
                z = .693+i*.088
                self.box("heat", "red" if i==3 else "dim", (-2.929, s*.559, z), (.012, .58, .018), .002)
                self.box("vane", "steel", (-2.921, s*.559, z+.037), (.062, .699, .029), .005)
            self.box("bumper", "iron", (-2.867, s*.523, .52), (.143, .941, .141), .032)
            self.spin("tow", "steel", (0, s*.717, .531), "X", [(-2.953, .098), (-2.852, .085)], 8)
        self.box("engine_spine", "facet", (-2.239, 0, 1.173), (1.307, .322, .191), .031)
        self.disk("bearing", "iron", (PIVOT_X, 0), [(1.248, 1.144), (1.33, 1.151), (1.376, 1.098)], 40)
        self.disk("bearing_race", "steel", (PIVOT_X, 0), [(1.365, .998), (SPLIT, .998)], 40)
        for i in range(28):
            t = math.tau*i/28
            self.disk("stud", "steel", (PIVOT_X+1.054*math.cos(t), 1.054*math.sin(t)),
                      [(1.369, .035), (1.393, .032)], 6)

    def cannon(self, s):
        y, z = s*BORE_Y, BORE_Z
        def profile(x, w, h, offset=0):
            return [(x, y+s*u*w, z+v*h+offset) for u, v in
                    [(-.72, -1), (.64, -1), (1, -.53), (1, .53), (.56, 1),
                     (-.73, 1), (-1, .72), (-1, -.64)]]
        self.shell("mantlet", "shadow",
                   [profile(-1.456,.227,.186,.012), profile(-1.21,.294,.256,.025),
                    profile(.38,.285,.248,.02), profile(.882,.204,.174)], .019)
        self.shell("mantlet_cap", "facet",
                   [profile(-1.381,.251,.192,.032), profile(-1.024,.315,.255,.03),
                    profile(-.285,.31,.247,.03), profile(-.157,.282,.235,.026)], .013)
        self.box("iff_side", "team", (-.764, y+s*.314, 1.762), (.57, .023, .109))
        self.box("iff_dash", "team", (-.36, y+s*.311, 1.762), (.078, .021, .109))
        self.box("iff_roof", "team", (-.722, y, 1.984), (.657, .192, .019), .005)
        for i in range(5):
            self.beam("breech_fin", "steel", (-.057+.09*i, y+s*.288, z-.089),
                      (.037+.09*i, y+s*.291, z+.128), .032, .027, .004, (0,s,0))
        def tube(name, mat, points, n=16, cap=True):
            return self.spin(name, mat, (0, y, z), "X", points, n, cap)
        tube("recoil", "steel", [(.676,.165), (.936,.165), (.976,.139), (1.365,.139)])
        tube("seal", "well", [(.962,.148), (1.077,.148)])
        tube("coil", "dim", [(1.005,.15), (1.034,.15)])
        tube("barrel", "iron", [(1.111,.118), (3.663,.109)], 20)
        jacket = self.shell("cooling_jacket", "facet",
                            [profile(1.108,.169,.171),profile(1.231,.184,.174),
                             profile(2.201,.158,.15),profile(2.296,.137,.138)], .009)
        for i in range(7):
            x = 1.316+i*.127
            cutter = kit.make_box("vent_tool", (x-.036,y-.28,z-.052),
                                  (x+.036,y+.28,z+.052), self.m["well"], .009)
            kit.boolean_cut(jacket, cutter)
        for i in (-1, 1):
            self.beam("rail", "steel", (1.161,y,z+i*.154), (3.603,y,z+i*.114),
                      .136,.059,.009)
            self.beam("flux_bed", "well", (2.241,y+i*.115,z), (3.593,y+i*.111,z), .041,.078)
            self.beam("flux", "red", (2.261,y+i*.136,z), (3.569,y+i*.132,z), .009,.019,.002)
        for x in (2.272, 3.406):
            tube("ferrule", "shadow", [(x-.04,.135),(x-.018,.157),(x+.052,.157),(x+.076,.134)])
        brake = self.shell("brake", "iron", [profile(3.49,.136,.132),
                           profile(3.589,.173,.162),profile(3.853,.173,.162),
                           profile(3.887,.151,.139)], .006)
        for x in (3.637, 3.745):
            kit.boolean_cut(brake, kit.make_box("slot", (x-.033,y-.245,z-.085),
                            (x+.033,y+.245,z+.085),self.m["well"], .006))
        kit.boolean_cut(brake, kit.make_lathe("bore", [(3.584,.096),(3.96,.096)],
                                             (0,y,z), "X", 16, self.m["well"]))
        tube("liner", "steel", [(3.876,.125),(3.89,.12),(3.89,.094),(3.81,.094)], 20, False)
        tube("bore_glow", "dim", [(3.664,.081),(3.677,.081)], 16)


    def turret(self):
        self.group = "turret_"
        self.disk("race", "shadow", (PIVOT_X, 0), [(SPLIT,.999),(1.433,1.022),(1.497,.99)], 40)
        # Three horizontal sections define the broad chine and the small stealth roof.
        def ring(z, stern, aft, beam, cheek, tip, half):
            side = [(stern,.62*beam), (aft,beam), (cheek,beam),
                    (tip-.16,half+.264), (tip,half)]
            return [(x,y,z) for x,y in side] + [(x,-y,z) for x,y in reversed(side)]
        self.shell("citadel", "shell", [ring(1.452,-1.56,-1.24,.873,.396,1.158,.315),
                   ring(1.629,-1.745,-1.31,1.012,.636,1.421,.346),
                   ring(1.994,-1.307,-1.094,.735,.289,.67,.242)], .021)
        self.box("bustle", "shadow", (-1.555,0,1.724), (.689,1.414,.389), .078)
        for i in range(-4,5):
            self.box("capacitor", "iron", (-1.821,.142*i,1.72), (.207,.118,.282), .023)
            self.box("terminal", "dim", (-1.926,.142*i,1.734), (.009,.055,.135), .003)
        for s in (-1,1):
            self.cannon(s)
            for x in (-.87,-.37,.13,.53):
                self.box("crossbrace", "iron", (x,s*.556,1.658), (.108,.96,.283), .016)
            self.box("breech", "iron", (-.184,s*.841,1.677), (1.504,.166,.187), .018)
            self.shell("cheek_fillet", "shadow", [
                [(x,s*y,z) for y,z in [(inner,1.633),(.994,1.599),(.99,high), (inner,high-.04)]]
                for x,inner,high in ((.196,.691,1.946),(.689,.588,1.832),(1.013,.598,1.716))], .009)
            def roof(x, y, extra=0):
                return (x, s*y, 2.008-.483*(x-.67)+extra)
            self.plate("visor", "facet", [roof(.658,.019),roof(.668,.269),
                       roof(1.244,.625),roof(1.408,.342),roof(1.412,.019)], (-.036,0,-.076))
            self.plate("swept_cheek","shell",[(.294,s*.737,2.003),(.645,s*.297,2.01),
                       (1.224,s*.65,1.745),(.636,s*.972,1.658)], (-.06,-s*.05,-.092), .012)
            self.beam("trim", "well", roof(.697,.303), roof(1.221,.629), .05,.028)
            self.beam("cheek_line", "red", roof(.734,.327,.015), roof(1.146,.583,.015), .012,.012,.002)
            self.plate("roof", "facet", [(-1.313,s*.422,2.016), (-1.06,s*.703,2.016),
                       (.281,s*.703,2.016), (.66,s*.266,2.016), (.66,s*.016,2.016),
                       (-1.297,s*.016,2.016)], (0,0,-.055), .01)
            for x0,x1 in ((-.982,-.81),(-.751,.232)):
                self.plate("roof_iff", "team", [(x0,s*.457,2.028),(x0-.121,s*.627,2.028),
                           (x1,s*.627,2.028), (x1+.121,s*.457,2.028)], (0,0,-.02), .004)
            for i in range(5):
                self.box("sink","well",(-1.196+i*.095,s*.217,2.017),(.054,.31,.023),.005)
            self.disk("aerial_shoe","steel",(-1.168,s*.609),[(1.914,.091),(2.024,.086),(2.093,.045)], 12)
            self.disk("whip","shadow",(-1.168,s*.609),[(2.077,.019),(2.19,.014),
                      (2.711 if s>0 else 2.585,.006)], 8)
        self.disk("hatch","shadow",(-.235,0),[(2.003,.382),(2.04,.375),(2.055,.33)],12)
        self.disk("lid","shell",(-.235,0),[(2.05,.293),(2.073,.277)],12)
        for i in range(10):
            t = math.tau*i/10
            self.disk("hatch_lock","iron",(-.235+.319*math.cos(t),.319*math.sin(t)),
                      [(2.046,.019),(2.063,.017)],6)
        self.box("handle_well","well",(-.106,0,2.073),(.105,.229,.018),.006)
        self.box("handle","steel",(-.105,0,2.089),(.029,.244,.029),.005)
        for i in (-1,1):
            self.box("hinge","steel",(-.503,i*.137,2.071),(.069,.129,.054))
        self.box("sight", "shadow", (.358,0,2.058), (.321,.542,.139), .033)
        self.box("slit", "well", (.518,0,2.054), (.036,.449,.076), .01)
        self.box("laser","hot",(.537,0,2.055),(.009,.354,.028),.002)
        self.box("brow","iron",(.409,0,2.114),(.312,.515,.045),.012)
        self.box("chin_socket", "well", (1.406,0,1.643), (.095,.638,.087), .013)
        self.box("chin_slit", "red", (1.454,0,1.642), (.012,.519,.019), .002)


def bake(out, tiles, size):
    import bpy
    kit.reset_scene()
    scene = bpy.context.scene
    scene.render.threads_mode = "FIXED"
    scene.render.threads = 4
    cp = bpy.context.preferences.addons["cycles"].preferences
    if scene.cycles.device != "GPU" or cp.compute_device_type != "OPTIX":
        raise RuntimeError("OptiX GPU required for Eclipse")
    tank = Tank(materials(tiles, out/"work"/"detail"))
    tank.hull()
    tank.turret()
    print(f"Eclipse: {len(tank.parts)} meshes", flush=True)
    kit.smart_uv_and_bake_pbr(tank.parts, out/"baked", tex_size=size,
                              turret_pivot=(PIVOT_X, 0, SPLIT),
                              default_smooth_angle=19, use_weighted_normals=True)




def assign(occ, dims, split):
    """Use Foundry's buried core and crown sensor, and route the actual port gun."""
    nx, _, nz = dims
    cells, core, _, _, _ = vx.assign_roles_and_finishes(occ, dims, split, nx/2)
    # The stock bore finder only scans two voxels either side of centre.
    y, z = math.floor(BORE_Z/PITCH), math.floor(nz/2 - BORE_Y/PITCH)
    start = nx//2
    end = max(x for x, cy, cz, _ in cells if (cy, cz) == (y, z)) + 1
    lane = {(x, y, z) for x in range(start, end)}
    if end-start < 19 or not lane.issubset({c[:3] for c in cells}):
        raise ValueError("Port bore is discontinuous or does not reach the muzzle")
    result, drive = [], []
    for x, cy, cz, code in cells:
        p = x, cy, cz
        if code & 15 in (vx.ROLE_WEAPON, vx.ROLE_ENGINE):
            code = vx.FINISH_PLATE*16 + vx.ROLE_ARMOUR
        if p in lane:
            code = vx.FINISH_GUN*16 + vx.ROLE_WEAPON
        # A compact 1.2 x 0.6 x 1.2 m rear power pack under the louver deck.
        if start-11 <= x < start-5 and 2 <= cy < 5 and nz//2-3 <= cz < nz//2+3:
            code = vx.FINISH_STEEL*16 + vx.ROLE_ENGINE
            drive.append(p)
        result.append((*p, code))
    mean = np.mean(drive, axis=0)
    fuel = min(drive, key=lambda p: sum((p-mean)**2))
    return result, core, fuel, [([start,y,z], [end,y+1,z+1], 0)]


def embed_maps(baked):
    """Replace the kit's glTF material stubs without re-exporting mesh data."""
    path = baked/"model.glb"
    data = path.read_bytes()
    length, kind = struct.unpack_from("<I4s", data, 12)
    if kind != b"JSON" or data[24+length:28+length] != b"BIN\0":
        raise ValueError("Expected a Blender GLB with JSON and binary chunks")
    doc = json.loads(data[20:20+length])
    if doc.get("images"):
        return
    buf = bytearray(data[28+length:])
    doc["images"], doc["textures"] = [], []
    for key in MAPS:
        png = (baked/(key+".png")).read_bytes()
        doc["images"].append(dict(name=key, bufferView=len(doc["bufferViews"]),
                                  mimeType="image/png"))
        doc["textures"].append(dict(source=len(doc["textures"])))
        doc["bufferViews"].append(dict(buffer=0, byteOffset=len(buf), byteLength=len(png)))
        buf.extend(png)
        buf.extend(bytes(-len(buf) % 4))
    doc["buffers"][0]["byteLength"] = len(buf)
    ext = "KHR_materials_emissive_strength"
    doc.setdefault("extensionsUsed", []).append(ext)
    for mat in doc["materials"]:
        mat["pbrMetallicRoughness"] = dict(baseColorTexture=dict(index=0),
                                          metallicRoughnessTexture=dict(index=2))
        mat.update(normalTexture=dict(index=1), occlusionTexture=dict(index=2),
                   emissiveTexture=dict(index=3), emissiveFactor=[1,1,1])
        mat["extensions"] = {ext: dict(emissiveStrength=EMISSION)}
    header = json.dumps(doc, separators=(",", ":")).encode()
    header += b" " * (-len(header) % 4)
    packed = struct.pack("<4sIII4s", b"glTF", 2, 28+len(header)+len(buf), len(header), b"JSON")
    packed += header + struct.pack("<I4s", len(buf), b"BIN\0") + buf
    tmp = path.with_suffix(".glb.tmp")
    tmp.write_bytes(packed)
    tmp.replace(path)


def compile_model(out, size):
    baked, studio = out/"baked", out/"studio"
    studio.mkdir(exist_ok=True)
    embed_maps(baked)
    pos, normals, uv, tan, faces, layers, flags, pivot = vx.load_glb_merged(baked/"model.glb")
    split = round(SPLIT/PITCH)
    error = math.dist(pivot, (PIVOT_X, split*PITCH, 0))
    extent = np.ptp(pos, axis=0)
    if round(error, 6) or abs(extent[0]-LENGTH) > .015 or abs(pos[:,1].min()) > .004:
        raise ValueError(f"Bearing/scale mismatch {pivot}, {extent}, {pos.min(0)}")
    # Modelled at actual game scale. Only translate, so the two bore axes stay fixed.
    q = (pos - np.array([PIVOT_X, 0, 0])) / PITCH
    nx, ny, nz = [math.ceil(x+.04) for x in
                  (2*abs(q[:,0]).max(), q[:,1].max(), 2*abs(q[:,2]).max())]
    dims = nx, ny, nz
    q += [nx/2, 0, nz/2]
    q[:,1] = np.maximum(0, q[:,1])  # compress rubber at the contact patch
    q[np.abs(q[:,1]-split) < 1e-6, 1] = split
    print("Slicing", len(faces), "triangles", dims, flush=True)
    occ, _, vertices, triangles = vx.voxelize_and_assign(
        q, normals, uv, tan, faces, layers, flags, dims, split, slice_to_cells=True)
    cells, core, fuel, barrels = assign(occ, dims, split)
    blobs = {}
    for key in MAPS:
        with Image.open(baked/(key+".png")) as im:
            if im.size != (size, size):
                raise ValueError(f"Unexpected {key} map size")
            mode = {"normal":"normal", "orm":"linear"}.get(key, "srgb")
            blobs[key] = vx.encode_qoi(im, size, channels=4 if key=="albedo" else 3, mode=mode)
    vx.write_vxm2(studio/"model.vxm", MM, split, EMISSION, 1., 1., TITLE, CALLSIGN,
                  *blobs.values(), dims, cells, vertices, triangles)
    vx.write_studio_scenes(studio, dims, MM, split, core[3], cells)
    stats = dict(format="VXM2", title=TITLE, callsign=CALLSIGN, mm=MM, dims=dims,
                 envelope_m=np.round(extent, 4).tolist(), target_length=LENGTH,
                 turret_y=split, turret_pivot_glb=[PIVOT_X,SPLIT,0],
                 turret_pivot_cells=[nx/2,split,nz/2], pivot_error_m=round(error, 6),
                 core=core, fuel=fuel, barrels=barrels, input_tris=len(faces),
                 tex_size=size, emissive_strength=EMISSION, roughness_scale=1., metallic_scale=1.)
    stats.update(audit(studio))
    (studio/"stats.json").write_text(json.dumps(stats, indent=2), encoding="utf-8")


def audit(studio):
    """Re-read the physical cells, float32 streams and triangle owners from disk."""
    data = (studio/"model.vxm").read_bytes()
    version, _, mm, split, _ = struct.unpack_from("<BBHBB", data, 4)
    if data[:4] != b"VXM2" or (version, mm, split) != (1, MM, round(SPLIT/PITCH)):
        raise ValueError("Unexpected VXM2 header")
    off = 22
    for _ in range(2):
        off += 1 + data[off]
    sizes = {}
    for key in MAPS:
        sizes[key], = struct.unpack_from("<I", data, off)
        off += 4 + sizes[key]
    nx, ny, nz, count = struct.unpack_from("<BBBH", data, off)
    off += 5
    grid = np.zeros((nx, ny, nz), dtype=np.uint8)
    cells = []
    for index, code in struct.iter_unpack("<IB", data[off:off+5*count]):
        x, y, z = index%nx, index//nx%ny, index//(nx*ny)
        grid[x,y,z] = code & 15
        cells.append((x,y,z,code))
    off += count*5
    nv, = struct.unpack_from("<I", data, off)
    verts = np.frombuffer(data, "<f4", nv*12, off+4).reshape(-1, 12)
    off += 4 + nv*48
    nt, = struct.unpack_from("<I", data, off)
    triangles = list(struct.iter_unpack("<IIIHBB", data[off+4:]))
    if nt != len(triangles) or np.count_nonzero(grid) != count:
        raise ValueError("Invalid stream length or duplicate cells")
    check = vx.audit_geometry(grid.shape, split, cells, verts, triangles)
    v = verts.astype(np.float64)
    check["max_abs_nt"] = float(abs((v[:,3:6]*v[:,8:11]).sum(axis=1)).max())
    def components(a):
        return int(ndimage.label(a != 0, ndimage.generate_binary_structure(3, 1))[1])
    conn = dict(all=components(grid), lo=components(grid[:,:split]), hi=components(grid[:,split:]))
    roles = {key:int((grid==i).sum()) for i,key in enumerate(
             ("armour","core","engine","weapon","sensor"),1)}
    roles["engine_components"] = components(grid==vx.ROLE_ENGINE)
    lane = np.argwhere(grid==vx.ROLE_WEAPON)
    if (set(conn.values()) != {1} or roles["engine_components"] != 1 or min(roles.values()) < 1
            or roles["engine"] != 108 or len(lane) < 19 or np.any(np.diff(lane,axis=0) != [1,0,0])
            or check["max_abs_nt"] >= 1e-4 or check["max_tri_span"] > 1.001
            or check["min_n_len"] < .99 or check["min_t_len"] < .99
            or not check["team_tint_tris"] or any(check[k] for k in
            ("outside_owner_tris","wrong_layer_tris","degenerate_tris","cross_turret_y_tris"))):
        raise ValueError((conn, roles, check))
    print("Binary audit:", conn, roles, check, flush=True)
    return dict(cells=count, roles=roles, connectivity_6=conn, sliced_verts=nv,
                sliced_tris=nt, audit=check, qoi_bytes=sizes, vxm_bytes=len(data))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT/"eclipse_t1")
    parser.add_argument("--tiles", type=Path, default=ROOT/"textures")
    parser.add_argument("--tex-size", type=int, choices=(1024,2048), default=2048)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--compile-only", action="store_true")
    group.add_argument("--audit-only", action="store_true")
    args = parser.parse_args()
    if args.audit_only:
        audit(args.out/"studio")
    else:
        if not args.compile_only:
            bake(args.out, args.tiles, args.tex_size)
        compile_model(args.out, args.tex_size)


