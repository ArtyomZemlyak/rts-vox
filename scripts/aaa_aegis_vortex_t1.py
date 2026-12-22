"""Aegis-Vortex T1. Run in the bpy 5 environment, +X nose, +Z up, metres.

python scripts/aaa_aegis_vortex_t1.py [--tex-size 1024] [--out DIRECTORY]
Use --audit-only to recheck the serialized Studio asset without Blender,
or --proof-only for low-angle and underside views of the exported GLB.
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

import numpy as np
from scipy import ndimage

import aaa_blender_kit as kit
from aaa_recipe import Finish

ROOT = Path(__file__).resolve().parent
BASE = Path("D:/rts-vox-aaa-20261219")
# Exactly representable in GLB float32. The compiler snaps this to 7 * 200 mm.
SPLIT = 1.40625
PIVOT_X = 0.0
SIDES = (-1, 1)


def materials(tex, cache):
    # V8 uses geometric seams, including on the dark frame and team stripes.
    mats = {}
    for key, rgb, metal, rough, blend in [
        ("sand", (.76,.665,.505), .23,.56,.63),
        ("khaki", (.47,.49,.40), .42,.49,.67),
        ("ochre", (.92,.382,.078), .23,.45,.25),
        ("belt", (.135,.119,.101), .10,.77,.13),
        ("carbide", (.285,.265,.237), .50,.57,.45),
        ("shadow", (.31,.305,.295), .58,.43,.57),
        ("steel", (.48,.49,.50), .81,.29,0),
        ("gun", (.24,.26,.29), .73,.35,0),
        ("rubber", (.075,.083,.093), .06,.82,0),
        ("brass", (.74,.46,.21), .77,.32,0),
    ]:
        # Convexity spans entire small plates. Limit wear on the elastomer
        # and replaceable end caps to retain their pigment under grazing light.
        wear = {"belt": .014, "rubber": .005, "ochre": .056, "gun": .035}.get(key, .19 if blend else .09)
        finish = Finish(grain=.09) if blend else None
        if key in ("sand", "khaki", "ochre"):
            finish = Finish(grain=.19, scratches=True, rolled=.07, oxide=.18)
        if key == "steel":
            finish = Finish(lathe_pitch_m=.065)
        mats[key] = kit.make_pbr_material(
            key, reg_cache_dir=cache,
            base_srgb=rgb, metallic=metal, roughness=rough, tex_scale=.265,
            texture_blend=blend, edge_wear=wear,
            edge_srgb=(.78,.74,.66), bump_strength=.54, bump_distance=.012,
            cavity_darken=.43, finish=finish)
    mats["team_inlay"] = kit.aaa_materials.team_paint(mats["sand"], "team_inlay")
    for key, rgb in [("ion",(.008,.44,1)), ("cyan",(.015,.84,1)),
                     ("amber",(.91,.325,.025))]:
        mats[key] = kit.make_pbr_material(key, emissive_srgb=rgb, emissive_strength=1)
    mats["hover"] = kit.make_pbr_material("hover", emissive_srgb=(.008,.61,.89), emissive_strength=.39)
    return mats


class Forge:
    """Closed solids. A patch is parameterized along a pair of opposed edges."""
    def __init__(self, mats):
        self.m = mats
        self.objects = []
        self.prefix = "hull_"

    def add(self, fn, name, mat, *args, **kwargs):
        obj = fn(self.prefix + name, *args, mat=self.m[mat], **kwargs)
        self.objects.append(obj)
        return obj

    def loft(self, name, mat, rings, bevel=.012):
        return self.add(kit.make_loft, name, mat, rings, bevel=bevel)

    def box(self, name, mat, center, size, bevel=.009):
        c, r = np.array(center), np.array(size)*.5
        return self.add(kit.make_box, name, mat, c-r, c+r, bevel=bevel)

    def lathe(self, name, mat, origin, profile, axis="Z", n=24):
        return self.add(kit.make_lathe, name, mat, profile, origin, axis, n)

    def beam(self, name, mat, start, end, width, height, bevel=.004):
        return self.add(kit.make_oriented_box, name, mat, start, end, width, height,
                        bevel=bevel)

    def plate(self, name, mat, quad, coords, bottom, top, bevel=.006):
        points = [project(quad, u, v, h) for h in (bottom, top) for u, v in coords]
        k = len(coords)
        return self.loft(name, mat, [points[:k], points[k:]], bevel)

    def lock(self, q, u, v, h, radius=.018):
        # Twist of the flank quads makes the local normal vary along the chine.
        a,b,c,d,n = q
        axis = np.cross((1-v)*(b-a)+v*(d-c), (1-u)*(c-a)+u*(d-b))
        if axis.dot(n) < 0:
            axis = -axis
        self.objects.extend(kit.socket_bolt(self.prefix+"lock", project(q,u,v,h),
                            axis, self.m["steel"], self.m["gun"], radius))

    def armor(self, name, mat, q, h, outline):
        def surface(u, v, lift=0.):
            return project(q, u, v, h+lift)
        self.objects.append(kit.armor_panel(self.prefix+name, surface, outline, self.m[mat]))

    def disk(self, name, mat, quad, u, v, low, high, radius, sides=10):
        return self.add(kit.make_cylinder_between, name, mat,
                        project(quad,u,v,low), project(quad,u,v,high),
                        radius, segments=sides)


def patch(a, b, c, d, outward):
    a,b,c,d = [np.array(x, dtype=float) for x in (a,b,c,d)]
    n = np.cross(b-a+d-c, c-a+d-b)
    n /= np.linalg.norm(n)
    return a,b,c,d,n if n.dot(outward)>0 else -n


def project(q, u, v, lift):
    a,b,c,d,n = q
    return (1-v)*((1-u)*a+u*b) + v*((1-u)*c+u*d) + n*lift


def chamfer(u, v, x, y, cut=.08):
    a,b = (x-u)*cut, (y-v)*cut
    return [(u+a,v),(x-a,v),(x,v+b),(x,y-b),
            (x-a,y),(u+a,y),(u,y-b),(u,v+b)]


def drives(f):
    for x,y,r in [(1.08,0,.75), (-1.29,-.778,.525), (-1.29,.778,.525)]:
        org = (x,y,0)
        # Annular shoe returns up the inside of the lip, leaving the core
        # and its two stepped concentric electrodes exposed from below.
        shoe = f.lathe("grav_shoe","gun",org,[(.44,r*.87),(.28,r),(.175,r),
                (.14,r*.93),(.055,r*.9),(0,r*.81),(0,r*.70),(.13,r*.68)],n=32)
        # Partition existing annular faces. The contact profile remains exact.
        shoe.data.materials.append(f.m["rubber"])
        shoe.data.materials.append(f.m["steel"])
        for face in shoe.data.polygons:
            h = face.center.z
            if h < .065:
                face.material_index = 1
            elif .145 < h < .17:
                face.material_index = 2
        f.lathe("grav_band","hover",org,[(.072,r*.934),(.144,r*.955)],n=32)
        f.lathe("grav_focus","cyan",org,[(.099,r*.953),(.116,r*.958)],n=32)
        f.lathe("grav_core","cyan",org,[(.048,r*.56),(.07,r*.68),(.15,r*.68)])
        f.lathe("grav_hub","steel",org,[(.04,r*.34),(.052,r*.4),(.08,r*.4)])
        f.lathe("grav_eye","ion",org,[(.035,r*.24),(.045,r*.26)])
        for s in SIDES:
            f.box("mount","shadow",(x,y+s*r*.69,.315),(.52,r*.46,.26),.035)


def hull(f):
    drives(f)
    # The wireframe's central keel ends short of both the jaws and the two
    # nacelles. Each station is x, half breadth, lower/upper chine, crown.
    stations = [
        (-2.85,.61,.59,.9,1.04),(-2.01,1.03,.34,1.02,1.19),
        (-.77,1.31,.235,1.04,1.32),(.84,1.31,.22,.98,1.32),
        (1.73,1.06,.245,.79,1.13),(2.89,.55,.32,.615,.79),
        (3.06,.405,.365,.60,.705)]
    def section(x,w,l,m,h):
        return [(x,y,z) for y,z in [(-w*.8,l),(w*.8,l),(w,m),
                (w*.65,h),(-w*.65,h),(-w,m)]]
    f.loft("keel","gun",[section(*a) for a in stations],.022)
    for i in range(13):
        x = -2.35 + i*.39
        w = min(1.13,1.58-.36*abs(x))
        f.loft("bulkhead","steel" if i%3==0 else "shadow",
               [section(t,w,.405,.74,.96 if abs(x)<2 else .8) for t in (x-.046,x+.046)])
    for s in SIDES:
        for i in range(3):
            y = s*(.23+.245*i)
            f.box("longeron","gun",(.035,y,.695),(4.62,.12,.43),.018)
            f.lathe("coolant","brass",(0,y,.855),[(-1.87,.048),(1.86,.048)],"X",10)
        shoulders(f,s)
        foredeck(f,s)
    f.lathe("race","gun",(0,0,0),[(1.25,.84),(1.335,.86),(1.365,.815),(SPLIT-.002,.815)],n=40)
    f.lathe("bearing","steel",(0,0,0),[(1.357,.83),(1.378,.837)],n=40)["lathe"] = True
    f.box("keel_cap","shadow",(3.058,0,.526),(.117,.725,.33),.047)
    f.box("keel_slot","rubber",(3.12,0,.529),(.03,.52,.153),.014)
    for i in range(-4,5):
        f.box("keel_vane","gun",(3.141,.053*i,.529),(.025,.022,.137),.004)
    stern(f)


def shoulders(f,s):
    # The apex of each chine alternately leads and trails the deck joint.
    # This produces the interlocked trapezoids in the side elevation.
    stations = [
        # x, inside, outside, floor, knuckle, roof, sweep
        (-3.29,.49,.865,.725,.935,1.035,0),
        (-2.85,.44,1.055,.565,.90,1.095,-.07),
        (-2.16,.475,1.275,.425,.845,1.16,.07),
        (-1.24,.56,1.54,.315,.785,1.245,-.12),
        (-.65,.635,1.653,.346,.77,1.272,.115),
        (.35,.635,1.66,.335,.755,1.275,-.115),
        (1.16,.545,1.575,.309,.705,1.225,.125),
        (2.03,.435,1.365,.254,.63,1.015,-.09),
        (2.64,.415,1.228,.285,.57,.862,.055),
        (3.105,.43,1.112,.32,.54,.754,0)]
    def ring(x,i,w,l,k,h,t):
        return np.array([(x,s*i,l+.042),(x,s*(w-.24),l),
                         (x+t,s*w,k),(x,s*(w-.235),h-.042),
                         (x,s*i,h),(x,s*(i-.075),k)])
    rings = [ring(*a) for a in stations]
    f.loft("flank_box","rubber",rings,.014)
    roofs = ["ochre","shadow","sand","khaki","sand","khaki","sand","sand","ochre"]
    sides = ["ochre","shadow","khaki","gun","sand","shadow","khaki","ochre","ochre"]
    for i,(a,b) in enumerate(zip(rings,rings[1:])):
        for k,mat,thick in [(1,"belt" if i%3 else "rubber",.037),
                            (2,sides[i],.054),(3,roofs[i],.044)]:
            q = patch(a[k],b[k],a[k+1],b[k+1],(0,s,1 if k==3 else 0))
            f.plate("scute",mat,q,chamfer(.014,.019,.986,.981,.062),-.022,thick,.012)
            if k==2:
                for u,v in ((.1,.19),(.9,.81)):
                    f.lock(q,u,v,thick,.016)
                if i in (2,4,6,7):
                    f.plate("joint","rubber",q,chamfer(.29,.012,.76,.145),.032,.063)
                    f.plate("tell","amber",q,chamfer(.335,.04,.715,.09),.061,.067,.002)
            if k==3 and i==4:
                for lo,hi in ((.05,.48),(.493,.95)):
                    f.armor("shoulder", "sand", q, .051, chamfer(lo,.07,hi,.93))
                    f.lock(q,lo+.09,.81,.051)
            if k==3 and i in (2,6):
                f.plate("ident","team_inlay",q,[(.24,.015),(.53,.015),(.73,.982),(.44,.982)],
                        .037,.051,.003)
                f.plate("ident_pin","team_inlay",q,[(.15,.015),(.20,.015),(.40,.982),(.35,.982)],
                        .037,.051,.002)
            if k==3 and i==1:
                f.plate("cooler","rubber",q,chamfer(.12,.2,.91,.85),.04,.062)
                for j in range(6):
                    u = .18+j*.124
                    f.plate("fin","gun",q,chamfer(u,.24,u+.062,.81),.054,.086,.004)
            if k==2 and i in (3,5):
                f.plate("inset","gun",q,chamfer(.07,.42,.154,.925),.05,.064,.003)
                f.plate("tell","amber",q,chamfer(.093,.5,.122,.835),.063,.068,.001)
            if k==1 and i in (4,6):
                for j in range(5):
                    u = .21 + j*.092
                    f.plate("extractor","rubber",q,
                            [(u,.23),(u+.048,.23),(u+.148,.502),(u+.1,.502)],
                            .031,.046,.002)
    y = .755*s
    # Deep black grille boxed in by the ochre brow and the ram.
    f.box("intake","gun",(3.111,y,.542),(.104,.676,.333),.04)
    f.box("grille","rubber",(3.167,y,.545),(.036,.559,.219),.018)
    for i in range(9):
        yy = y+(i-4)*.059
        f.beam("slat","steel",(3.19,yy-.026,.45),(3.19,yy+.026,.616),.014,.016,.002)
    f.box("lamp_socket","gun",(3.187,y+s*.067,.597),(.057,.351,.092),.016)
    f.box("headlight","ion",(3.217,y+s*.067,.597),(.018,.28,.05),.007)
    f.box("filament","cyan",(3.228,y+s*.098,.60),(.009,.17,.025),.003)
    def blade(name, mat, offset, width, end, z, bevel):
        yy = y+s*offset
        f.add(kit.make_prism_y,name,mat,
              [(2.86,.34),(3.025,.48),(3.14,.451),(end,z+.032),
               (end-.032,z),(3.025,z+.015)],yy-width/2,yy+width/2,bevel=bevel)
    blade("plow","shadow",0,.722,3.257,.259,.015)
    # The outer ram cheek follows the blade rake, clear of the replaceable teeth.
    edge = y+s*.361
    q = patch((2.918,edge,.343),(3.202,edge,.292),
              (3.03,edge,.451),(3.13,edge,.428),(0,s,0))
    f.armor("ram_guard","khaki",q,.008,chamfer(.02,.02,.98,.98))
    for u in (.21,.79):
        f.lock(q,u,.43,.008,.014)
    for j in range(5):
        d = abs(j-2)
        blade("ripper","carbide" if d<2 else "gun",(j-2)*.154,
              .055 if d<2 else .098,3.313+.022*d,.234-.009*d,.008)
    f.beam("brow","ochre",(3.118,s*.426,.705),(3.118,s*1.038,.68),.15,.088,.015)


def foredeck(f,s):
    # Split glacis with a shadowed centre channel between the climbing rails.
    points = [(.785,.87,1.321),(1.73,.69,1.131),(2.89,.36,.791),(3.063,.268,.706)]
    for i,((x,w,h),(xx,ww,hh)) in enumerate(zip(points,points[1:])):
        q = patch((x,s*.04,h),(xx,s*.04,hh),(x,s*w,h),(xx,s*ww,hh),(0,0,1))
        f.plate("glacis",["khaki","shadow","gun"][i],q,chamfer(.012,.01,.99,.982),
                -.04,.043,.012)
        if i<2:
            f.plate("spine","shadow" if i==0 else "khaki",q,
                    chamfer(.022,.048,.976,.63),.025,.063)
            f.plate("running_light","amber",q,chamfer(.29,.84,.64,.879),.038,.048,.002)
        if i==0:
            f.plate("driver_bay","gun",q,chamfer(.32,.08,.82,.52),.055,.083)
            for u in (.38,.48,.58,.68):
                f.plate("periscope","rubber",q,chamfer(u,.14,u+.05,.45),.074,.095,.003)


def stern(f):
    f.box("radiator_well","rubber",(-2.328,0,1.106),(1.014,.924,.155),.04)
    for i in range(11):
        x = -2.803+i*.089
        f.beam("louvre","gun",(x,-.42,1.193),(x,.42,1.193),.048,.052,.008)
    for s in SIDES:
        f.box("deck_rail","khaki",(-2.319,s*.465,1.17),(1.07,.08,.105),.015)
        f.box("stop","amber",(-3.297,s*.67,.933),(.018,.227,.046),.004)
        f.box("exhaust","gun",(-2.91,s*.275,.814),(.31,.53,.42),.052)
        org = (0,s*.269,.819)
        f.lathe("nozzle","steel",org,[(-3.012,.195),(-3.141,.212),(-3.169,.195),
                                      (-3.169,.16),(-3.07,.135)],"X",16)
        f.lathe("exhaust_glass","ion",org,[(-3.098,.149),(-3.05,.145)],"X",16)
        f.lathe("exhaust_core","cyan",org,[(-3.112,.088),(-3.09,.106)],"X",16)
        for i in (-1,0,1):
            f.box("vector_vane","gun",(-3.133,s*.269,.819+i*.078),(.035,.31,.017),.003)


def turret(f):
    f.prefix = "turret_"
    f.lathe("race","gun",(0,0,0),[(SPLIT+.002,.8),(1.44,.835),(1.49,.762)],n=40)
    # Half outlines from front to aft. The equator extends well beyond the
    # bearing in both axes. Flat, low roof with a long cantilevered bustle.
    base = [(1.02,.224),(.63,.572),(.23,.71),(-.32,.71),(-.78,.53),(-1.04,.351)]
    rim = [(1.476,.244),(.895,.798),(.376,1.036),(-.51,1.036),(-1.294,.734),(-1.824,.39)]
    roof = [(1.25,.214),(.76,.55),(.32,.68),(-.476,.68),(-1.208,.437),(-1.607,.25)]
    def outline(points,h):
        return [(x,y,h) for x,y in points]+[(x,-y,h) for x,y in reversed(points)]
    f.loft("citadel","gun",[outline(base,1.467),outline(rim,1.83),outline(roof,2.035)],.009)
    for x in (-.87,-.57,-.27,.03,.33,.63,.93):
        f.box("web","shadow",(x,0,1.748),(.078,1.027 if abs(x)<.68 else .65,.44),.013)
    for s in SIDES:
        def face(lo,hi,z0,z1):
            a,b = lo[i:i+2]
            c,d = hi[i:i+2]
            return patch((a[0],s*a[1],z0),(b[0],s*b[1],z0),
                         (c[0],s*c[1],z1),(d[0],s*d[1],z1),(0,s,.1))
        for i in range(5):
            q = face(base,rim,1.467,1.83)
            f.plate("undercut",["shadow","khaki","shadow","khaki","shadow"][i],
                    q,chamfer(.015,.048,.985,.977,.054),-.015,.028,.009)
            if i==2:
                f.plate("flank_id","team_inlay",q,[(.19,.07),(.46,.07),(.72,.955),(.45,.955)],
                        .023,.034,.003)
            q = face(rim,roof,1.83,2.035)
            mat = ["sand","khaki","sand","khaki","sand"][i]
            if i==1 or (i==3 and s==-1):
                # Leave a genuine recessed opening between the four frame
                # plates. The lens and launch caps sit below the outer lip.
                u,v = (.188,.17) if i==1 else (.093,.092)
                for rect in [(0,0,1,v),(0,1-v,1,1),(0,v,u,1-v),(1-u,v,1,1-v)]:
                    f.plate("coaming",mat,q,chamfer(*rect,.035),-.018,.044,.005)
                f.plate("well","rubber",q,chamfer(u-.012,v-.012,1-u+.012,1-v+.012),
                        -.012,.008,.003)
                if i==1:
                    f.disk("bezel","steel",q,.49,.5,.006,.029,.109,12)
                    f.disk("iris","gun",q,.49,.5,.024,.034,.089,12)
                    f.disk("lens","ion",q,.49,.5,.032,.038,.071,16)
                    f.disk("pupil","cyan",q,.49,.5,.037,.043,.045,16)
                    f.disk("rangefinder","amber",q,.74,.675,.009,.021,.017)
                else:
                    for col in range(4):
                        for row in range(2):
                            a,b = .198+col*.201,.304+row*.392
                            f.disk("vls_sleeve","gun",q,a,b,.002,.025,.073,8)
                            f.disk("vls_cap","steel",q,a,b,.022,.035,.056,8)
                            f.disk("vls_seal","khaki",q,a,b,.032,.037,.042,8)
            else:
                f.plate("cheek",mat,q,chamfer(.015,.015,.985,.984,.046),-.016,.033,.009)
                if i==2:
                    f.plate("cheek_id","team_inlay",q,
                            [(.45,.02),(.72,.02),(.55,.99),(.28,.99)],.028,.04,.003)
                    f.plate("index","amber",q,chamfer(.82,.32,.852,.725),.028,.039,.002)
                if i==4:
                    f.plate("service","gun",q,chamfer(.18,.16,.835,.8),.025,.046)
                    f.plate("lid","shadow",q,chamfer(.24,.23,.77,.71),.044,.056)
        for i in range(5):
            a,b = roof[i:i+2]
            q = patch((a[0],s*.016,2.035),(b[0],s*.016,2.035),
                      (a[0],s*a[1],2.035),(b[0],s*b[1],2.035),(0,0,1))
            f.plate("deck","khaki" if i in (0,3) else "sand",q,
                    chamfer(.011,.005,.989,.985,.048),-.018,.023,.006)
            if i==2:
                for lo,hi in ((.04,.47),(.485,.96)):
                    f.armor("deck_insert","sand",q,.031,chamfer(.604,lo,.966,hi))
                    for u in (.66,.91):
                        f.lock(q,u,lo+.086,.031)
                f.plate("roof_id","team_inlay",q,[(.19,.005),(.46,.005),(.55,.99),(.28,.99)],
                        .02,.032,.002)
            if i==3:
                f.plate("hatch","gun",q,chamfer(.11,.08,.91,.852,.17),.016,.047,.009)
                f.plate("hatch_cover","shadow",q,chamfer(.16,.16,.86,.776,.16),.042,.059,.006)
                for u in (.25,.77):
                    f.lock(q,u,.31,.059)
                for u in (.29,.7):
                    f.plate("hinge","steel",q,chamfer(u,.687,u+.088,.892),.051,.077,.003)
    f.lathe("command","gun",(.577,0,0),[(2.044,.268),(2.087,.251)],n=10)
    f.lathe("access","khaki",(.577,0,0),[(2.083,.216),(2.105,.195)],n=10)
    f.box("handle","steel",(.577,0,2.11),(.071,.23,.022),.005)
    f.box("bustle","gun",(-1.785,0,1.841),(.149,.698,.123),.025)
    for s in SIDES:
        f.box("data","amber",(-1.863,s*.206,1.847),(.014,.184,.023),.003)
    needle(f)


def needle(f):
    z = 1.837
    def tube(name,mat,p,n=16):
        return f.lathe(name,mat,(0,0,z),p,"X",n)
    tube("mantlet","shadow",[(1.19,.214),(1.42,.206),(1.558,.16)],10)
    tube("gimbal","gun",[(1.514,.159),(1.583,.165),(1.61,.14),(1.884,.123),(1.951,.083)])
    tube("shroud","steel",[(1.639,.136),(1.778,.13),(1.797,.123)])
    tube("barrel","gun",[(1.84,.086),(2.054,.078),(3.48,.061)])
    for i,x in enumerate((1.83,1.914,2.025,2.31,2.653,2.996,3.319)):
        r = (.135,.111,.094,.084,.08,.076,.073)[i]
        tube("ferrule","brass" if i in (2,4,6) else "steel",
             [(x-.017,r-.005),(x-.012,r),(x+.012,r),(x+.017,r-.005)])
    for s in SIDES:
        for zz,mat in ((.022,"ion"),(-.009,"amber")):
            f.beam("accelerator",mat,(1.966,s*.08,z+zz),(3.456,s*.062,z+zz),.011,.019,.001)
    f.beam("accelerator_spine","ion",(2.059,0,z+.079),(3.371,0,z+.064),.021,.009,.001)
    tube("muzzle","steel",[(3.366,.065),(3.42,.084),(3.669,.082),(3.70,.068),
                           (3.70,.051),(3.582,.046)])
    tube("muzzle_band","gun",[(3.481,.085),(3.616,.086)])
    tube("bore","rubber",[(3.573,.049),(3.607,.047)])
    tube("emitter","ion",[(3.605,.026),(3.61,.026)])


def embed_pbr(baked):
    kit.embed_maps(baked/"model.glb", {k:baked/(k+".png") for k in kit.MAPS})


def proof(out):
    """OptiX inspection from two directions hidden by the fixed RTS camera."""
    import bpy
    from mathutils import Vector
    kit.reset_scene()
    bpy.ops.import_scene.gltf(filepath=str(out/"baked/model.glb"))
    scene = bpy.context.scene
    scene.render.threads_mode = "FIXED"
    scene.render.threads = 4
    scene.render.resolution_x,scene.render.resolution_y = 1920,1080
    scene.render.resolution_percentage = 100
    scene.cycles.samples = 64
    scene.cycles.use_denoising = True
    scene.view_settings.exposure = -.55
    scene.world = bpy.data.worlds.new("Slate")
    scene.world.use_nodes = True
    scene.world.node_tree.nodes.get("Background").inputs[0].default_value = (.026,.044,.061,1)
    target = Vector((.1,0,1.04))
    for xyz,rgb,power,width in [
            ((4,3,7),(1,.88,.72),870,5),((-4,-3,4),(.64,.82,1),1180,4),
            ((-3,5,1.5),(.79,.88,1),320,4),((1,-3,-5),(.8,.87,1),530,5),
            ((4,4,-3),(1,.86,.66),235,3)]:
        bpy.ops.object.light_add(type="AREA",location=xyz)
        lamp = bpy.context.object
        lamp.rotation_euler = (target-lamp.location).to_track_quat("-Z","Y").to_euler()
        lamp.data.energy,lamp.data.size,lamp.data.color = power,width,rgb
    bpy.ops.object.camera_add()
    cam = scene.camera = bpy.context.object
    cam.data.type = "ORTHO"
    (out/"checks").mkdir(exist_ok=True)
    for name,position,width in [("profile",(7,12,3.8),7.85),("ventral",(.48,3,-12),8.3)]:
        cam.location = position
        cam.rotation_euler = (target-cam.location).to_track_quat("-Z","Y").to_euler()
        cam.data.ortho_scale = width
        scene.render.filepath = str(out/"checks"/f"{name}.png")
        bpy.ops.render.render(write_still=True)
        subprocess.run([sys.executable,str(ROOT/"image-preview.py"),scene.render.filepath,
                        "--max-dimension","1200"],check=True)


def build(out, tex, size, run_compile=True, **options):
    import bpy
    kit.reset_scene()
    scene = bpy.context.scene
    scene.render.threads_mode = "FIXED"
    scene.render.threads = 4
    cp = bpy.context.preferences.addons["cycles"].preferences
    if not any(d.use and d.type=="OPTIX" for d in cp.devices):
        raise RuntimeError("An OptiX device is unavailable")
    baked = out / "baked"
    f = Forge(materials(tex, baked / "_reg_cache"))
    hull(f)
    turret(f)
    for obj in f.objects:
        rotating = obj.name.startswith("turret_")
        if any((v.co.z >= SPLIT) != rotating for v in obj.data.vertices):
            raise ValueError(f"{obj.name} violates bearing clearance")
    print(f"Aegis: {len(f.objects)} parts, Blender {bpy.app.version_string}", flush=True)
    maps = kit.smart_uv_and_bake_pbr(f.objects, baked, tex_size=size,
                                     turret_pivot=(PIVOT_X,0,SPLIT),
                                     default_smooth_angle=19, use_weighted_normals=True, **options)
    if run_compile:
        from aaa_build import compile_recipe
        from aaa_recipe import MODELS
        compile_recipe(out, MODELS["aegis_vortex_t1"], size)
    return maps


def phase4(m):
    # The long identification strips become worn olive metal. Only two
    # compact, swept arrows on the actual shoulder planes receive team tint.
    ident = m.flags == 1
    m.trim(ident, "olive")
    m.flags[ident] = 0
    for side in SIDES:
        ids = m.select("^hull_ident$|^hull_ident[.]") & (m.center[:, 1]*side > 0)
        cloud = m.p[ids].reshape(-1, 3)
        plane = np.linalg.lstsq(np.c_[cloud[:, :2], np.ones(len(cloud))], cloud[:, 2], rcond=None)[0]
        def point(x, y):
            return (x, y*side, plane @ [x, y*side, 1]+.016)
        for s in SIDES:
            arrow = [point(-1.61,.835), point(-1.74,.835+s*.16),
                     point(-1.81,.835+s*.16), point(-1.68,.835)]
            m.quad(arrow[::s*side], "iff", flags=1)

    # Mill a longitudinal slot between two tapered rails. Keep the seven ferrules.
    x,y,z = m.center.T
    m.keep &= ~((x > 1.96) & (x < 3.40) & (np.abs(y)<.10) & (z > 1.74) &
                (np.isin(m.mat, ["ion", "amber"]) | m.select("turret_barrel")))
    for s in SIDES:
        m.beam((1.917,0,1.837+s*.056), (3.446,0,1.837+s*.046), .124,.055,"gun",.013)
        m.beam((1.95,s*.040,1.837), (3.425,s*.031,1.837), .022,.038,"blue")
        m.beam((1.95,s*.051,1.837), (3.425,s*.042,1.837), .008,.012,"ice")
    for x,y,r in [(1.08,0,.75), (-1.29,-.778,.525), (-1.29,.778,.525)]:
        for lo,hi,outer,inner,mat in [(.075,.131,.968,.932,"blue"),(.091,.114,.976,.961,"ice"),
                                       (.013,.045,.73,.60,"ice"),(.019,.046,.53,.44,"blue")]:
            m.tube((x,y,lo),(x,y,hi),r*outer,mat,r*inner,36)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path,default=BASE/"aegis_vortex_t1")
    parser.add_argument("--textures",type=Path,default=BASE/"textures")
    parser.add_argument("--tex-size",type=int,choices=(1024,2048,4096),default=4096)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--audit-only",action="store_true")
    modes.add_argument("--proof-only",action="store_true")
    args = parser.parse_args()
    if args.proof_only:
        proof(args.out)
    elif not args.audit_only:
        build(args.out,args.textures,args.tex_size)
    audit(args.out,args.tex_size)


def audit(out,size):
    """Read back VXM2, including the float32 tangent basis after serialization."""
    from aaa_audit import glb_chunks, read_vxm, require
    path = out/"studio/model.vxm"
    stats = json.loads((out/"studio/stats.json").read_text(encoding="utf-8"))
    package = read_vxm(path)
    mm, split = package["mm"], package["split"]
    require((mm,split,len(package["frames"])) == (200,7,1), "Unexpected bearing or pitch")
    for key in ("albedo","normal","orm","emissive"):
        expected = stats.get("map_sizes",{}).get(key,size) if key == "emissive" else size
        require(len(package["maps"][key]) == expected, f"Bad {key} size")
    frame = package["frames"][0]
    grid = frame["grid"].T % 16
    nx,ny,nz = grid.shape
    count, nv, nt = int(np.count_nonzero(grid)), frame["vertices"], frame["triangles"]
    result = frame["geometry"]
    masks = [grid,grid[:,:split],grid[:,split:],grid==3,grid==4]
    result["components6"] = {name:int(ndimage.label(mask)[1]) for name,mask in
                             zip(("all","lo","hi","ENGINE","WEAPON"),masks)}
    result["ground_cells"] = int(np.count_nonzero(grid[:,0]))
    result["ground_pads"] = int(ndimage.label(grid[:,0])[1])
    result.update(mm=mm,dims=list(grid.shape),turret_y=split,cells=count,
                  texture_side=size,vxm_bytes=path.stat().st_size)
    result["role_counts"] = {name:int((grid==role).sum()) for role,name in
                             enumerate(("ARMOUR","CORE","ENGINE","WEAPON","SENSOR"),1)}
    lane = np.argwhere(grid==4)
    result["barrel_start"] = lane.min(axis=0).tolist()
    result["barrel_end_exclusive"] = (lane.max(axis=0)+1).tolist()
    assert np.ptp(lane,axis=0).tolist()==[len(lane)-1,0,0]
    assert stats["barrels"]==[[result["barrel_start"],result["barrel_end_exclusive"],0]]
    result["span_m"] = frame["span_m"]
    doc, _ = glb_chunks(out/"baked/model.glb")
    pivot, = [np.array(node["translation"]) for node in doc["nodes"] if node["name"] == "turret_body"]
    hull, = [node for node in doc["nodes"] if node["name"] == "hull_body"]
    require(min(doc["accessors"][p["attributes"]["POSITION"]]["min"][1]
                for p in doc["meshes"][hull["mesh"]]["primitives"]) == 0, "Invalid ground")
    expected = np.array([PIVOT_X,SPLIT,0.])
    result["pivot_error_m"] = float(np.linalg.norm(pivot-expected)*split*(mm/1000)/SPLIT)
    result["pivot_cells"] = [nx/2,split,nz/2]
    result["vertices"],result["triangles"] = nv,nt
    report = json.dumps(result,indent=2)
    (out/"audit.json").write_text(report,encoding="utf-8")
    print(report)
    assert set(result["components6"].values()) == {1} and result["ground_pads"]==3
    assert result["pivot_error_m"] == 0 and result["pivot_cells"]==stats["turret_pivot_cells"]
    assert min(result["role_counts"].values())>0 and result["team_tint_tris"]>0
    assert 6.6<=result["span_m"][0]<=7.2 and result["max_abs_nt"]<1e-4
    assert result["max_tri_span"]<=1.001 and stats["pivot_error_m"]==0
    assert not any(result[k] for k in ("outside_owner_tris","cross_turret_y_tris",
                                      "wrong_layer_tris","degenerate_tris"))


if __name__=="__main__":
    main()
