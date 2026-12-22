"""Wave 6. Foundry coordinates in local cells, +X forward, +Y up."""
import math

import numpy as np

import foundry_fleet as fleet
from aaa_fleet_multiframe import COAT, SIDES, Shell
from aaa_fleet_surface import FINISH, materials
from mesh_to_studio import hidden_faces

# Plate, recessed armour, ceramic, trim. Keep Spider's carapace much darker
# than its ribs. The fortress uses a warmer oxide deposit on the flashings.
PALETTE = {
    "Commander": ("C1", (104,132,161), (42,57,79), (215,223,221), (209,142,58)),
    "Spider": ("S8", (53,59,80), (32,36,49), (124,136,157), (143,98,72)),
    "Walker04": ("04", (114,129,130), (49,62,69), (177,171,151), (190,109,48)),
}


def surfaces(kind):
    code, plate, dark, slab, accent = PALETTE[kind]
    finish = dict(plate=(*plate,111,161), dark=(*dark,142,155), mark=(*dark,134,124),
                  slab=(*slab,129,49 if kind=="Commander" else 121),
                  gun=(69,78,89,109,193), steel=(166,180,189,84,216),
                  bronze=(*accent,114,169), well=(25,32,41,159,97))
    if kind == "Spider":
        finish["red"] = (119,63,218,49,94)
    maps = materials(kind, finish=finish, code=code, seed=1061+list(PALETTE).index(kind))
    if kind == "Spider":
        maps["emissive"][:64,192:] = (119,36,255)
    y,x = np.indices((512,512),dtype="f")
    for mat in ("plate","slab","steel","gun","bronze","inset"):
        r,c = divmod(list(FINISH).index(mat),4)
        section = np.s_[512*r:512*(r+1),512*c:512*(c+1)]
        rgb,orm = maps["albedo"][section],maps["orm"][section]
        # Oxidation follows the registered recesses, with runoff down the tile.
        dirt = np.clip((230.-orm[...,0])/45,0,1)
        if kind == "Walker04":
            dirt += .28*np.maximum(0,np.sin(x*.29)+np.cos(x*.113))*y/512
        brush = (np.sin(2.31*y)+np.sin(.68*y+.014*x))*(3 if mat=="steel" else .85)
        rgb[:] = np.clip(rgb+brush[...,None]-dirt[...,None]*[16,24,31],0,255)
        orm[...,1] = np.clip(orm[...,1]+36*dirt-brush*2,0,255)
        orm[...,2] = np.clip(orm[...,2]-22*dirt,0,255)
    return maps


def lens(m, x, y, z, radius, sign=1, violet=False):
    """Nested radial collimator. The outer lip projects beyond the glass."""
    for r,bore,depth,mat in ((1,.83,.31,"gun"),(.85,.76,.35,"steel"),
                             (.76,.61,.21,"red" if violet else "blue"),
                             (.62,.48,.29,"well"),(.48,0,.19,"ice")):
        m.tube((x-sign*.12,y,z),(x+sign*depth,y,z),radius*r,mat,radius*bore,20)


def ram(m, a, b, r):
    a,b = np.array(a),np.array(b)
    for start,end,scale,mat in ((0,.54,1,"gun"),(.53,1,.65,"steel"),
                                (.45,.56,1.12,"bronze"),(.91,1,1,"dark")):
        m.tube(a+start*(b-a),a+end*(b-a),r*scale,mat,0,8)


def bearing(m, pivot, s, thickness, r):
    x,y,z = pivot
    for d,outer,hole,mat in ((.22,1,.77,"steel"),(.16,.76,.47,"dark"),(.08,.47,0,"bronze")):
        m.tube((x,y,z+s*(thickness-.64)),(x,y,z+s*(thickness-d)),r*outer,mat,r*hole,12)
    for j in range(6):
        angle = j*math.pi/3
        u,v = x+.87*r*math.cos(angle), y+.87*r*math.sin(angle)
        m.tube((u,v,z+s*(thickness-.29)),(u,v,z+s*(thickness-.04)),.092*r,"gun",0,6)


def legs(m, body, i):
    # Both bipeds have independent hip, knee, shin, ankle and shoe frames.
    a = body["frames"][i]["attach"]
    s = -1 if i<=5 else 1
    stage = (i-1)%5
    p = np.array(a["pivot"],float)
    if stage in (0,2):
        end = p+np.array(body["frames"][i+1]["attach"]["at"])-a["at"]
        for side in SIDES:
            offset = np.array([0,0,side*(3.46 if body["kind"]=="Commander" else 2.92)])
            ram(m,.86*p+.14*end+offset,.12*p+.88*end+offset,.44)
    elif stage in (1,3):
        bearing(m,p,s,p[2],.54*p[2])
    else:
        big = body["kind"]=="Walker04"
        x = 26 if big else 16
        for d in SIDES:
            z = p[2]+d*(7.58 if big else 6.45)
            for j in range(5):
                u = x-3.1*j
                m.bar((u,1.04,z),(u-1.6,3.2,z),.46,.53,"steel")
                m.tube((u,1.21,z-.12*d),(u,1.21,z+.28*d),.22,"bronze",0,6)


