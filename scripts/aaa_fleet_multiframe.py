"""Wave 5 surface tooling in Foundry coordinates (X forward, Y up, Z lateral).

Keep the editable Foundry solids as the dimensional masters, including each
individual tread, boom and foot. Work in frame-local cells up to GLB export.
"""
import math

import numpy as np

import foundry_fleet as fleet
import vxm2_compile as vx

# Order follows meridian.PALETTE. Only small recognition strips use team tint.
COAT = (None, "plate", "well", "ice", "rubber", "gun", "gun", "blue",
        "slab", "bronze", "bronze", "dark", "ice", "steel", "dark")
SIDES = (-1, 1)


class Shell:
    def __init__(self, dims):
        self.dims = dims
        self.faces = []

    def face(self, points, mat):
        self.faces.append((points, mat))

    def band(self, a, b, mat):
        for i in range(len(a)):
            self.face([a[i-1], a[i], b[i], b[i-1]], mat)

    def mill(self, solid, mat, panel):
        """Cut a narrow shadow gap and exposed metal chamfer into broad plates."""
        for points, normal in solid:
            p = np.array(points)
            n = np.asarray(normal)
            if panel and len(p) >= 4 and n[1] > -.6:
                span = np.sort(np.ptp(p, axis=0))
                if span[1] > 1.15 and span[2] > 2.3:
                    c = p.mean(0)
                    lip = c + .93*(p-c) - .042*n
                    cap = c + .86*(p-c) - .016*n
                    self.band(p, lip, "well")
                    self.band(lip, cap, "gun" if mat == "slab" else "steel")
                    p = cap
            self.face(p, mat)

    def tube(self, a, b, r, mat, bore=0, sides=16):
        a, b = np.array(a), np.array(b)
        w = (b-a)/np.linalg.norm(b-a)
        u = np.cross(np.eye(3)[np.argmin(abs(w))], w)
        u /= np.linalg.norm(u)
        angle = np.arange(sides)[:, None]*(math.tau/sides)
        ray = np.cos(angle)*u + np.sin(angle)*np.cross(w, u)
        k = min(.075, (r-bore)*.28, np.linalg.norm(b-a)*.22)
        rings = [a+(r-k)*ray, a+w*k+r*ray, b-w*k+r*ray, b+(r-k)*ray]
        for lo, hi in zip(rings, rings[1:]):
            self.band(lo, hi, mat)
        if bore:
            self.band(rings[-1], b+bore*ray, mat)
            self.band(b+bore*ray, a+bore*ray, "well")
            self.band(a+bore*ray, rings[0], mat)
        else:
            self.face(rings[0][::-1], mat)
            self.face(rings[-1], mat)

    def bar(self, a, b, width, height, mat):
        a, b = np.array(a), np.array(b)
        w = (b-a)/np.linalg.norm(b-a)
        u = np.cross([0, 1, 0] if abs(w[1]) < .99 else [1, 0, 0], w)
        u /= np.linalg.norm(u)
        v = np.cross(w, u)
        outline = np.array([(1,-.66),(1,.66),(.66,1),(-.66,1),
                            (-1,.66),(-1,-.66),(-.66,-1),(.66,-1)])
        rim = outline @ np.stack((width*u, height*v))*.5
        self.band(a+rim, b+rim, mat)
        self.face((a+rim)[::-1], mat)
        self.face(b+rim, mat)

    def arrays(self, split, physical):
        from aaa_fleet_surface import FINISH
        # A continuous planar UV chart per polygon, including the cap fans.
        points, charts, flags, centers, scales = [], [], [], [], []
        for polygon, mat in self.faces:
            p = np.asarray(polygon)
            ix = np.arange(1, len(p)-1)
            fan = np.stack((np.zeros_like(ix), ix, ix+1), 1)
            points.append(p[fan])
            centers.extend([(p.max(0)+p.min(0))*.5]*len(ix))
            scales.extend([max(2.4, np.linalg.norm(np.ptp(p,axis=0)))]*len(ix))
            tile = list(FINISH).index(mat)
            charts.extend([(tile%4, tile//4)]*len(ix))
            flags.extend([int(mat == "iff")]*len(ix))
        t = np.concatenate(points)
        if t.min() < -.00001 or (t-np.asarray(self.dims)).max() > .00001:
            raise ValueError(f"Outside {self.dims}: {t.min((0,1))}, {t.max((0,1))}")
        t = np.clip(t, 0, self.dims)
        # A few legacy bevels extend past the last occupied cell (notably
        # shin caps). Compress only the outer cell, keeping interior joint
        # anchors fixed and preserving the bevel instead of flattening it.
        grid = np.frombuffer(bytes.fromhex(physical["cells"]),"u1").reshape(self.dims[::-1])
        occupied = np.argwhere(grid)[:,::-1]
        for axis, (low,high) in enumerate(zip(occupied.min(0),occupied.max(0)+1)):
            xyz = t[:,:,axis]
            if xyz.min() < low-1e-6:
                depth = low+1-xyz
                xyz[depth>0] = low+1-.999*depth[depth>0]/depth.max()
            if xyz.max() > high+1e-6:
                depth = xyz-(high-1)
                xyz[depth>0] = high-1+.999*depth[depth>0]/depth.max()
        t = np.where(abs(t-np.rint(t)) < 1e-7, np.rint(t), t)
        keep = vx.valid_areas(t)
        t = t[keep]
        def unit(v):
            return v / np.linalg.norm(v, axis=1, keepdims=True)
        n = unit(np.cross(t[:,1]-t[:,0], t[:,2]-t[:,0]))
        axis = np.eye(3)[np.argmin(abs(n),axis=1)]
        u = unit(np.cross(axis,n))
        v = np.cross(n,u)
        local = t - np.array(centers)[keep,None]
        st = np.stack([(local*e[:,None]).sum(2) for e in (u,v)],2)
        st = .5+.84*st/np.array(scales)[keep,None,None]
        uv = (np.array(charts)[keep,None]+st)*.25
        p = t.reshape(-1,3)
        f = np.arange(len(p)).reshape(-1,3)
        layers = (t[:,:,1].mean(1)>=split) & bool(split)
        normals = np.repeat(n,3,axis=0)
        uv = uv.reshape(-1,2)
        return p,normals,uv,vx.compute_tangents(p,normals,uv,f),f,layers,np.array(flags,"u1")[keep]


def skoba(m, variant):
    for s in SIDES:
        z = 8+s*4
        # Three concentric lips leave the compressor and its hot throat visible.
        for x,r,bore,mat in ((.93,1.35,1.09,"steel"),(.78,1.14,.91,"blue"),
                             (.72,.94,.79,"gun"),(.88,.77,.58,"ice")):
            m.tube((x+.22,4.5,z),(x,4.5,z),r,mat,bore,24)
        for i in range(10):
            a = math.tau*i/10
            m.bar((1.02,4.5+.32*math.cos(a),z+.32*math.sin(a)),
                  (.98,4.5+.74*math.cos(a+.28),z+.74*math.sin(a+.28)),.105,.09,"gun")
        m.tube((1.13,4.5,z),(.68,4.5,z),.32,"steel")
        z = 8+s*(3.45 if variant=="compact" else 5.25)
        for x in (11,20,27):
            m.bar((x,3.37,z),(x+2.6,3.37,z),.48,.21,"gun")
            for j in range(3):
                u = x+.22+j*.78
                m.bar((u,3.51,z-.21),(u+.27,3.51,z+.21),.16,.085,"bronze")
        m.bar((23.4,3.32,z),(24.5,3.32,z),1.54,.21,"iff")
        if variant=="cargo":
            for x in (12.5,20.7):
                m.bar((x-1.29,1.3,z),(x+1.29,1.3,z),1.52,1.02,"bronze")
                for u in (x-.86,x+.86):
                    m.bar((u,.76,z),(u,1.85,z),.22,1.67,"gun")
                m.bar((x-.59,1.3,z+s*.77),(x+.59,1.3,z+s*.77),.08,.64,"mark")
    for x,r,bore,mat in ((.34,.83,.64,"gun"),(.26,.65,.56,"bronze"),(.31,.53,0,"ice")):
        m.tube((.67,4.53,8),(x,4.53,8),r,mat,bore,24)


def battery(m, index):
    if index:
        # Fluted cooling jacket and concentric, bored muzzle brake.
        for j in range(14):
            a = math.tau*j/14
            y,z = 3+2.79*math.cos(a),6+3.99*math.sin(a)
            m.bar((4.3,y,z),(26.9,y,z),.32,.32,"gun" if j%2 else "steel")
        for x,r,bore,mat in ((29.98,2.88,2.36,"gun"),(29.95,2.36,2.16,"steel"),
                             (29.92,2.16,1.93,"blue"),(29.91,1.93,0,"well")):
            m.tube((29.64,3,6),(x,3,6),r,mat,bore,32)
        return
    for s in SIDES:
        z = 21+8*s
        for a,b,r,mat in ((-.4,.17,2.94,"well"),(.1,.42,2.46,"steel"),
                          (.38,.61,1.91,"gun"),(.59,.68,1.26,"bronze")):
            m.tube((54,11,z+s*a),(54,11,z+s*b),r,mat,0,24)
        for y in (10,12.6):
            m.tube((41,y,z),(50,y,z),.62,"gun")
            m.tube((49.8,y,z),(53,y,z),.37,"steel")
        for j in range(6):
            x = 24.7+2.46*j
            m.bar((x,9.6,21+15.93*s),(x+.61,13.55,21+15.93*s),.62,.65,"slab")
        m.bar((25,14.04,21+13*s),(31,14.04,21+13*s),1.2,.23,"iff")
        m.tube((57.1,13.2,21+6.46*s),(58.15,13.2,21+6.46*s),.83,"well")
        m.tube((58.12,13.2,21+6.46*s),(58.23,13.2,21+6.46*s),.59,"ice")
    # Stepped octagonal foundation between the four original outriggers.
    for y,r,mat in ((3.85,10.2,"slab"),(4.79,9.6,"gun"),(5.47,9.2,"steel")):
        m.tube((41,y-.84,21),(41,y+.47,21),r,mat,7.9,8)


def geothermal(m, index):
    if index:
        # Rear exchanger, two independently staggered banks of cooling fins.
        for y,r,bore,mat in ((20.67,2.83,2.34,"gun"),(20.8,2.35,1.91,"bronze"),
                             (20.72,1.91,1.33,"hot"),(20.79,1.27,0,"red")):
            m.tube((14.4,19.93,19),(14.4,y,19),r,mat,bore,32)
        for s in SIDES:
            for j in range(9):
                x = 7.6+1.47*j
                y = 21.22-.168*(x-7.6)
                m.bar((x,y-.35,19+s*3.25),(x+.6,y-.69,19+s*6.38),.95,.49,"gun")
                m.bar((x,y-.08,19+s*3.52),(x+.52,y-.4,19+s*6.03),.36,.16,"hot")
            m.bar((11,16.3,19+s*8.15),(14,16.3,19+s*8.15),.3,.54,"iff")
        return
    for s in SIDES:
        for i in range(7):
            x = 26.4+i*1.12
            m.tube((x,27.48,19+s*2.26),(x+.5,27.48,19+s*2.26),
                   .89,"hot" if i%2 else "bronze",.57)
        for j in range(6):
            x = 29.5+2.68*j
            z = 19+s*15.46
            m.bar((x,7.52,z-1.84),(x+.28,7.52,z+1.84),1.73,.41,"dark")
            m.bar((x,7.74,z-1.37),(x+.19,7.74,z+1.37),.29,.1,"hot")
        m.bar((20.1,27.8,19+s*3.5),(22.6,27.8,19+s*3.5),.69,.55,"iff")
    m.tube((36.62,27.5,19),(37.08,27.5,19),1.66,"gun",1.14,24)
    m.tube((36.87,27.5,19),(37.04,27.5,19),1.13,"hot",.78,24)


def rover(m, index):
    if index:
        s = 1 if index>2 else -1
        for d,r,bore,mat in ((1.69,4.54,4.19,"gun"),(1.81,3.08,2.66,"steel"),
                             (1.87,2.67,2.44,"blue"),(1.95,1.73,1.46,"plate")):
            m.tube((6,6,2+s*(d-.52)),(6,6,2+s*d),r,mat,bore,24)
        for j in range(8):
            a = math.tau*j/8
            x,y = 6+1.93*math.cos(a),6+1.93*math.sin(a)
            m.tube((x,y,2+s*1.6),(x,y,2+s*1.97),.19,"steel",0,6)
        return
    for s in SIDES:
        for x in (3.3,25.9):
            z = 14+5.45*s
            m.bar((x,15.95,z),(x+8.57,15.95,z),2.65,.42,"slab")
            m.bar((x+1,15.95,z),(x+2.63,15.95,z),2.81,.66,"iff")
            for i in range(5):
                u = x+4.65+i*.62
                m.bar((u,16.21,z-.83),(u+.38,16.21,z+.83),.25,.12,"gun")
        for i in range(3):
            z = 14+s*(1.9+i*.73)
            m.tube((36.7,11.9,z),(37.13,11.9,z),.34,"gun",0,12)
            m.tube((37.12,11.9,z),(37.21,11.9,z),.24,"ice" if i==0 else "blue",0,12)


def walker(m, body, index):
    iris = body["kind"] == "Iris"
    if index:
        # Use the actual staggered knee and ankle locations, including the
        # asymmetric two-cell difference in Strider's rear starboard leg.
        attach = body["frames"][index]["attach"]
        at = np.array(attach["at"],float)
        pivot = np.array(attach["pivot"],float)
        s = 1 if at[2] > body["frames"][0]["size"][2]/2 else -1
        if index%3:
            end = pivot + np.array(body["frames"][index+1]["attach"]["at"])-at
            shift = np.array([-np.sign(end[0]-pivot[0])*s,0,1.])*s
            if not iris:
                shift = np.array([0,0,s])
            for side in SIDES:
                a = .83*pivot+.17*end+side*shift*(1.1 if iris else .83)
                b = .26*pivot+.74*end+side*shift*(1.1 if iris else .83)
                m.tube(a,b,.31 if iris else .23,"steel",0,10)
                m.tube(a,.43*a+.57*b,.45 if iris else .34,"gun",0,12)
                m.tube(.47*a+.53*b,.39*a+.61*b,.47 if iris else .36,"bronze",0,12)
        else:
            for d in (-1,1):
                x,y,z = pivot
                m.bar((x-.73,y-.94,z+d*.84),(x+.77,y-.94,z+d*.84),.41,.4,"steel")
        return
    if iris:
        for x,r,bore,mat in ((30.66,1.39,1.13,"steel"),(30.57,1.13,.97,"red"),
                             (30.71,.97,.78,"gun"),(30.6,.78,.46,"blue"),(30.65,.46,0,"ice")):
            m.tube((30.16,38.5,21),(x,38.5,21),r,mat,bore,32)
        for s in SIDES:
            m.bar((26,24,21+9.75*s),(28.92,24,21+9.75*s),1.62,.97,"iff")
            for j in range(5):
                x = 9.24+j*.98
                m.bar((x,19,21+s*10.86),(x+.7,24,21+s*10.86),.27,.36,
                      "red" if j==2 else "gun")
    else:
        for s in SIDES:
            z = 9.5+2.5*s
            m.tube((18.55,21,z),(19.99,21,z),.94,"gun",.62,16)
            m.tube((19.5,21,z),(19.97,21,z),.61,"steel",.45,16)
            m.bar((7.5,14,10+s*7.12),(10.8,14,10+s*7.12),.36,.92,"iff")
        m.bar((17.36,23.18,9.04),(17.36,23.18,10.96),.19,.47,"ice")


def sculpt(kind, body):
    base, _, variant = kind.partition("/")
    form = {"":0,"compact":1,"cargo":2}[variant] if base=="SkobaDrone" else None
    model = fleet.load_model(base, form=form)
    if len(model.frames) != len(body["frames"]) or model.split != body["split"]:
        raise ValueError("Stale dimensional master")
    for i, frame in enumerate(model.frames):
        if tuple(body["frames"][i]["size"]) != frame.size:
            raise ValueError("Frame dimensions changed")
        shell = Shell(frame.size)
        for (member, code, role), solids in frame.parts.items():
            mat = COAT[code]
            if base=="Fumarole":
                mat = {7:"hot",9:"hot",12:"red",14:"plate"}.get(code,mat)
            if base=="Iris" and code==9:
                mat = "red"
            if base=="ArtilleryTurretT3" and not i and member!="crown" and code in (1,6,8):
                mat = "slab"
            for solid in solids:
                shell.mill(solid,mat,mat in ("plate","slab","dark"))
        if base=="SkobaDrone":
            skoba(shell,variant)
        elif base in ("Iris","Strider"):
            walker(shell,body,i)
        else:
            {"Fumarole":geothermal,"Meridian":rover,"ArtilleryTurretT3":battery}[base](shell,i)
        yield shell.arrays(frame.split,body["frames"][i])
