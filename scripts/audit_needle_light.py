"""Read-only source audit for the six conifer families in the published range kit."""
import argparse
import math
from pathlib import Path
import struct
from collections import Counter

def models(file):
    data = file.read_bytes()
    assert data[:4] == b"WKM3"
    position = 4
    while position < len(data):
        n, = struct.unpack_from("<H", data, position)
        name = data[position + 2:position + 2+n].decode()
        position += n + 2
        count, = struct.unpack_from("<I", data, position + 10)
        position += 14
        end = position + count * 36
        if name.startswith(("pine", "range_fir", "range_veteran")) and not name.endswith(("_limbs", "_stump", "_trunk")):
            yield name, list(struct.iter_unpack("<8fI", data[position:end]))
        position = end
    assert position == len(data)

def unit(x):
    length = math.hypot(*x)
    return tuple(q / length for q in x) if length else (0., 0., 0.)

def dot(a,b):
    return sum(x*y for x,y in zip(a,b))

def cross(u, v):
    x,y,z = u
    a,b,c = v
    return (y*c-z*b, z*a-x*c, x*b-y*a)

def subtract(a,b):
    return tuple(x-y for x,y in zip(a,b))

def corners(rows):
    for start in range(0, len(rows), 3):
        a,b,c = rows[start:start+3]
        edges = [subtract(q[:3], a[:3]) for q in (b,c)]
        (u,v), (s,t) = [subtract(q[6:8], a[6:8]) for q in (b,c)]
        det = u*t-v*s
        assert abs(det)>1e-8
        tu = [(p*t-q*v)/det for p,q in zip(*edges)]
        tv = [(q*u-p*s)/det for p,q in zip(*edges)]
        for r in (a,b,c):
            n = unit(r[3:6])
            tangent = unit(subtract(tu,[x*dot(n,tu) for x in n]))
            handed = 1 if dot(cross(n,tangent),tv)>=0 else -1
            yield r, handed, tangent

def counts(rows):
    keyset = set()
    all_fields = set()
    first = {}
    n = 0
    worst = 1.
    for r, hand, tangent in corners(rows):
        key = (r[:3],r[6:],hand)
        keyset.add(key)
        all_fields.add((r, hand, tangent))
        normal = r[3:6]
        if key in first and dot(first[key],normal)>=0.9995:
            worst = min(worst, dot(first[key],normal))
            continue
        first.setdefault(key, normal)
        n += 1
    assert len(rows) >= n >= len(keyset)
    assert n < 65536
    return len(rows), len(all_fields), len(keyset), n, math.degrees(math.acos(worst))

def stencil(p):
    xyz = [min(l,max(0,x*n+s)) for x,n,s,l in zip(p,(12,20,12),(9,1,9),(17.999,21.999,17.999))]
    fx,fy,fz = [q-int(q) for q in xyz]
    base = int(xyz[0]) + 19*int(xyz[2]) + 361*int(xyz[1])
    for y in (0,1):
        for z in (0,1):
            for x in (0,1):
                yield base+x+19*z+361*y,(1-fx,fx)[x]*(1-fy,fy)[y]*(1-fz,fz)[z]

def lighting(rows):
    density = [0.]*8303
    for i in range(0,len(rows),3):
        a,b,c = [q[:3] for q in rows[i:i+3]]
        u,v = rows[i][6:8]
        cover = [0.439,0.360,0.235,0.148][int(u>=0.5)+2*int(v>=0.5)]
        x,z = [tuple(d*m for d,m in zip(subtract(q,a),(12,20,12))) for q in (b,c)]
        area = math.hypot(*cross(x,z))/2
        for corner in (a,b,c):
            p = [(h+j+k)/6+r/2 for h,j,k,r in zip(a,b,c,corner)]
            for idx,w in stencil(p):
                density[idx] += w*area*cover/6
    openness = [math.exp(-d) for d in density]
    sky = [1.]*len(openness)
    for y in reversed(range(22)):
        for z in range(1,18):
            for x in range(1,18):
                i = x+z*19+y*361
                j = i+361
                sky[i] = 0.4*sky[j]*openness[j]+0.15*sum(sky[k]*openness[k] for k in (j-1,j+1,j-19,j+19))
    return sky

def quality(world):
    family = dict(models(world / "range-industrial.bin"))
    for name,rows in family.items():
        if name.endswith(("_mid","_far")):
            continue
        sky = lighting(rows)
        for suffix in ("","_mid","_far"):
            values = [sum(w*sky[i] for i,w in stencil(r[:3])) for r in family[name+suffix]]
            print(name+suffix, *(round(v,3) for v in (min(values),sum(values)/len(values),max(values))))
            assert min(values)<0.8 and max(values)>0.90
    mask = (world/"range-pines.rgba").read_bytes()[3:1024**2*4:4]
    cover = [0]*8
    lower = [0]*8
    for j,a in enumerate(mask):
        i = (j//1024//512)*4 + j%1024//256
        cover[i] += int(a>=108)
        lower[i] += int(a>=108 and j//1024%512>=256)
    profiles = [[0,1,1,2,4,6,6,0],[2,2,2,4,4,4,7,7],[0,1,3,3,3,5,5,5]]
    ratio = sum(w*sum(cover[t] for t in row) for w,row in zip((0.46,0.32,0.22),profiles))/sum(cover)
    skirt = [sum(lower[i]/cover[i] for i in row)/8 for row in profiles]
    print("mean cover ratio",round(ratio,4),"lower half share",*(round(a,3) for a in skirt))
    assert 0.98<ratio<1.02 and skirt[1]>skirt[0]>skirt[2]

def measure(world):
    mask = (world / "range-needles.rgba").read_bytes()[3:1024**2*4:4]
    bins = Counter((x%1024//512 + 2*(x//1024//512)) for x,a in enumerate(mask) if a>=108)
    coverage = [round(bins[i]/512**2,3) for i in range(4)]
    print("needle coverage", coverage)
    assert coverage == [0.439,0.360,0.235,0.148]
    total = [0]*4
    worst = 0.
    print("family,source,exact_with_tangent,uv_color_hand,welded,max_normal_error_deg")
    for name, rows in models(world / "range-industrial.bin"):
        values = counts(rows)
        print(name,*values[:-1],round(values[-1],3),sep=",")
        total = [a+b for a,b in zip(total, values)]
        worst = max(worst, values[-1])
    print("total", total, "max normal error", round(worst,3))
    old = total[0]*64
    new = total[-1]*56 + total[0]*2
    print("prototype vertex + index bytes", old, new, "saving", f"{1-new/old:.1%}")
    assert new < old and worst < 1.82
    quality(world)

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    measure(parser.parse_args().root / "data/asset-studio/world")