def commander(m, body, i):
    if i == 0:
        lens(m,46.62,39.7,36,1.83)
        # Angled brow, continuous inner visor and tapered clavicle lames.
        for s in SIDES:
            for x,y,h,mat in ((45.01,43.68,1.12,"well"),(45.29,43.69,.41,"ice"),
                              (45.18,44.22,.23,"steel")):
                m.bar((x,y,36),(x-.24,y+.23,36+2.67*s),.39,h,mat)
            for j in range(3):
                y = 40.9-.81*j
                m.bar((46.39,y,36+s*1.72),(46.13,y+.69,36+s*(4.8+.43*j)),
                      .37,.58,"slab" if j!=1 else "plate")
            z,y = (19,44.14) if s<0 else (54,44.93)
            m.bar((40.2,y,z-3),(41.3,y,z+3),1.16,.22,"iff")
            m.bar((41.6,y,z-3),(42.7,y,z+3),.38,.21,"bronze")
            lens(m,26.96,38.5,36+8*s,2.38,-1)
            for j in range(5):
                x = 28.4+j*1.1
                m.bar((x,43,36+s*7),(x,43,36+s*9),.29,.17,"steel")
        lens(m,26.95,27,36,2.72,-1)
    elif i <= 10:
        legs(m,body,i)
    elif i in (12,16):
        bearing(m,(4,4,4),-1 if i==12 else 1,4,2.34)
    elif i == 14:
        # Set the flush source disc back to reveal the nested muzzle.
        lens(m,10.64,3.5,4.5,2.17)
        for z in (1.2,7.8):
            ram(m,(4.1,3.46,z),(10.1,3.46,z),.52)
    elif i == 18:
        lens(m,6.51,2.91,4.42,1.32)
        for z in (1.6,7.0):
            m.bar((7.42,3.29,z),(9.48,2.42,z+math.copysign(.8,4-z)),.32,.22,"ice")
    else:
        for z in (.52,4.48):
            ram(m,(1.24,2.61,z),(7.7,2.61,z),.37)


def arachnid(m, body, i):
    if not i:
        lens(m,73.64,48.5,42,3.67,violet=True)
        lens(m,19.61,31,42,2.84,-1,True)
        for s in SIDES:
            # Follow the sloped outer carapace and the two flat dorsal cheeks.
            for j in range(5):
                x = 34.8+j*4.68
                m.bar((x,32.4,42+s*18.97),(x+2.1,37.99,42+s*15.65),.74,.65,"slab")
                m.bar((x+2.1,37.99,42+s*15.65),(x+3.1,38,42+s*12.7),.67,.43,"steel")
            z = 42+s*6.43
            for j in range(9):
                x = 27.5+j*2.35
                m.bar((x,54.38,z),(x+.74,54.38,z+s*1.78),.82,.48,"gun")
                m.bar((x,54.61,z),(x+.57,54.61,z+s*1.35),.22,.14,"red")
            m.bar((48.6,54.49,z),(51.4,54.49,z),1.8,.24,"iff")
            for j in range(3):
                lens(m,69.45,31.28,42+s*(2.1+1.83*j),.84,violet=j==1)
        return
    frames = body["frames"]
    a = frames[i]["attach"]
    p = np.array(a["pivot"],float)
    if i%3:
        from foundry.spider import _basis
        q = p+np.array(frames[i+1]["attach"]["at"])-a["at"]
        _,u,v = map(np.array,_basis(p,q))
        for s in SIDES:
            offset = s*u*(3.53 if i%3==1 else 2.94)-.86*v
            ram(m,.8*p+.2*q+offset,.21*p+.79*q+offset,.36)
            m.tube(p+u*s*2.39,p+u*s*3.23,1.14,"steel",.67,10)
            m.tube(p+u*s*2.88,p+u*s*3.26,.62,"bronze",0,8)
    else:
        # Foot heading is hip-to-ankle, not the last link's heading.
        d = np.subtract(a["at"],frames[i-2]["attach"]["at"]).astype(float)
        d[1] = 0
        d /= np.linalg.norm(d)
        for s in SIDES:
            tip = p+s*1.35*np.cross(d,[0,1,0])
            tip[1] = 0
            m.bar(tip+5.9*d+[0,1.62,0],tip+9.94*d+[0,.61,0],1.04,.63,"gun")
            m.bar(tip+7.7*d+[0,1.46,0],tip+10.06*d+[0,.63,0],.46,.37,"steel")


