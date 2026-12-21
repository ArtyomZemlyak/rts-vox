"""Opaque branch clusters keep identical silhouettes in depth and shadow."""
import math
from .geometry import cone, ring, triangle


def pine(lod):
    out = []
    cone(out, list(ring(0, -.035, 0, .092, (9, 6, 4)[lod])), (0, .98, 0), 0x684732)
    tiers, count = [(7, 18), (5, 12), (3, 5)][lod]
    for j in range(tiers):
        t = j/tiers
        y, radius = .22+.66*t, .49*(1-.81*t)
        tip = (0, min(1., y+.37-.12*t), 0)
        shade = [0x234637, 0x2d5940, 0x366547, 0x467250, 0x547e50][min(int(5*t), 4)]
        cone(out, list(ring(0, y, 0, radius, count, j*2.39, .38)), tip, shade, lod < 2)
        if lod == 0:
            for i in range(9):
                a = j*2.39+math.tau*i/9
                x, z = radius*math.cos(a), radius*math.sin(a)
                cone(out, list(ring(.73*x, y+.018, .73*z, radius*.31, 6, a, .31)),
                     (.34*x, y+.16, .34*z), shade)
    return out


def shrub():
    out = []
    cone(out, list(ring(0, -.22, 0, .13, 6)), (0, .68, 0), 0x52402b)
    for i in range(6):
        x, z = .26*math.cos(i*2.4), .26*math.sin(i*2.4)
        cone(out, list(ring(x, -.06, z, .28, 8, i, .3)), (.69*x, .63+i*.068, .69*z),
             [0x51672d, 0x718340, 0x415c32][i % 3])
    return out


def grass():
    out = []
    for i in range(8):
        x, z = math.cos(i*2.4), math.sin(i*2.4)
        triangle(out, (.13*x-.06*z, -.15, .13*z+.06*x), (.13*x+.06*z, -.15, .13*z-.06*x),
                 (.42*x, .5+i*.07, .42*z), [0x7d8c46, 0x9e9a51, 0x60783d][i % 3])
    return out


def boulder():
    out = []
    edge = list(ring(0, .09, 0, .54, 9, .8, .26))
    top = [(x*.65+.045, .66+.31*math.sin(i*1.7), z*.67) for i, (x, _, z) in enumerate(edge)]
    for i in range(len(edge)):
        a, b, c, d = edge[i-1], edge[i], top[i], top[i-1]
        triangle(out, a, d, b, 0x706f68)
        triangle(out, b, d, c, 0x807e76)
        triangle(out, d, (0, .92, 0), c, 0x98948a)
        triangle(out, a, b, (0, -.62, 0), 0x615e55)
    return out
