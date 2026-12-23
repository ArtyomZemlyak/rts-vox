"""Bake original branch and meadow cutouts, each with a coverage-correct mip chain.
Use the asset tools Python environment (numpy, scipy, Pillow).
"""
from math import cos, sin, pi
from pathlib import Path
from random import Random

import numpy as np
from PIL import Image, ImageDraw
from scipy.ndimage import distance_transform_edt

ROOT = Path(__file__).resolve().parents[1] / "data/asset-studio/world"
SIDE = 512


def branch(draw, rng):
    def twig(x, y, angle, length, level):
        dx, dy = sin(angle), -cos(angle)
        end = x+dx*length, y+dy*length
        draw.line([(x,y), end], (105,89,52), width=(2,3,6)[level])
        for i in range(7):
            t = .16 + .13*i
            side = (-1)**i
            a = angle + side*rng.uniform(.36, 1.16)
            u, v = x+dx*t*length, y+dy*t*length
            if level:
                twig(u, v, a, length*rng.uniform(.39, .59)*(1.12-.34*t), level-1)
            else:
                r = rng.uniform(19,37)
                b = r*rng.uniform(.28,.50)
                lum = rng.uniform(.65,1.14)*(.86+.18*t)
                col = (int(140*lum), int(182*lum), int(64*lum))
                def point(f,k):
                    return u+r*f*sin(a)+k*b*cos(a), v-r*f*cos(a)+k*b*sin(a)
                for k, gain in ((-1,.85), (1,1.05)):
                    draw.polygon([point(0,0),point(.24,k*.8),point(.52,k),point(.72,k*.68),point(1,0)],
                                 tuple(int(c*gain) for c in col))
    twig(252,505,-.06,307,2)
    twig(238,446,.35,254,2)


def meadow(draw, rng):
    # Overlapping tufts with transparent holes. The mesh supplies the
    # large-scale green/gold tint and the darkening at the soil contact.
    for i in range(225):
        x = rng.uniform(74,438)
        y = rng.uniform(486,520)
        high = rng.triangular(60,459,227)
        bend = (x-256)*.36 + rng.uniform(-85,85)
        width = rng.uniform(2,7)
        lum = rng.uniform(.44,1.0)
        if i%7 == 0:
            color = (242,218,122)
        else:
            color = (169,218,96)
        def blade(t, side):
            return (x + bend*t*t + side*width*(1-t**1.5),
                    y - high*t + abs(bend)*.53*t**3)
        for j in range(7):
            a, b = j/7, (j+1)/7
            draw.polygon([blade(a,-1),blade(a,1),blade(b,1),blade(b,-1)],
                         tuple(round(c*lum*(.63+.45*b)) for c in color))
        if i%13 == 0 and high>210:
            u,v = blade(1,0)
            draw.line([(u,v),(u+bend*.13,v-26)],(203,190,126),width=3)


def bake(painter):
    img = Image.new("RGBA", (SIDE,SIDE))
    painter(ImageDraw.Draw(img), Random(93151))
    tex = np.asarray(img).copy()
    tex[:3,:,3] = tex[:,-3:,3] = tex[:,:3,3] = 0
    solid = tex[...,3] > 0
    tex[...,:3] = tex[tuple(distance_transform_edt(~solid, return_distances=False,
                                                   return_indices=True))][...,:3]
    target = float(solid.mean())
    result = bytearray()
    rgba = tex.astype('f')/255
    rgba[...,:3] **= 2.2
    while True:
        n = len(rgba)
        rgb = rgba[...,:3]**(1/2.2)
        alpha = rgba[...,3:]
        # Keep coverage near the material's 0.42 mask threshold. Never
        # amplify the transparent border to compensate for distant loss.
        pivot = np.quantile(alpha, 1-target)
        gain = 1.0 if n==SIDE else min(2., .425/max(.1, pivot))
        level = np.concatenate((rgb,np.clip(alpha*gain,0,1)),axis=2)
        result.extend(np.rint(level*255).astype('u1').tobytes())
        if n == 1:
            return bytes(result)
        rgba = rgba.reshape(n//2,2,n//2,2,4).mean(axis=(1,3))


if __name__ == "__main__":
    for name,painter in (("range-leaves",branch), ("range-meadow",meadow)):
        (ROOT / f"{name}.rgba").write_bytes(bake(painter))