def fortress(m, body, i):
    if not i:
        lens(m,53.61,28,40,2.94)
        for y in (36,46,56,66):
            lens(m,47,y+.5,40.5,2.45)
            for s in SIDES:
                z = 40.5+s*2.51
                m.bar((44.1,y-1.48,z),(46.1,y+1.79,z),.41,.63,"slab")
        for s in SIDES:
            for j in range(5):
                x = 36.3+j*1.82
                m.bar((x,24.5,40+s*7),(x+.85,30.4,40+s*7),.45,.64,"gun")
                m.bar((x,25,40+s*7.29),(x+.7,29.8,40+s*7.29),.17,.23,"blue")
            m.bar((37,18,40+s*12.83),(42,18,40+s*12.83),.2,.89,"iff")
        for j in range(16):
            a = j*math.pi/8
            c = np.array([40+5.34*math.cos(a),71,40+5.34*math.sin(a)])
            v = np.array([-math.sin(a),0,math.cos(a)])
            m.bar(c-.89*v,c+.89*v,.55,1.27,"well")
            m.bar(c-.78*v+[.24*math.cos(a),0,.24*math.sin(a)],
                  c+.78*v+[.24*math.cos(a),0,.24*math.sin(a)],.26,.72,"ice")
    elif i <= 10:
        legs(m,body,i)
    elif i >= 27:
        for s in SIDES:
            # Diagonal braces live on the carrier so each deck can slew.
            for j in range(4):
                z = 22+s*(4.9+j*3)
                x = 23.6+j*.94
                m.bar((x,1.6,z),(x+1,3.44,z+s*3),.49,.53,"slab")
                m.bar((x,3.44,z),(x+1,1.6,z+s*3),.45,.48,"gun")
                m.tube((x,3.38,z),(x,3.7,z),.29,"bronze",0,6)
    elif i%4==0:
        bearing(m,(4,4,4),-1 if i in (12,20) else 1,4,2.44)
    elif i%4==2:
        lens(m,3.64,2,2,1.76)
    else:
        for s in SIDES:
            z = 2+s*1.65
            ram(m,(1.15,2,z),(9.83,2,z),.29)
            for x in (2.3,4.4,6.5,8.6):
                m.bar((x,3.77,z),(x+.54,3.77,2+s*.3),.42,.41,"steel")


def sculpt(kind, body):
    model = fleet.load_model(kind)
    detail = {"Commander":commander,"Spider":arachnid,"Walker04":fortress}[kind]
    if (model.mm,model.split)!=(body["mm"],body["split"]):
        raise ValueError("Stale dimensional master")
    for i,(frame,physical) in enumerate(zip(model.frames,body["frames"],strict=True)):
        if frame.size!=tuple(physical["size"]) or frame.split!=(0 if i else body["split"]):
            raise ValueError(f"{kind} frame {i} changed")
        shell = Shell(frame.size)
        pieces = []
        for (member,code,role),solids in frame.parts.items():
            mat = COAT[code]
            if kind=="Spider" and code==7 and member=="heavy_laser":
                mat = "red"
            for solid in solids:
                pieces.append((mat,[(normal,points) for points,normal in solid],None))
        # Same convex containment test and quantisation as the VXM1 exporter.
        # Never cull across a joint or the yaw split. The cut path adds its liner.
        masks = hidden_faces(pieces,64,split=frame.split)
        for (mat,faces,_),mask in zip(pieces,masks,strict=True):
            for (normal,points),hidden in zip(faces,mask,strict=True):
                if hidden:
                    continue
                panel = mat in ("plate","slab","dark") and max(np.ptp(points,axis=0))>5
                shell.mill([(points,normal)],mat,panel)
        # Sink flat end caps behind the new optics without shortening the
        # muzzle or moving the breech. Only remap the last fraction of a cell.
        end = {("Commander",14):11, ("Spider",0):74}.get((kind,i))
        if kind=="Walker04" and i in (14,18,22,26):
            end = 4
        if end:
            for j,(points,mat) in enumerate(shell.faces):
                p = np.array(points,float)
                p[:,0] -= .44*np.maximum(0,p[:,0]-end+1)
                shell.faces[j] = p,mat
        detail(shell,body,i)
        yield shell.arrays(frame.split,physical)
