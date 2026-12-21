"""Right-handed, Y-up triangles in a unit owner's local frame."""
import math


def sub(a, b):
    return tuple(x-y for x, y in zip(a, b))


def triangle(out, a, b, c, tint):
    u, v = sub(b, a), sub(c, a)
    n = [u[1]*v[2]-u[2]*v[1], u[2]*v[0]-u[0]*v[2], u[0]*v[1]-u[1]*v[0]]
    length = math.hypot(*n)
    for p in (a, b, c):
        out.append((*p, *(x/length for x in n), tint))


def box(out, lo, hi, tint):
    for axis in range(3):
        for side in range(2):
            pts = []
            for u, v in [(0, 0), (1, 0), (1, 1), (0, 1)]:
                bits = [side, u, v]
                pts.append(tuple((lo, hi)[bits[(i-axis) % 3]][i] for i in range(3)))
            if not side:
                pts.reverse()
            triangle(out, *pts[:3], tint)
            triangle(out, pts[2], pts[3], pts[0], tint)


def ring(x, y, z, radius, count, angle=0, ragged=0):
    for i in range(count):
        a = angle + math.tau*i/count
        r = radius*(1-ragged*(i % 2))
        yield x+r*math.cos(a), y+ragged*(i % 2)*radius*.35, z+r*math.sin(a)


def cone(out, points, tip, tint, close=True):
    for a, b in zip(points, points[1:]+points[:1]):
        triangle(out, b, a, tip, tint)
        if close:
            triangle(out, a, b, (tip[0], points[0][1], tip[2]), tint)
