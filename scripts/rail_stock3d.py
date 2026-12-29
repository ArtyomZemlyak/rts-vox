"""Modular rolling stock. All stations use world dm relative to lane centre.

Run with the exported 100 mm grids. Body registration and variable-width
assembly remain in the game. The exporter validates the actual RSH1 readback.
Use rail_review.py for quick orthographic silhouette proofs.
"""
from math import cos, sin, pi, tau, copysign, sqrt
from pathlib import Path
import argparse
import hashlib
import json

import numpy as np

from rail_finish import ROOT
from rail_sculpt import (X, Y, Z, add, mult, sub, mix, unit, dot, cross, Model, encode, read, SCALE,
                         REAR, FRONT, INNER_REAR, INNER_FRONT, PORT, STARBOARD, BRIDGE,
                         LEFT_FAN, RIGHT_FAN, DRUM, TREAD_A, TREAD_B)


def signed(v, q):
    return copysign(abs(v)**q, v)


def oval(x, base, roof, half, z=0., q=.72, steps=24):
    return [(x, .5*(base+roof+(roof-base)*signed(sin(tau*i/steps), q)),
             z-half*signed(cos(tau*i/steps), q)) for i in range(steps)]


def shell(m, coat, stations, steps=24, q=.72, caps=True):
    m.loft([oval(*s, q=q, steps=steps) for s in stations], coat, caps=caps)


def piston(m, a, b, r, coat="red", n=10):
    for u, v, size, mat in ((0, .54, 1., coat), (.54, .93, .61, "rim"),
                            (.47, .57, 1.17, "dark"), (.87, 1, .99, "iron"),
                            (.58, .62, .71, "gold")):
        m.tube(mix(a, b, u), mix(a, b, v), size*r, mat, steps=n)


def pipe(m, points, r, mat="gold", n=8):
    """A continuous bent pipe with mitered internal sections."""
    rings = []
    for i, p in enumerate(points):
        from rail_sculpt import frame
        u, v, _ = frame(points[max(0, i-1)], points[min(i+1, len(points)-1)])
        rings.append([add(p, add(mult(u, r*cos(tau*j/n)), mult(v, r*sin(tau*j/n)))) for j in range(n)])
    m.loft(rings, mat)


def port(m, x, sign, y=10.7):
    """Drawgear housing aligned to the existing coupling, never across it."""
    def p(d):
        return (x-sign*d, y, 0.)
    m.beam(p(6.7), p(2), 9.6, 4.3, "iron", .85, .24)
    m.tube(p(2), p(.5), 2.15, "seal", steps=12)
    m.beam(p(1.1), p(.06), 6.7, 3.4, "iron", .6, .2)
    for s in (-1, 1):
        yoke_a = add(p(5.66), (0., -.72, s*5.91))
        yoke_b = add(p(.36), (0., -.24, s*3.19))
        m.beam(yoke_a, yoke_b, 1.26, 1.67, "iron", .38)
        m.tube(add(yoke_b, (0., -1.43, 0.)), add(yoke_b, (0., 1.39, 0.)), .34, "rim", steps=8)
    m.beam(p(.15), p(.02), 3.9, 1.98, "dark", .32)
    for s in (-1, 1):
        head = add(p(.28), (0, 0, s*2.64))
        m.tube(head, add(head, (sign*.25, 0, 0)), .42, "gold", steps=6)


def tyre(m, x, side):
    """Closed turned profile, from the inboard flange to the dished face.

    The 4.49 dm rolling radius also drives the live axle in moving.rs.
    Keep a vertex on the rail at rest. Use the old tube's winding and
    circumferential UV direction on both sides of the wagon.
    """
    angles = [tau*i/36 for i in range(36)]
    def ring(d, r):
        return [(x+side*r*cos(a), 4.5+r*sin(a), side*d) for a in angles]

    back = ring(7.8, 4.49)
    flange = ring(8.7, 4.49)
    tread = ring(12.05, 4.43)
    shoulder = ring(12.05, 3.56)
    lip = ring(12.18, 3.26)
    dish = ring(11.79, 3.26)
    m.cap(back, "iron", reverse=True)
    m.band(back, flange, "iron", smooth=True)
    m.band(flange, tread, "rim", smooth=True)
    m.band(tread, shoulder, "rim")
    m.band(shoulder, lip, "iron", smooth=True)
    m.band(lip, dish, "iron", smooth=True)
    m.cap(dish, "dark")


def truck(m):
    """A pair of independent wheelsets. In a Bogie, REAR and FRONT are
    stationary axle ends. Their bearings share the mounted tyre diameter
    transform, but only TREAD_A and TREAD_B roll."""
    with m.part("cast bolster", ao=.71):
        m.tube((0., 6.31, 0.), (0., 9.6, 0.), 4.31, "iron", steps=16, bevel=.31)
        m.tube((0., 7.81, 0.), (0., 8.93, 0.), 5.17, "dark", steps=16)
        m.beam((0, 6.2, -12), (0, 6.2, 12), 6., 3.6, "iron", 1.3)
        m.beam((0, 4.2, -11), (0, 4.2, 11), 3.7, 4., "dark", 1.0)
    for s in (-1, 1):
        with m.part("journal frame", ao=.94):
            m.beam((-9.7, 8.93, s*13.1), (9.7, 8.93, s*13.1), 3.5, 4.87, "dark", .51)
            m.beam((-8.7, 7.16, s*13.1), (8.7, 7.16, s*13.1), 2., 1.3, "dark", .32)
            m.beam((-7.4, 7.7, s*13.5), (7.4, 7.7, s*13.5), 1.72, .58, "iron", .22)
            for dx in (-1, 1):
                m.beam((dx*.7, 3.4, s*13), (dx*5.9, 7.1, s*13), 1.4, 1.4, "iron", .43)
                m.tube((dx*1.52, 3.7, s*13.34), (dx*1.52, 7.6, s*13.34), .87, "seal", steps=8)
                for y in (4.6, 5.5, 6.4):
                    m.tube((dx*1.52, y, s*13.34), (dx*1.52, y+.51, s*13.34), 1., "gold", steps=8)
            m.tube((0, 4.4, s*12), (0, 4.4, s*14.4), 1.53, "dark")
            m.tube((0, 4.4, s*14.4), (0, 4.4, s*14.65), .87, "rim", steps=6)
            brake(m, 0., s, 4.23)
        with m.part("driven axle", TREAD_A if s == -1 else TREAD_B, ao=.87):
            x = s*6.
            m.tube((x, 4.5, -9), (x, 4.5, 9), 1.62, "dark", steps=12)
            for side in (-1, 1):
                def p(d):
                    return x, 4.5, side*d
                tyre(m, x, side)
                m.tube(p(11.74), p(13.57), 2.48, "iron", steps=16, r2=2.07)
                # The torque witness belongs to the turning face, never
                # the stationary bearing cap. Keep it inside the tyre OD.
                # Clock the factory marks in axle space. Both ends of a
                # shaft share the phase, including after a fracture.
                phase = s*pi/9
                def mark(off, r):
                    return (x+off*cos(phase)+r*sin(phase),
                            4.5+off*sin(phase)-r*cos(phase), side*12.16)
                for off, mat in ((-.46, "gold"), (.31, "frost")):
                    m.beam(mark(off, 2.66), mark(off, 4.08),
                           .63, .32, mat, .07, up=Z)
                # Behind the journal, match the seal to the 12-sided collar.
                # The shaft fills its bore. Solid caps avoid two annular
                # UV seams and a buried return wall per wheel.
                m.tube(p(13.52), p(14.03), 2.06, "seal", steps=12)
                m.tube(p(13.92), p(14.31), 1.81, "iron", steps=12)
                m.tube(p(13.99), p(14.51), .92, "dark", steps=8)
                m.tube(p(14.42), p(14.59), .46, "seal", steps=6)


def radial(x, a, radius, y=23.5, z=.5):
    return x, y+cos(a)*radius, z+sin(a)*radius


def vane(m, x0, x1, angle, span, outer, inner, mat, count=6, twist=0.):
    """Closed segment of a helical armor band. Gaps remain open between vanes."""
    def ring(x, r):
        phase = angle+twist*(outer-r)/(outer-inner)
        return [radial(x, phase+span*i/count, r) for i in range(count+1)]
    a, b, c, d = ring(x0, outer), ring(x1, outer), ring(x1, inner), ring(x0, inner)
    for u, v in ((a, b), (b, c), (c, d), (d, a)):
        m.band(u, v, mat, True, loop=False)
    m.quad(a[0], b[0], c[0], d[0], mat)
    m.quad(d[-1], c[-1], b[-1], a[-1], mat)


def cutter(m):
    """A spoke head with swept muck ports, nested disc cutters and launch rams."""
    def axle(x):
        return x, 23.5, .5
    with m.part("spoil channels", DRUM):
        m.tube(axle(113.3), axle(124.61), 16.84, "dark", 13.7, 48, .38)
        m.tube(axle(116.22), axle(121.22), 14.71, "seal", steps=40)
        m.tube(axle(120.71), axle(125.61), 7.27, "iron", steps=24, bevel=.38)
        m.tube(axle(122.83), axle(126.24), 17.21, "ink", 14.36, 48, .31)
        m.tube(axle(125.94), axle(126.31), 14.31, "iron", 13.6, 48)
        for j in range(6):
            a = tau*j/6
            vane(m, 114.7, 123.36, a+.012, .997, 17.57, 16.43, "iron", 7)
            vane(m, 116.3, 120.81, a+.176, .66, 17.68, 17.11, "seal", 4)
            for t in range(2):
                vane(m, 116.32, 120.77, a+.235+.331*t, .186, 17.79, 17.41, "dark", 2)
            vane(m, 121.3, 126.41, a-.11, .626, 15.1, 5., "dark", 4, .41)
            vane(m, 121.36, 123.71, a+.57, .16, 14., 6., "iron", 2, .37)
            vane(m, 126., 127.2, a-.13, .249, 14.96, 5., "iron", 3, .41)
            vane(m, 126.1, 126.96, a+.189, .32, 15., 6., "ink", 3, .41)
            # Saddle-backed cutter cartridges. Tool edges protrude in front
            # of the carrier. The swept gaps continue to a dark spoil chamber.
            for d in (0., .46):
                t = a+d
                r = 14.9 if d == 0. else 9.01
                p = radial(126.91, t, r)
                n = (0., cos(t), sin(t))
                tangent = (0., -sin(t), cos(t))
                for face in (-1, 1):
                    q = add(p, mult(n, face*1.43))
                    m.beam(sub(q, X), add(q, mult(X, 1.72)), 2.94, 1.18,
                           "iron", .33, .21, up=n)
                    end = add(q, X)
                    m.tube(end, add(end, mult(n, .76*face)), .72, "seal", steps=8)
                    m.tube(end, add(end, mult(n, .88*face)), .44, "rim", steps=6)
                end = add(p, mult(X, 1.46))
                m.tube(sub(end, n), add(end, n), 1.68, "seal", steps=12)
                for shift in (-.63, .63):
                    q = add(end, mult(n, shift))
                    m.tube(q, add(q, mult(n, .41)), 1.92, "rim", steps=12, bevel=.13)
                for k in (-1., 1.):
                    screw(m, add(p, mult(tangent, k*2.61)), X, .29)
            for k in range(3):
                screw(m, radial(126.31, a+.47+k*.132, 15.77), X, .41)
        m.tube(axle(125.), axle(128.51), 5.92, "iron", steps=12, bevel=.28)
        m.tube(axle(128.11), axle(129.48), 4.72, "dark", steps=12, r2=4.1)
        m.tube(axle(128.86), axle(130.73), 2.98, "ink", steps=12, r2=2.27)
        for j in range(3):
            a = tau*j/3
            vane(m, 130., 131.65, a+.11, 1.79, 2.23, .41, "iron", 3, .56)
            for t in (a, a+pi/3):
                screw(m, radial(128.51, t, 5.11), X, .25)
    with m.part("thrust collar", ao=.88):
        m.tube(axle(110.2), axle(113.12), 16.14, "dark", steps=36, bevel=.41)
        m.tube(axle(113.), axle(113.46), 15.72, "iron", 13.31, 36)
        m.tube(axle(96.), axle(112.), 9.61, "seal", steps=32)
        for x in (98.4, 101.01, 103.62, 106.23):
            m.tube(axle(x), axle(x+.87), 10.31, "iron", 9.46, 24)
        for j in range(6):
            a = pi/6+j*pi/3
            piston(m, radial(93., a, 12.63), radial(111., a, 12.63), 2.46, "iron", 12)
            m.tube(radial(97., a, 12.63), radial(98.11, a, 12.63), 2.78, "dark", steps=12)
            pipe(m, [radial(95., a-.27, 11.59), radial(99.41, a-.27, 12.67),
                     radial(106., a-.27, 13.3), radial(109., a-.27, 12.72),
                     radial(111., a-.27, 12.23)], .62, "iron")
        for s in (-1, 1):
            flank(m, [(90.21, 13.6), (99.1, 16.17), (104., 24.01), (100.14, 31.91),
                      (90.21, 33.84)], s*16.1, "ink", 3.6, .27, .41, (0, 2, 3))
            for i in range(3):
                x = 93.29+1.81*i
                m.beam((x, 20., s*16.2), (x+2.21, 26.81, s*16.2), 1., .38, "seal", .16)
        # Three armoured spokes transmit the thrust through the crown.
        for j in (-1, 0, 1):
            a = .61*j
            vane(m, 92.46, 99.91, a-.24, .48, 16.56, 13.01, "iron", 4)
            vane(m, 99.85, 106.22, a-.17, .34, 16.09, 14.37, "ink", 4)


def borer(m):
    with m.part("thrust frame"):
        port(m, 4., -1, 10.91)
        chine(m, [(7., 9., 14., 6.), (13., 8., 16., 13.),
                  (33., 8., 16., 14.), (44., 9., 16., 11.), (68., 9., 16., 11.),
                  (74., 8., 16., 14.), (98., 8., 16., 14.), (113., 9., 14., 8.)], "dark")
        chine(m, [(9.7, 14., 25., 8.), (16.2, 12., 34., 11.74),
                  (38., 12., 34., 11.74), (68., 12., 33., 10.71), (84., 13., 32., 9.)],
              "iron")
        for s in (-1, 1):
            for x in (27.5, 87.5):
                flank(m, [(x-16., 16.31), (x-12.1, 10.), (x+9.11, 10.02),
                          (x+18.41, 16.64)], s*15.71, "ink", 3.61, .22, .28)
                flank(m, [(x-12.91, 15.71), (x-10.31, 11.01), (x+7.1, 11.01),
                          (x+13.71, 15.71)], s*15.97, "iron", .41, .16, lock=(0, 2))
                for u in (-7.46, -2.16, 3.14):
                    m.beam((x+u, 13., s*16.05), (x+u+3.78, 13., s*16.05),
                           .41, .41, "seal", .11)
            flank(m, [(36.16, 15.91), (46.73, 10.81), (65.17, 10.81), (74.41, 15.91)],
                  s*13.21, "dark", 3.71, .28)
            for y in (11.31, 13.1):
                m.beam((41., y, s*13.54), (70., y, s*13.54), 1.1, 1.38, "iron", .28)
    with m.part("fixed rear shield"):
        chine(m, [(66., 15., 34., 10.), (75., 10., 38., 15.14),
                  (90., 10., 38., 16.4), (97., 12., 35., 14.)], "dark", .31)
        for s in (-1, 1):
            flank(m, [(65., 20.), (71., 15.1), (87.26, 15.1), (97.31, 23.66),
                      (86., 32.76), (68.71, 30.17)], 16.61*s, "iron", 4., .31, .66)
            flank(m, [(70.1, 31.), (79.4, 14.1), (86.61, 14.1),
                      (96.01, 26.41), (87., 33.61)], 17.01*s, "ink", .73, .17, .28, (0, 1, 4))
            m.tube((85., 23.6, 16.86*s), (85., 23.6, 17.67*s), 6.77, "dark", 4.71, 12, .31)
            m.tube((85., 23.6, 16.86*s), (85., 23.6, 17.46*s), 5.28, "seal", steps=12)
            m.tube((85., 23.6, 17.31*s), (85., 23.6, 17.9*s), 4.26, "iron", steps=8, bevel=.21)
            for i in (-1., 0., 1.):
                m.beam((82.67, 23.6+i*1.44, 17.91*s), (87.33, 23.6+i*1.44, 17.91*s),
                       .26, .62, "seal", .11)
            for i in range(6):
                a = tau*i/6
                screw(m, (85.+5.61*cos(a), 23.6+5.61*sin(a), 17.68*s), mult(Z, s), .25)
            plate(m, [(67., 32.01, 14.1*s), (74.61, 38.91, 7.67*s),
                      (93.5, 38.91, 7.67*s), (99.11, 30.51, 15.51*s)],
                  Y, "red", 2.3, .23, .36, (0, 1, 2))
            for dx in range(4):
                x = 77.+dx*3.
                m.beam((x, 37.78, 9.51*s), (x+1., 33.46, 13.62*s),
                       1.38, 1.41, "iron", .21)
            m.beam((69.8, 31.51, 15.06*s), (79.41, 31.81, 15.06*s), .68, .48, "tail", .14)
        chine(m, [(69., 32., 36., 6.), (75., 34., 39.67, 8.), (98., 34., 39.67, 8.),
                  (104., 35., 38., 4.21)], "iron")
        # Survey visor over the thrust gap. Narrow glass under a cantilever.
        chine(m, [(83., 36., 39., 6.), (88., 36., 41., 7.4),
                  (100., 36., 41., 6.), (104.26, 36., 39.26, 4.61)], "seal")
        roof(m, [(81., -4.1), (86., -7.7), (98.31, -7.), (104., -4.3),
                 (104., 4.3), (98.31, 7.), (86., 7.7), (81., 4.1)],
             41.61, "ink", 2.21, .24, .51, (1, 2, 5, 6))
        for x in (85.81, 87.41, 89.01, 90.61):
            m.beam((x, 41.73, -3.26), (x, 41.73, 3.26), .88, .36, "seal", .13)
        m.beam((104.31, 38.41, -4.31), (104.31, 38.41, 4.31), .38, .79, "tail", .12)
    cutter(m)
    conveyor(m)


def conveyor(m):
    with m.part("covered spoil return"):
        chine(m, [(9.21, 22., 27., 7.), (17., 26., 37., 10.91), (65., 26., 37., 10.91),
                  (77.46, 27., 36., 8.11)], "dark")
        for s in (-1, 1):
            # Interlocking conveyor doors meet along a narrow recessed rib.
            for j, x in enumerate((16., 34.41, 52.82)):
                roof(m, [(x, .62*s), (x+15.41, .62*s), (x+18.73, 4.41*s),
                         (x+17.21, 8.31*s), (x+4.01, 8.31*s), (x, 5.67*s)],
                     38.46, "ink" if j != 1 else "iron", 3.11, .26, .24, (1, 4))
                plate(m, [(x+3., 38.41, 8.1*s), (x+17.11, 38.41, 8.1*s),
                          (x+20.41, 30.06, 14.67*s), (x+2.51, 30.06, 14.67*s)],
                      Y, "ink" if j != 1 else "red", 3.31, .19, .23, (0, 2))
                for k in range(3):
                    u = x+5.41+k*2.01
                    m.beam((u, 32.01, 13.33*s), (u+2., 36.11, 10.16*s),
                           1.21, .57, "seal", .18)
                m.beam((x+2.4, 29.91, 14.1*s), (x+19.61, 29.91, 14.1*s),
                       1.86, 2.11, "iron", .38)
            plate(m, [(9., 27.51, 9.7*s), (16.31, 37.81, 7.96*s),
                      (18.26, 31.26, 13.81*s), (14.2, 29.01, 13.21*s)],
                  Y, "red", 2.41, .26)
            m.beam((12.1, 29.91, s*11.51), (13.51, 18.61, s*11.51),
                   4.16, 5.11, "iron", 1.1, .27)
            flank(m, [(10.21, 18.41), (15., 16.11), (35., 16.11), (38.1, 27.61),
                      (30., 30.21), (11., 30.21)], 14.56*s, "ink", 3.26, .28, .53)
            flank(m, [(12.01, 21.46), (15.61, 18.11), (32.26, 18.11), (35.21, 28.2),
                      (12.01, 28.2)], 14.83*s, "seal", .51, .13)
            for k in range(6):
                x = 14.+k*3.17
                m.beam((x, 27.61, 14.81*s), (x+1.68, 18.81, 14.81*s),
                       1.21, 1.54, "iron", .31, .22)
            m.beam((15.31, 28.94, 14.61*s), (32.61, 28.94, 14.61*s),
                   .71, .97, "team", .23)
            # Jacketed return line tucked behind angular keeper plates.
            flank(m, [(34., 16.), (64.71, 16.), (72.71, 29.41), (36.71, 29.41)],
                  13.21*s, "seal", 3.21, .17)
            for y in (19., 22.41, 25.71):
                pipe(m, [(36., y, 11.9*s), (41., y, 13.71*s), (63., y, 13.71*s),
                         (68.6, y, 12.36*s)], 1.38, "iron", 10)
            for x in (38., 59.71):
                flank(m, [(x-3., 29.26), (x+3.51, 29.26), (x+9.81, 14.21), (x+3.61, 14.21)],
                      15.73*s, "iron", 3.14, .23, .41, (0, 2))
                m.beam((x+.31, 26.26, 15.84*s), (x+4.41, 16.17, 15.84*s), 1.2, .74, "dark", .24)
            flank(m, [(42.61, 28.71), (58.74, 28.71), (64.31, 15.71), (48.51, 15.71)],
                  15.84*s, "ink", 1.63, .21, .34, (0, 2))
            side_sign(m, "28", 53.1, 23.76, s*15.88, 7.61, 4.81)
            m.beam((49., 18.46, 16.11*s), (61.61, 18.46, 16.11*s), .91, 1.47, "seal", .18)
            m.beam((51., 18.31, 16.61*s), (59.61, 18.31, 16.61*s), .21, .36, "tail", .08)
            m.beam((9.21, 21., s*7.67), (9.21, 28., s*7.67), 3.48, 3.11, "dark", .81)
            m.beam((7.46, 21.31, s*7.67), (7.46, 26.71, s*7.67), .69, .91, "tail", .17)
        for x in (19., 55.82):
            roof(m, [(x, -2.), (x+2., -3.46), (x+9.61, -3.46), (x+11.31, -2.),
                     (x+11.31, 2.), (x+9.61, 3.46), (x+2., 3.46), (x, 2.)],
                 38.71, "dark", 2.31, .21)
            for k in range(4):
                m.beam((x+2.+2.41*k, 38.94, -2.51), (x+2.+2.41*k, 38.94, 2.51),
                       1.28, .91, "iron", .23, .18)


        roof(m, [(34., -2.), (37.81, -6.41), (47.61, -6.41), (52.61, -1.81),
                 (52.61, 1.81), (47.61, 6.41), (37.81, 6.41), (34., 2.)],
             39.72, "red", 3.31, .41, .36, (1, 2, 5, 6))
        for s in (-1, 1):
            m.beam((38., 39.89, s*3.61), (47., 39.89, s*3.61), .71, .48, "dark", .19)
        m.beam((36., 39.84, 0.), (50.81, 39.84, 0.), 1.91, .48, "ink", .19)


def wagon(m):
    with m.part("ore cradle"):
        shell(m, "dark", [(4, 10, 12, 6.81), (11., 8, 14., 11.66), (37., 8., 14.8, 12.13),
                          (43., 8., 15.3, 9.86), (77., 8., 15.3, 9.86), (83., 8., 14.8, 12.13),
                          (109., 8., 14., 11.66), (116., 10., 12., 6.81)], 20, .56)
        for x, s in ((0, -1), (120, 1)):
            port(m, x, s)
        # Every inner wear plate ends below the live cargo base (y = 16).
        m.box(11, 109, 12.89, 15.42, -12., 12., "dark", .74)
        for x1, x2 in ((14., 27.), (27.14, 41.), (57.99, 62.01), (79., 92.86), (93., 106.)):
            for z in (-10.99, .09):
                m.box(x1, x2, 15.32, 15.96, z, z+10.88, "iron", .31, .19)
                for xpos in (x1+1, x2-1):
                    for u in (z+1, z+9.81):
                        m.tube((xpos, 15.9, u), (xpos, 16., u), .36, "rim", steps=6)
        for x in (41.16, 62.19):
            for z in (-10.88, .23):
                m.box(x, x+16.65, 15., 15.79, z, z+10.65, "ink", .31, .26)
                m.box(x+1, x+15.65, 15.71, 15.91, z+1., z+9.65, "dark", .08)
                for u in (x+4, x+7.7, x+11.41):
                    m.beam((u, 15.86, z+1.61), (u, 15.86, z+9.1), 1.41, .28, "iron", .11)
        for x in (42., 63.):
            shell(m, "iron", [(x, 7.01, 11, 7), (x+3, 6.36, 12.97, 10.36),
                              (x+12, 6.36, 12.97, 10.36), (x+15, 7.01, 11, 7)], 12)
    with m.part("hopper and liners", ao=.93):
        for s in (-1, 1):
            # Eight wear plates slope into the discharge gates. The cargo
            # volume above y=16 remains clear for the live fill mesh.
            m.beam((11., 21.81, s*12.21), (109., 21.81, s*12.21),
                   2.31, 14.78, "dark", .46, .23)
            for j, x in enumerate((14.11, 29.41, 44.71, 60.01, 75.31, 90.61)):
                flank(m, [(x, 16.), (x+15.11, 16.), (x+15.11, 28.22), (x, 28.22)],
                      11.41*s, "iron" if j in (0, 5) else "dark", .27, .11, .19)
                for u in (x+1., x+14.11):
                    screw(m, (u, 27.01, 11.14*s), mult(Z, -s), .24)
        for a, d in ((0., 1), (120., -1)):
            chine(m, [(a+u*d, y, h, w) for u, y, h, w in (
                [(4.61, 11., 17., 6.54), (9.41, 12., 29.11, 11.16),
                 (13.94, 12., 29.11, 11.01)][::d])], "iron")
            plate(m, [(a+d*13.96, 16., z) for z in (-10.86, 10.86)] +
                  [(a+d*13.96, 28., z) for z in (10.86, -10.86)],
                  mult(X, d), "iron", .58, .21, .28)
            for s in (-1, 1):
                m.beam((a+d*4.21, 11., 8.21*s), (a+d*10.21, 26.51, 10.81*s),
                       4.1, 4.83, "ink", 1., .49)
                m.beam((a+d*3.81, 13.01, 9.46*s), (a+d*9.73, 26.51, 11.91*s),
                       1.63, 1.86, "iron", .31, .19)
                m.beam((a+d*7.71, 23.16, 7.03*s), (a+d*9.36, 28.11, 8.*s),
                       3.41, 2.94, "dark", .61)
                m.beam((a+d*5.91, 23.41, 7.03*s), (a+d*7.36, 27.11, 8.*s),
                       .68, .81, "tail", .19)
                m.beam((a+d*5.31, 14.21, s*4.41), (a+d*8.71, 26.3, s*4.41),
                       1.01, 1.41, "dark", .29)
            for j in range(5):
                x = a+d*(4.36+j*.86)
                m.beam((x, 14.71+j*2.81, -4.81), (x, 14.71+j*2.81, 4.81),
                       1.16, .71, "iron", .21)
            roof(m, [(a+d*u, z) for u, z in ((7.31, -8.11), (10.47, -13.67),
                     (13.96, -13.67), (13.96, 13.67), (10.47, 13.67), (7.31, 8.11))],
                 30.81, "ink", 3.36, .27, .23, (1, 4))
            m.beam((a+d*10.67, 30.99, -6.91), (a+d*10.67, 30.99, 6.91),
                   3., .41, "dark", .18)
            for j in range(5):
                m.beam((a+d*9.62, 31.21, -5.91+j*2.51),
                       (a+d*11.73, 31.21, -4.81+j*2.51), 1.21, .26, "iron", .09)
            for s in (-1, 1):
                shoulder(m, a, d, s)
    for s in (-1, 1):
        with m.part("sliding gates"):
            # Independent outer guard for the central gate cross-shaft.
            flank(m, [(53., 29.91), (67., 29.91), (68.41, 15.21),
                      (62.61, 10.63), (57.39, 10.63), (51.59, 15.21)],
                  15.74*s, "iron", 3.31, .31, .26)
            flank(m, [(52.61, 27.51), (67.39, 27.51), (65.76, 18.41), (54.24, 18.41)],
                  16.21*s, "ink", .69, .16, .19, (0, 1))
            side_sign(m, "51", 60., 22.74, s*16.26, 8.46, 5.41)
            m.tube((60., 14.04, 14.1*s), (60., 14.04, 16.61*s), 4.19,
                   "dark", 2.57, 12, .29)
            m.tube((60., 14.04, 15.17*s), (60., 14.04, 16.71*s), 2.74,
                   "iron", steps=8, bevel=.26)
            screw(m, (60., 14.04, 16.74*s), mult(Z, s), .79)
            for d in (-1., 1.):
                piston(m, (60.+d*12.77, 8.11, 12.91*s), (60.+d*2.41, 14.11, 13.73*s),
                       1.11, "dark")
                flank(m, [(60.+d*x, y) for x, y in (
                    (3.61, 8.91), (7.31, 6.16), (16.21, 6.16), (18.61, 11.46), (8.86, 11.46))],
                      12.76*s, "ink", 1.71, .18, .24)
            roof(m, [(50., 11.03*s), (70., 11.03*s), (68., 15.47*s), (52., 15.47*s)],
                 29.61, "iron", 2.61, .16)
            m.beam((54.11, 29.77, s*13.51), (65.89, 29.77, s*13.51),
                   2., .66, "dark", .19)
            m.beam((56.46, 29.91, s*14.54), (63.54, 29.91, s*14.54),
                   .41, .38, "tail", .09)


def shoulder(m, a, d, s):
    """Forged saddles over each truck, cheek plates and ram access."""
    def panel(points, z, *args, **kw):
        flank(m, [(a+d*x, y) for x, y in points], z*s, *args, **kw)
    def lip(points, y, *args, **kw):
        roof(m, [(a+d*x, s*z) for x, z in points], y, *args, **kw)
    def p(x, y, z):
        return a+d*x, y, s*z
    panel([(9.71, 17.46), (14.46, 9.71), (36., 9.71), (44.71, 16.61),
           (38.61, 25.14), (13.41, 25.14)], 15.17, "dark", 4.11, .21, .61)
    panel([(12.21, 15.61), (16.17, 10.91), (35.61, 10.91), (40.61, 15.61)],
          15.83, "iron", 1., .21, .28, (0, 2))
    m.beam(p(16.91, 13.21, 15.84), p(34.81, 13.21, 15.84), .51, .48, "seal", .09)
    panel([(9.71, 23.21), (14.01, 16.31), (40.11, 16.31), (53.41, 19.21),
           (51.71, 28.56), (12.21, 28.56)], 15.54, "iron", 2.61, .21, .41)
    panel([(11.81, 23.11), (16.11, 17.21), (31.46, 17.21), (37.61, 26.81),
           (13.21, 26.81)], 16.07, "ink", 1.31, .18, .31, (0, 2))
    panel([(14.81, 22.66), (17.61, 19.81), (29.26, 19.81), (32.91, 25.14),
           (15.71, 25.14)], 16.29, "dark", .41, .11, .17)
    m.beam(p(18.11, 23.74, 16.53), p(29.71, 23.74, 16.53),
           .81, 1.08, "seal", .17)
    m.beam(p(19., 23.69, 17.), p(27.51, 23.69, 17.), .14, .36, "tail", .06)
    for i in range(3):
        m.beam(p(18.21+3.61*i, 21.54, 16.41), p(20.91+3.61*i, 21.54, 16.41),
               .44, .61, "iron", .11)
    panel([(32.71, 16.91), (39.01, 16.91), (47.71, 20.31), (49.71, 26.76),
           (39.36, 26.76)], 15.89, "seal", .61, .18, .24)
    piston(m, p(45.11, 26.91, 16.41), p(36.11, 15.51, 16.41), 1.08, "iron")
    panel([(30.46, 15.36), (34.21, 15.36), (42.67, 28.61), (38.91, 28.61)],
          17.31, "red", 2.51, .16, .27, (1, 3))
    panel([(40.31, 15.56), (54.11, 18.11), (55.74, 28.41), (50.01, 28.41)],
          16.41, "ink", 1.13, .18, .34, (0, 2))
    for i in range(3):
        u = 46.81+1.84*i
        m.beam(p(u, 19.16, 16.54), p(u+2.04, 23.16, 16.54), .91, .43, "seal", .19)
    lip([(11.11, 11.01), (28.16, 11.01), (33.71, 16.26), (18.74, 17.71),
         (10.11, 14.46)], 30.41, "red", 3.71, .26, .33, (1, 3))
    lip([(28.91, 11.26), (47.16, 11.26), (51.21, 16.41),
         (35.41, 17.36)], 29.87, "ink", 2.61, .19, .24, (0, 2))
    m.beam(p(16., 30.66, 13.91), p(25.01, 30.66, 13.91), 2.41, .79, "dark", .27)
    m.beam(p(16.21, 30.94, 13.71), p(23.41, 30.94, 13.71), .87, .44, "team", .19)
    for i in range(4):
        u = 34.61+2.71*i
        m.beam(p(u, 29.91, 11.91), p(u+2.21, 29.91, 15.51),
               1.21, .58, "dark", .21)
    lip([(47.71, 11.01), (51.41, 11.01), (54.31, 15.81), (51.71, 15.81)],
        29.21, "dark", 2.31, .16)


def deck(m):
    """A 6 m load bay. Mounting pads sit exactly on the 1.6 m datum.
    The broad version substitutes lateral splices for exposed side rails.
    """
    with m.part("carrier spine"):
        chine(m, [(2.11, 8., 14.51, 12.11), (5.11, 7., 15.1, 14.71),
                  (54.89, 7., 15.1, 14.71), (57.89, 8., 14.51, 12.11)], "dark", .23)
        roof(m, [(2.11, -10.81), (57.89, -10.81), (57.89, 10.81), (2.11, 10.81)],
             15.41, "seal", 2.16, .16)
        for d in (-1, 1):
            def top(points, *args, **kw):
                roof(m, [(30.+d*x, z) for x, z in points], *args, **kw)
            top([(1.41, -9.81), (13.71, -9.81), (21.41, -3.21),
                 (21.41, 3.21), (13.71, 9.81), (1.41, 9.81)],
                15.97, "ink", .83, .24, .46)
            for s in (-1, 1):
                top([(14.47, 9.81*s), (21.77, 3.71*s), (27.51, 3.71*s),
                     (27.51, 9.81*s)], 15.91, "iron", 1.46, .21, .31)
                # Flush slotted grip plates.
                for i in range(3):
                    x = 30.+d*(5.01+2.91*i)
                    m.beam((x, 15.79, 3.61*s), (x+1.71*d, 15.79, 7.11*s),
                           1.04, .42, "dark", .13)
            top([(22.11, -3.11), (27.51, -3.11), (27.51, 3.11), (22.11, 3.11)],
                15.81, "red", .69, .16, .17, (0, 2))
        m.beam((30., 15.54, -9.61), (30., 15.54, 9.61), 1.81, .87, "iron", .27)
        for s in (-1, 1):
            z = 12.51*s
            m.beam((3.26, 14.11, z), (56.74, 14.11, z), 5.41, 2.73, "iron", .58)
            m.beam((5.81, 15.54, z), (54.19, 15.54, z), 3.47, .36, "seal", .14)
            m.beam((6.31, 15.58, 12.91*s), (53.69, 15.58, 12.91*s), .68, .67, "dark", .16)
            for x in (9., 21., 39., 51.):
                roof(m, [(x-2.73, 10.11*s), (x+1.61, 10.11*s), (x+2.73, 13.91*s),
                         (x+1.61, 15.31*s), (x-2.73, 15.31*s)],
                     15.84, "ink", 1.11, .16, .27)
                m.tube((x, 15.71, z), (x, 15.99, z), 1.29, "dark", .51, steps=8)
                m.tube((x, 15.71, z), (x, 15.99, z), .51, "iron", steps=6)
    for s in (-1, 1):
        with m.part("outer side frame", PORT if s < 0 else STARBOARD):
            flank(m, [(2.11, 12.41), (5.71, 8.81), (54.29, 8.81), (57.89, 12.41),
                      (54.29, 15.41), (5.71, 15.41)], s*15.91, "iron", 2.71, .28, .31)
            for d in (-1., 1.):
                def side(points, *args, **kw):
                    flank(m, [(30.+d*x, y) for x, y in points], *args, **kw)
                side([(1., 14.91), (5.23, 6.26), (20.61, 6.26), (26.31, 13.61),
                      (24.71, 14.91)], s*16.43, "dark", 2.11, .26, .21)
                side([(4.36, 13.71), (6.71, 7.56), (19.51, 7.56),
                      (24.01, 13.71)], s*16.54, "ink", .41, .17, .27)
                side([(6.71, 12.81), (8.41, 9.01), (18.41, 9.01), (21.31, 12.81)],
                     s*16.74, "seal", .31, .11, .17)
                # Keep the tension rods below the face of the end gussets.
                x = 30.+14.*d
                m.beam((x-5., 10.61, 16.87*s), (x+5., 10.61, 16.87*s),
                       .84, 1.19, "iron", .16)
                for u in (x-2.11, x+2.11):
                    m.beam((u, 9.06, 17.14*s), (u+1.04*d, 12.81, 17.14*s),
                           1.26, .91, "dark", .26)
                side([(17.11, 6.41), (20.91, 6.41), (27.13, 13.84), (23.71, 14.61)],
                     17.71*s, "iron", 1.61, .21, .21, (0, 2))
                m.beam((x-7., 14.11, s*16.47), (x+7., 14.11, s*16.47),
                       .49, .47, "iron", .09)
            flank(m, [(24., 14.91), (27., 7.23), (33., 7.23), (36., 14.91)],
                  17.46*s, "red", 2.71, .21, .31, (1, 2))
            m.beam((26., 13.11, 17.5*s), (34., 13.11, 17.5*s), .71, 1.53, "seal", .17)
            m.beam((27., 13.11, 17.87*s), (33., 13.11, 17.87*s), .17, .47, "tail", .07)
            roof(m, [(23.81, 10.31*s), (36.19, 10.31*s), (34.31, 17.61*s), (25.69, 17.61*s)],
                 15.89, "iron", 1.11, .18, .31)
            m.beam((26., 15.79, 15.46*s), (34., 15.79, 15.46*s), 1.73, .41, "team", .11)
        with m.part("headstock", REAR if s < 0 else FRONT):
            x = 30.+30.*s
            port(m, x, s, 10.5)
            for d in (-1., 1.):
                m.beam((x-1.61*s, 11.26, 7.31*d), (x-6.61*s, 11.26, 13.71*d),
                       3.61, 6.11, "ink", .91, .28)
                m.beam((x-1.31*s, 10.41, 8.31*d), (x-3.11*s, 10.41, 10.61*d),
                       .81, .68, "tail", .17)
        with m.part("end joiner", INNER_REAR if s < 0 else INNER_FRONT):
            x = 30.+30.*s
            m.box(min(x, x-5.1*s), max(x, x-5.1*s), 7.46, 15.46, -15.63, 15.63, "iron", .46)
            m.beam((x-1.67*s, 15.61, -11.), (x-1.67*s, 15.61, 11.), 2.21, .76, "dark", .21)
    with m.part("interlane spine", BRIDGE):
        m.box(2.11, 57.89, 7.17, 15.33, 14.31, 25.69, "dark", .57)
        for x in (4., 30.41):
            roof(m, [(x, 15.36), (x+25.41, 15.36), (x+21.61, 24.64), (x+3.81, 24.64)],
                 15.81, "iron", 1.71, .17, .31, (1, 3))
            m.beam((x+5., 15.74, 20.), (x+20.41, 15.74, 20.), 2.11, .51, "dark", .11)


def plate(m, pts, facing, coat, depth=.58, bevel=.11, corners=.0, lock=()):
    """Mill a convex face from its own relief plane. Keep a dark return under
    the narrow exposed edge. The lock locations refer to the original corners.
    """
    p = list(pts)
    n = unit(cross(sub(p[1], p[0]), sub(p[-1], p[0])))
    if dot(n, facing) < 0:
        n = mult(n, -1)
        p.reverse()
    centre = tuple(sum(q[i] for q in p)/len(p) for i in range(3))
    if corners:
        p = [add(q, mult(unit(sub(p[(i+d) % len(p)], q)), corners))
             for i, q in enumerate(p) for d in (-1, 1)]
    def inset(i):
        # Inward edge-normal bisector. Clip very acute vertices.
        a = unit(cross(n, sub(p[i], p[i-1])))
        b = unit(cross(n, sub(p[(i+1) % len(p)], p[i])))
        return mult(add(a, b), bevel/max(1+dot(a, b), .56))
    inner = [add(q, inset(i)) for i, q in enumerate(p)]
    low = [sub(q, mult(n, depth)) for q in p]
    lip = [sub(q, mult(n, bevel)) for q in p]
    with m.part("milled return", ao=.73*m.ao):
        m.cap(low, "dark", True)
        m.band(low, lip, "dark")
    m.band(lip, inner, "iron" if coat == "seal" else coat)
    m.cap(inner, coat)
    for i in lock:
        pos = add(pts[i], mult(unit(sub(centre, pts[i])), 1.31))
        screw(m, pos, n)


def screw(m, p, n, r=.265):
    a = add(p, mult(n, -.13))
    b = add(p, mult(n, .08))
    m.tube(a, b, r*1.41, "seal", steps=8)
    m.tube(add(b, mult(n, -.06)), add(b, mult(n, .06)), r, "rim", steps=6)


def chine(m, stations, coat, q=.26):
    """Convex load-bearing core. Each station specifies bottom, ridge and half-width."""
    def frame(x, low, h, w):
        dy = q*(h-low)
        return [(x, low, -w*.71), (x, low+dy, -w), (x, h-dy, -w),
                (x, h, -w*.69), (x, h, w*.69), (x, h-dy, w),
                (x, low+dy, w), (x, low, w*.71)]
    m.loft([frame(*s) for s in stations], coat, smooth=False)


def roof(m, points, y, coat, *args, **kw):
    plate(m, [(x, y, z) for x, z in points], Y, coat, *args, **kw)


def flank(m, points, z, coat, *args, **kw):
    plate(m, [(x, y, z) for x, y in points], mult(Z, z), coat, *args, **kw)


def side_sign(m, name, x, y, z, w, h):
    s = 1 if z > 0 else -1
    def p(u, v):
        return (x+s*w*u*.5, y+h*v*.5, z)
    m.quad(p(-1, 1), p(1, 1), p(1, -1), p(-1, -1), name, True)


def wheel_guard(m, centre, s):
    """Closed upper half of the stationary cast guard. The tyre and
    index marks must be exposed below the bearing, including on low decks.
    """
    arcs = []
    for radius, depth in ((4.46, -1.71), (4.46, -.17), (4.21, .13),
                          (3.74, .13), (3.52, .36), (3.08, .36), (3.08, -1.71)):
        arcs.append([add(centre, (radius*cos(t), radius*sin(t), s*depth))
                     for t in (pi*(i-1)/12 for i in range(15))])
    for a, b, mat in zip(arcs, arcs[1:]+arcs[:1],
                         ("seal", "iron", "ink", "iron", "dark", "seal", "dark")):
        m.band(a, b, mat, loop=False, reverse=s < 0)
    for i in (0, -1):
        # The stepped section has a concave corner. Cap on either side of
        # the step separately rather than fanning through the air.
        rim = [arc[i] for arc in arcs]
        reverse = (s < 0) == (i == 0)
        m.cap(rim[:4]+rim[-1:], "dark", reverse)
        m.cap(rim[3:], "dark", reverse)


def brake(m, x, s, y):
    """Hydraulic reaction arm and axle access through the outer cheek.
    The primary wheel and its mounting surface are separately registered.
    """
    face = mult(Z, s)
    flank(m, [(x-13.4, y+6.1), (x-10.57, y+2.81), (x-8., y+1.16),
              (x+8., y+1.16), (x+12.7, y+3.14), (x+13.68, y+6.31)],
          s*13.61, "dark", 2.08, .21)
    for dx in (-6., 6.):
        p = (x+dx, y+.27, s*14.61)
        with m.part("fixed journal", REAR if dx < 0 else FRONT):
            wheel_guard(m, p, s)
            m.tube(add(p, mult(face, -.41)), add(p, mult(face, .68)), 2.31, "iron", 1.86, 16)
            m.tube(add(p, mult(face, .44)), add(p, mult(face, .79)), 2.14, "ink", 1.71, 16)
            m.tube(add(p, mult(face, .1)), add(p, mult(face, .71)), 1.92, "seal", steps=8)
            for d in (-1, 1):
                screw(m, add(p, (d*3.96, .16, .14*s)), face, .19)
    # Forged V links and a deep side rail keep the trucks visible below the sill.
    flank(m, [(x-10.43, y+2.71), (x-6.51, y+5.06), (x+6.51, y+5.06),
              (x+10.43, y+2.71), (x+8.96, y+1.41), (x-8.96, y+1.41)], s*15.46, "dark", 2.26, .11)
    for d in (-1., 1.):
        m.beam((x+d*.71, y-1.7, s*15.12), (x+d*5.31, y+1.36, s*15.12),
               1.46, 1.46, "iron", .31, .23)
        m.beam((x+d*6.86, y+1.91, s*15.17), (x+d*10., y+3.66, s*15.17),
               1.6, 1.64, "iron", .41, .19)
        with m.part("fixed end cap", REAR if d < 0 else FRONT):
            m.tube((x+d*6., y+.27, s*15.26), (x+d*6., y+.27, s*15.91), 1.96,
                   "iron", steps=8)
            m.tube((x+d*6., y+.27, s*15.81), (x+d*6., y+.27, s*16.11), 1.06, "seal", steps=6)
            screw(m, (x+d*6., y+.27, s*16.11), face, .49)
        def jaw(u, v):
            return x+d*u, y+v
        flank(m, [jaw(.21, 6.96), jaw(.21, 2.83), jaw(3.73, .86),
                  jaw(9.19, 1.87), jaw(13.26, 5.71), jaw(13.26, 6.96)],
              s*15.76, "iron", 2.46, .21, .21)
        flank(m, [jaw(1.36, 6.11), jaw(1.36, 3.51), jaw(4.11, 2.11),
                  jaw(9.31, 3.21), jaw(11.87, 6.11)],
              s*15.94, "ink", .41, .11, .17, (1, 3))
        m.beam((x+d*3.11, y+4.51, s*16.), (x+d*9.11, y+4.51, s*16.),
               .34, .88, "dark", .12)
    m.beam((x-4., y+3.03, s*14.27), (x+4., y+3.03, s*14.27), 2.16, 2.13, "ink", .42)
    m.tube((x, y+2., s*13), (x, y+2., s*15.37), 1.72, "dark", steps=16)
    m.tube((x, y+2., s*15.29), (x, y+2., s*15.63), 1.33, "iron", steps=8)
    screw(m, (x, y+2., s*15.71), face, .47)


def glacis(m):
    """Descending spear, inset storm shields and two independent pilot wings."""
    chine(m, [(106, 9., 24., 11.41), (119., 7., 21.5, 13.61),
              (128., 5., 15.3, 10.6), (134.76, 4.2, 10.3, 7.31)], "dark")
    port(m, 135., 1, 9.)
    for s in (-1, 1):
        # Two levels on the drawbar sleeve and a bifurcated edge.
        def plane(x, z):
            return (x, 24.66-.586*(x-115.2)-z*.079, s*z)
        for mat, coords, lock in (
            ("ink", [(115.4, .11), (117.8, 3.9), (126.56, 4.63),
                     (132.63, .87), (132.67, .11)], (0, 2)),
            ("red", [(118.29, 4.24), (118., 8.64), (125.73, 7.41),
                     (129.08, 3.44), (126.56, 4.99)], (1,)),
            ("iron", [(126., 7.46), (132.43, 4.24), (132.68, 1.14), (129.71, 3.37)], ()),
        ):
            plate(m, [plane(x, z) for x, z in coords], Y, mat, .92, .13, lock=lock)
        m.beam(plane(118.4, 4.01), plane(126.21, 4.71), .12, .21, "tail")
        for d in (0., .94, 1.88):
            a = plane(120.+d, 1.28)
            b = plane(120.66+d, 3.28)
            m.beam(a, b, .51, .27, "seal", .08)
        # High knuckle taper in plan; no common vertical face with the pilot.
        corners = [(107., 24.76, 13.83), (114.12, 24.64, 14.42),
                   (123.79, 20.71, 12.46), (130.22, 16.17, 9.13)]
        for i in range(3):
            x, h, z = corners[i]
            u, k, w = corners[i+1]
            pts = [(x, h, s*z), (u-.21, k, s*w), (u-.82, k-.07, s*(w-3.96)),
                   (x-.64, h+.12, s*(z-4.46))]
            plate(m, pts, Y, ("ink", "red", "iron")[i], 1.16, .13, .14, (0,))
            bottom = [(x-1.07, h-4.56, s*(z+1.88)),
                      (u-1.31, k-4.56, s*(w+1.88))]
            plate(m, [pts[2], pts[3], (x+1., h-4.71, s*(z-6.29)),
                      (u+1., k-4.71, s*(w-6.29))], mult(Z, -s), "dark", .78, .11)
            plate(m, [pts[0], pts[1], bottom[1], bottom[0]], mult(Z, s),
                  ("frost", "iron", "ink")[i], .89, .12)
            plate(m, [*bottom, (u-3.21, 10.5, s*(w+.93)), (x-2.93, 10.5, s*(z+.93))],
                  mult(Z, s), "dark", .93, .12)
        # A narrow emitter recessed behind a brow, with vertical heat sinks.
        m.beam((125.87, 15.13, s*9.83), (129.68, 14.14, s*8.34), 6.71, 2.81, "dark", .42)
        a, b = (130.97, 14.59, s*5.91), (129.36, 14.59, s*10.61)
        m.beam(a, b, 1.72, 1.79, "seal", .39)
        m.beam(add(a, (.86, 0., 0.)), add(b, (.86, 0., 0.)), .26, .41, "sun")
        for t in (.11, .29, .47, .65, .83):
            q = mix(a, b, t)
            m.beam(add(q, (.47, -.92, 0.)), add(q, (1., -2.86, 0.)), 1.61, .49, "iron", .11)
        # Replaceable skid and cheek armor.
        plate(m, [(120., 11.3, s*14.4), (129.53, 10.34, s*11.92),
                  (134.48, 7.12, s*8.09), (122.7, 6.42, s*14.12)], mult(Z, s),
              "ink", 1.04, .14, .3)
        flank(m, [(112.31, 10.41), (118.41, 8.87), (121.97, 3.67),
                  (126.81, 5.17), (125.01, 10.77), (117.71, 14.56)], 13.41*s, "iron", 3.1, .17)
        m.beam((117.61, 13.44, s*13.44), (123.11, 5.61, s*14.33), 1.26, 2.11, "ink", .4)
        for y, mat in ((3.42, "iron"), (4.71, "dark"), (6.44, "iron")):
            m.beam((122., y, s*13.71), (134.52, y+.74, s*7.47), 1.34, 1.76, mat, .22, .12)
        m.beam((134.3, 5.29, s*7.61), (134.62, 5.29, 0.), .81, 3.43, "iron", .18)
        for i in range(3):
            m.beam((131.47+i*1.2, 7., s*(9.65-i*.71)),
                   (130.43+i*1.2, 5.71, s*(9.98-i*.71)), .42, .73, "seal")


def visor(m):
    """Raked observation band and its overhanging, split armour.

    Use the same stations for both edges of every pane, gasket and lamp.
    The two ends of the band turn back into the cab behind the service doors.
    """
    def section(y, *xz):
        return [(x, y, z) for x, z in xz]

    sill = section(25.36, (120.84, 0.), (120.72, .43), (118.61, 7.69),
                   (114.27, 12.23), (104.12, 14.13), (102.8, 10.))
    lintel = section(31.88, (115.43, 0.), (115.34, .34), (113.13, 6.86),
                     (109.16, 10.98), (98.64, 13.29), (97.67, 9.84))
    lip = section(32.59, (117.63, 0.), (117.49, .42), (115.12, 7.56),
                  (110.45, 11.98), (98.27, 14.46), (96.58, 9.71))
    brow = section(33.38, (117.19, 0.), (117.08, .41), (114.8, 7.38),
                   (110.26, 11.79), (98.22, 14.31), (96.51, 9.36))
    crown = section(37.44, (109.61, 0.), (109.57, .28), (108.28, 5.34),
                    (104.05, 8.04), (96.08, 8.35), (95.6, 6.31))
    skirt = section(22.21, (120.28, 0.), (120.21, .42), (118.12, 7.81),
                    (114.07, 12.34), (105.53, 13.65), (104.83, 9.81))

    def between(a, b, k):
        return [mix(p, q, k) for p, q in zip(a, b)]

    for s in (-1, 1):
        def side(row):
            return [(x, y, s*z) for x, y, z in row]

        def band(a, b, mat):
            m.band(side(a), side(b), mat, loop=False, reverse=s > 0)

        band([(x-2.3, 20.61, z*.72) for x, _, z in skirt], skirt, "dark")
        band(skirt, sill, "iron")
        # Gasket, smoked glass, inset optical strip, then the shadow of the brow.
        # These are adjacent surfaces, with a steel centre post at the split.
        a = sill
        for t, mat in ((.12, "seal"), (.59, "glass"), (.68, "ice"),
                       (.86, "glass"), (1., "seal")):
            b = between(sill, lintel, t)
            band(a[:2], b[:2], "iron")
            band(a[1:5], b[1:5], mat)
            band(a[4:], b[4:], "dark")
            a = b
        for i in (2, 3):
            lo, hi = side(sill)[i], side(lintel)[i]
            m.beam(lo, hi, .42, .54, "seal", .08)
        band(lintel, lip, "seal")
        band(lip, brow, "iron")
        band(brow, crown, "dark")
        band(crown, [(x-1., 36.1, z*.74) for x, _, z in crown], "dark")

        # A continuous dark return under the three removable eyebrow plates.
        # Break at the two corners so the cheek wraps round to the hatch.
        a, b = side(brow), side(crown)
        for i, coat in enumerate(("ink", "frost", "ink"), start=1):
            def panel(u, v):
                edge = mix(a[i], a[i+1], u)
                top = mix(b[i], b[i+1], u)
                return add(mix(edge, top, v), (0., .38, 0.))
            plate(m, [panel(.018, .01), panel(.982, .01), panel(.982, .98), panel(.018, .98)],
                  Y, coat, .91, .13, .22, (0, 2) if i != 2 else ())
            if i == 3:
                stripe = [add(panel(u, v), (0., .16, 0.))
                          for u, v in ((.12, .1), (.34, .1), (.56, .9), (.34, .9))]
                plate(m, stripe, Y, "team", .44, .06)


def command(m):
    """A narrow, armoured observation gallery over inclined frontal plates."""
    chine(m, [(77., 17., 28., 9.), (85., 13., 35., 12.43),
              (97., 13., 36.87, 12.72), (106., 14., 34.61, 11.62),
              (116.62, 16., 26.94, 10.11), (122., 16., 20.13, 7.71)], "dark")
    roof(m, [(83.7, -4.72), (89.83, -8.14), (103.8, -8.14), (111.42, -4.96),
             (111.42, 4.96), (103.8, 8.14), (89.83, 8.14), (83.7, 4.72)],
         37.71, "ink", 1.73, .22, .39, (0, 3, 4, 7))
    roof(m, [(87.67, -3.56), (89.71, -5.39), (101.2, -5.39), (103.3, -3.07),
             (103.3, 3.07), (101.2, 5.39), (89.71, 5.39), (87.67, 3.56)],
         38.1, "dark", .67, .14, .17)
    m.tube((96., 37.84, 0.), (96., 38.43, 0.), 4.71, "iron", steps=12, bevel=.12)
    m.tube((96., 38.17, 0.), (96., 38.66, 0.), 4.17, "red", steps=12, bevel=.19)
    m.beam((95., 38.66, -2.), (95., 38.66, 2.), .83, .56, "iron", .19)
    m.beam((97., 38.66, -2.), (97., 38.66, 2.), .59, .33, "seal", .13)
    for u in (88.96, 90.21):
        for s in (-1, 1):
            m.beam((u, 38.16, s*.39), (u+.62, 38.16, s*3.81), .63, .28, "seal", .12)
    visor(m)
    for s in (-1, 1):
        m.tube((87.02, 36.31, s*5.97), (87.02, 38.57, s*5.97), .92, "dark", steps=10, r2=.63)
        m.tube((87.02, 38.39, s*5.97), (86.66, 39.94, s*5.97), .19, "rim", steps=6)
        roof(m, [(90., s*6.17), (90., s*7.59), (103.9, s*7.59), (106.1, s*6.17)],
             37.97, "team", .51, .11)
        plate(m, [(82., 33.46, s*9.), (90., 37.91, s*8.27),
                  (103.56, 37.91, s*8.27), (107.67, 35.67, s*10.38),
                  (104.8, 32.1, s*12.03), (86.47, 31.73, s*12.01)],
              mult(Z, s), "red", 1.23, .21, .43)
        plate(m, [(120.98, 25.34, s*.11), (118.73, 25.34, s*7.59),
                  (121.48, 21.73, s*7.21), (125.41, 19.27, s*.11)], Y,
              "iron", 1.23, .16, .24, (1, 3))
        # Side hatch and deep service seam.
        flank(m, [(82.16, 27.41), (85.41, 32.41), (98.46, 32.41),
                  (104.71, 25.13), (100.61, 15.), (87.5, 15.)], s*13.51, "dark", 2.41, .31)
        flank(m, [(83.11, 27.47), (85.73, 31.89), (97.97, 31.89),
                  (102.43, 26.78), (101.01, 25.2), (84.91, 25.2)], s*13.97,
              "ink", .61, .12, .32)
        flank(m, [(85.22, 24.8), (100.74, 24.8), (97.41, 16.17),
                  (87.77, 16.17)], s*14.36, "iron", 1., .19, .51, (0, 1, 3))
        for u in (87.97, 89.64, 91.31):
            m.beam((u, 26.61, s*13.98), (u-1.37, 30.51, s*13.98), .56, .64, "seal")
        side_sign(m, "74", 95.71, 28.46, s*14.06, 3.91, 2.41)
        m.beam((90., 18.14, s*14.54), (96., 18.14, s*14.54), .61, .59, "seal", .16)
        m.beam((90., 19.69, s*14.54), (96., 19.69, s*14.54), .61, .59, "seal", .16)
        flank(m, [(98., 16.), (102.7, 24.74), (113.4, 24.68), (109., 16.2)],
              s*14.39, "red", 1.71, .17, .27)
        for j in range(3):
            m.beam((101.43+1.86*j, 17.6, s*14.47), (103.82+1.86*j, 22.91, s*14.47),
                   .36, .59, "seal")


def heat_sink(m, x, group):
    """Duct and blades set into a countersunk, eight-sided armored deck ring."""
    def p(y):
        return x, y, .5
    m.tube(p(32.71), p(35.3), 9.58, "seal", steps=24)
    m.tube(p(34.), p(37.06), 10.17, "dark", 8.24, 12, .17)
    m.tube(p(36.74), p(37.71), 10.15, "iron", 8.31, 12, .21)
    m.tube(p(36.72), p(37.3), 8.31, "iron", 7.96, 24)
    with m.part("buried compressor", group, ao=.82):
        def blade(a, r, y):
            return x+cos(a)*r, y, .5-sin(a)*r
        for j in range(12):
            a = j*tau/12
            m.quad(blade(a, 1.92, 36.29), blade(a+.38, 1.92, 35.41),
                   blade(a+.88, 7.86, 35.41), blade(a+.5, 7.86, 36.29), "iron", True)
        m.tube(p(35.03), p(36.67), 2.63, "dark", steps=16, r2=2.06)
        m.tube(p(36.21), p(36.76), 1.39, "iron", steps=8)
    if group == RIGHT_FAN:
        # Three swept guards over the forward impeller. The spine clears
        # the live hub (36.76) and lands on the rim at both ends.
        m.beam((x-9.36, 37.68, .5), (x+9.36, 37.68, .5), 1.21, 1.12, "iron", .23)
        for s in (-1, 1):
            for dx in (-5.41, -.87, 3.67):
                q = sqrt(8.79**2-(dx+2.39)**2)
                m.beam((x+dx, 37.88, .5), (x+dx+2.39, 37.63, .5+s*q),
                       .94, .91, "ink", .17)
            # Raised diverters lead the air past the command head. Leave
            # an open throat between them rather than blanking the rotor.
            def cowl(u, v):
                return x+u, 38.21+.123*u, .5+s*v
            plate(m, [cowl(-7.6, 8.16), cowl(4.1, 8.16), cowl(6.73, 10.41),
                      cowl(-3.44, 10.41)],
                  Y, "ink", 3.72, .19, .31)
            plate(m, [cowl(4.32, 8.11), cowl(9.79, 4.11), cowl(11.61, 6.64),
                      cowl(7.06, 10.41)], Y, "iron", 3.72, .19, .31)
            plate(m, [add(cowl(u, v), (0., .17, 0.))
                      for u, v in ((-4.76, 8.53), (3.65, 8.53), (4.34, 9.37), (-3.6, 9.37))],
                  Y, "team", .42, .09)
    else:
        for dx in (-6., -3., 0., 3., 6.):
            q = sqrt(8.12**2-dx**2)
            m.beam((x+dx-.71, 37.18, .5-q), (x+dx+.71, 37.18, .5+q),
                   1.19, .61, "iron", .16)
    for s in (-1, 1):
        for t in (-1, 1):
            screw(m, (x+6.41*t, 37.71, .5+s*6.41), Y, .31)


def traction(m):
    chine(m, [(5.1, 11., 22., 6.56), (12., 10., 28.1, 11.97),
              (28.67, 11., 31.44, 12.24), (39., 11., 33.89, 11.7),
              (74., 11., 33.89, 11.66), (81.47, 13., 29.61, 10.29)], "dark")
    for x, g in ((46.5, LEFT_FAN), (67.5, RIGHT_FAN)):
        heat_sink(m, x, g)
    # A small protected exhaust point at the exact smoke station.
    roof(m, [(6.1, -5.), (12.31, -8.), (28., -8.), (35., -5.), (35., 5.),
             (28., 8.), (12.31, 8.), (6.1, 5.)], 32.64, "ink", 4.81, .21, .46)
    m.tube((19., 31., 0.), (19., 36.4, 0.), 7.69, "dark", 4.1, 8, .31, r2=6.31)
    m.tube((19., 36.12, 0.), (19., 38.21, 0.), 5.87, "iron", 4.71, 8, .19)
    m.tube((19., 32.17, 0.), (19., 35., 0.), 4.68, "seal", steps=12)
    for dx in (-3., -1., 1., 3.):
        m.beam((19.+dx, 37.39, -3.67), (19.+dx, 37.39, 3.67), 1., 1., "dark", .14)
    for x in (27.4, 29.31, 31.22, 33.13):
        m.beam((x, 33., -4.17), (x, 33., 4.17), 1.1, 1.77, "seal", .31)
    for s in (-1, 1):
        # The pressure vessel is set deeply behind inclined radiator shutters.
        flank(m, [(11., 16.), (7.26, 24.), (11., 29.), (27., 31.4),
                  (32.72, 28.81), (27.41, 15.4)], s*13.39, "ink", 3.41, .26, .61, (1, 2, 5))
        flank(m, [(12.2, 18.6), (10., 24.61), (12.06, 27.61),
                  (27.09, 27.61), (23.96, 18.6)], s*13.61, "seal", .53, .19, .31)
        for u in (13., 15.11, 17.22, 19.33, 21.44, 23.55):
            m.beam((u, 19.11, s*13.84), (u+1.67, 26.8, s*13.84),
                   .93, .97, "iron", .21)
        m.beam((32., 22.87, s*11.68), (75., 22.87, s*11.68), 1.81, 14.6, "seal", .72)
        for u in (0, 1, 2):
            y = 18.31+4.06*u
            m.tube((31., y, s*12.41), (74., y, s*12.41), .92, "iron", steps=10)
            for x in (38., 56., 68.):
                m.tube((x, y, s*12.41), (x+1.19, y, s*12.41), 1.17, "dark", steps=10)
        for x in (32, 51.6, 71.2):
            m.beam((x-3.7, 15.51, s*13.6), (x+1.29, 30.61, s*13.6), 3.6, 4.6, "dark", .49)
            flank(m, [(x-5.77, 15.61), (x-1., 29.87), (x+3.21, 29.87), (x-1.3, 15.61)],
                  s*15.67, "iron", .87, .12, .26, (0, 2))
        for j in (0, 1):
            x = 31.41+j*19.6
            for i in range(6):
                q = x+2.41*i
                m.beam((q, 15.71, s*14.26), (q+4.81, 29.77, s*14.26),
                       1.59, .97, "ink", .21)
            m.beam((x+.81, 16.01, s*14.), (x+14.21, 16.01, s*14.), 2.23, 1.04, "dark", .26)
            m.beam((x+5., 29.08, s*14.), (x+18.41, 29.08, s*14.), 2.23, 1.04, "dark", .26)
            flank(m, [(x-.39, 15.2), (x+1.51, 21.21), (x+16.94, 22.61), (x+14.46, 15.2)],
                  s*15.42, "ink", .61, .14, .36, (1, 2))
            m.beam((x+2.32, 19.91, s*15.53), (x+13.31, 20.82, s*15.53), .41, 1.17, "seal", .21)
            m.beam((x+4.41, 20.09, s*15.81), (x+9.41, 20.51, s*15.81), .21, .26, "tail")
        # Plated shoulder panels bridge the air gap in alternating cants.
        pts = [(5., 23.2, 6.81, 3.11), (13.71, 30.1, 10.17, -1.61),
               (29.73, 33.14, 11.71, 3.37), (47.02, 35.61, 12.13, -2.61),
               (62.61, 35.8, 12.37, 3.17), (77.26, 34.1, 10.67, -1.41),
               (83.91, 30.56, 9.16, 1.57)]
        def row(st, dx):
            x, h, w, rake = st
            def point(k, y, z):
                return (x+dx+k*rake, y, s*z)
            # Pull the shoulder liner out of the 7.86 dm blade sweep.
            inset = 4. if 39. < x < 75. else 5.41
            return (point(0, h-.71, w-inset), point(.3, h+.67, w-2.43),
                    point(.44, h+.31, w+1.41), point(.76, h-2.71, w+3.54),
                    point(1, h-6.41, w+2.97))
        for j in range(len(pts)-1):
            a, b = row(pts[j], .14), row(pts[j+1], -.14)
            for i, mat in enumerate(("dark", ("iron", "ink", "red", "iron", "ink", "dark")[j],
                                     ("ink", "iron", "frost", "red", "iron", "ink")[j], "dark")):
                facing = Y if i <= 1 else mult(Z, s)
                plate(m, [a[i], b[i], b[i+1], a[i+1]], facing, mat, .84, .12,
                      lock=(0, 2) if i == 2 and j in (1, 2, 4) else ())
            if j in (2, 4):
                for i in (1, 2, 3):
                    m.beam(mix(a[i], a[i+1], .14), mix(a[i], a[i+1], .9), .31, .23, "tail")
            if j == 3:
                plate(m, [mix(mix(a[1], b[1], u), mix(a[2], b[2], u), v)
                          for u, v in ((.17, .16), (.88, .16), (.79, .76), (.17, .76))],
                      Y, "team", .21, .07)
        m.beam((71.1, 16., s*12.), (78.96, 26.8, s*12.), 3.73, 4.22, "iron", .48)
        piston(m, (73.68, 17.9, s*13.21), (83.44, 28.16, s*13.21), 1.17, "dark")
        m.beam((5.36, 17.27, s*5.51), (5.36, 23.1, s*5.51), 3.11, 3.14, "iron", .41)
        m.beam((3.69, 18., s*5.51), (3.69, 22.47, s*5.51), .34, .73, "tail")


def loco(m):
    with m.part("main frame"):
        chine(m, [(2.3, 9., 13., 6.61), (8., 8., 16., 12.31), (45., 8.21, 15.81, 12.31),
                  (72., 9., 16.2, 12.31), (89., 8., 17., 13.61), (116., 8., 16., 12.61)], "dark")
        port(m, 0., -1)
        for x in (30., 94.):
            with m.part("bank joint", BRIDGE):
                m.beam((x+3., 12., 12.), (x+3., 12., 28.), 5.71, 3.91, "iron", .61)
                for z in (16., 21.4):
                    m.beam((x+3., 12., z), (x+3., 12., z+2.47), 6.1, 4.36, "dark", .84, .17)
        for s in (-1, 1):
            for x in (31.5, 97.5):
                flank(m, [(x-15.91, 15.84), (x-12.61, 9.81), (x+9.61, 9.81),
                          (x+17.11, 15.84)], s*15.5, "ink", 2.61, .17, .23)
                flank(m, [(x-13.51, 14.97), (x-11.41, 10.86), (x+8.26, 10.86),
                          (x+11.96, 14.97)], s*15.69, "iron", .44, .11)
                m.beam((x-8., 11.91, s*15.76), (x+5., 11.91, s*15.76), .37, .31, "seal")
                for u in (-10., 7.1):
                    screw(m, (x+u, 13., s*15.76), (0., 0., s), .34)
            flank(m, [(44., 9.4), (50., 8.31), (76., 8.72), (82., 15.26), (41., 15.26)],
                  s*13.77, "dark", 2.61, .21)
            for y in (10.59, 12.41):
                m.beam((45.02, y, s*13.86), (77., y, s*13.86), .7, .91, "iron", .24)
    with m.part("cab"):
        command(m)
    with m.part("pilot"):
        glacis(m)
    with m.part("compressor"):
        traction(m)
        deckhouse(m)


def deckhouse(m):
    """Vertical and horizontal continuations under the segmented shoulder plates."""
    for s in (-1, 1):
        roof(m, [(29.01, s*8.76), (37.61, s*8.51), (76.61, s*8.51), (82.31, s*8.91),
                 (71., s*10.17), (36.91, s*10.17)], 35.4, "dark", 3.6, .17, .41)
        plate(m, [(39.1, 35.88, s*9.76), (72.41, 35.88, s*9.76),
                  (73.28, 31.8, s*13.06), (37.11, 31.8, s*13.06)],
              Y, "iron", .67, .21)
        for x in (46.5, 67.5):
            # Recess the impeller in a shoulder fairing.
            plate(m, [(x-9.92, 35.76, .5+s*8.26), (x+9.91, 35.76, .5+s*8.26),
                      (x+9.91, 35.86, .5+s*10.01), (x-9.91, 35.86, .5+s*10.01)],
                  Y, "dark", .84, .19)
            m.beam((x-5.96, 36.46, .5+s*9.31), (x+5.96, 36.46, .5+s*9.31),
                   1.64, 1.66, "iron", .36, .21)
            for dx in (-4., 4.):
                screw(m, (x+dx, 37.31, .5+s*9.31), Y)
        m.beam((55.13, 36.11, s*7.6), (58.41, 36.11, s*4.79), 1., 1.48, "ink", .21)
        plate(m, [(75., 34.36, s*6.61), (84.21, 36.73, s*3.61),
                  (86.1, 34.02, s*10.47), (77., 31.77, s*11.21)], Y, "ink", 1.61, .27)
        m.beam((85.21, 38.14, s*4.61), (85.21, 35.21, s*4.61), 2., 2.01, "dark", .41)
        for i in range(3):
            m.beam((79.+1.38*i, 35.01+i*.32, s*4.39),
                   (79.+1.38*i, 34.51+i*.32, s*7.39), .69, .97, "seal", .11)
        # Service tray beneath the narrow coupling neck.
        flank(m, [(71., 16.79), (78.26, 18.61), (83.83, 22.94), (87.84, 15.33),
                  (78.31, 11.48), (66.11, 11.48)], s*13.76, "iron", 2.61, .26)
        flank(m, [(12.01, 11.94), (14.66, 17.87), (27.71, 17.73), (36.46, 13.72)],
              s*13.57, "dark", 1.83, .17)
        m.beam((7.31, 26.14, s*8.43), (13.21, 31.79, s*7.21), 3.51, 2.17, "iron", .41)
        plate(m, [(8.31, 30.41, s*6.91), (13.57, 34.81, s*5.61),
                  (26.91, 35.87, s*6.1), (31.13, 33.61, s*8.91),
                  (13.1, 32.11, s*9.49)], Y, "red", 2.73, .21)
        m.beam((16.91, 33.07, s*9.61), (27.41, 34.27, s*9.47), 1.41, 1.78, "team", .33)
    # Cowl around the exhaust. A dark intake behind the chimney.
    roof(m, [(7., -3.), (12.61, -5.54), (15., -4.21), (15., 4.21),
             (12.61, 5.54), (7., 3.)], 34.18, "iron", 2.47, .26)
    for t in range(4):
        m.beam((8.+1.27*t, 34.41, -3.), (8.+1.27*t, 34.41, 3.), .72, .48, "seal", .09)


BUILD = {"RailLoco": loco, "RailWagon": wagon, "RailDeck": deck, "RailBorer": borer, "Bogie": truck}
GRID = {"RailLoco": (136, 40, 36), "RailWagon": (120, 32, 36),
        "RailDeck": (120, 16, 36), "RailBorer": (132, 42, 38)}


def export(grid, output, verify=False):
    """Validate physical inputs and published bytes as one revision."""
    package = {}
    def record(name, raw):
        entry = dict(bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest())
        package[name] = entry
        return entry
    def publish(name, raw):
        path = output/name
        if verify:
            if path.read_bytes() != raw:
                raise ValueError(f"Stale {path}")
        else:
            path.write_bytes(raw)
    output.mkdir(parents=True, exist_ok=True)
    bogie = Model()
    truck(bogie)
    wheels, _ = read(encode(*bogie.packed()))
    for key, build in BUILD.items():
        model = Model()
        build(model)
        raw = encode(*model.packed())
        v, f = read(raw)
        name = key+".rsh"
        info = record(name, raw)
        info.update(vertices=len(v), triangles=len(f))
        print(key, len(v), len(f))
        if key != "Bogie":
            data, = json.loads((grid/(key+".json")).read_text(encoding="utf8"))
            nx, ny, nz = GRID[key]
            if (tuple(data["size"]) != GRID[key] or data["mm"] != 100 or data["split"] != ny
                    or data["origin"] != [-nx/2, 0, -nz/2]
                    or data["axes"] != [[1, 0, 0], [0, 1, 0], [0, 0, 1]]):
                raise ValueError(f"{key}: grid dimensions or frame changed")
            source = (grid/(key+".bin")).read_bytes()
            if len(source) != nx*ny*nz:
                raise ValueError(f"{key}: truncated grid")
            info.update(size=list(GRID[key]), occupied=len(source)-source.count(0),
                        grid_sha256=hashlib.sha256(source).hexdigest())
            p = v["position"][v["group"] != BRIDGE]/SCALE
            if np.any(p.min(0) < [0, 2, -nz/2]) or np.any(p.max(0) > [60 if key=="RailDeck" else nx, ny, nz/2]):
                raise ValueError(f"{key}: overflow {p.min(0)}..{p.max(0)}")
            if key == "RailWagon":
                x, y, z = p.T
                if np.any((x > 14) & (x < 106) & (y > 16) & (abs(z) < 11)):
                    raise ValueError("Wagon clips the live ore volume")
            # Registered supports. Coarse and broad layouts use the actual
            # assembled volumes and are verified separately in Rust.
            from scipy.ndimage import distance_transform_edt
            from rail_review import mounted_bogie
            mounts = {"RailLoco": (31.5, 97.5), "RailWagon": (26.5, 94.5),
                      "RailBorer": (27.5, 87.5), "RailDeck": (17.5, 103.5)}
            registered = mounted_bogie(wheels, 7 if key == "RailDeck" else 8, registration=True)
            runs = [registered + [x, 0, 0] for x in mounts[key]]
            if key == "RailDeck":
                runs.append(p+[60, 0, 0])
            q = np.floor(np.vstack([p, *runs])+[0, 0, nz/2]).astype(np.int32)
            empty = np.frombuffer(source, "u1").reshape(nz, ny, nx).transpose(2, 1, 0) == 0
            distance = distance_transform_edt(np.pad(empty, 1, constant_values=True))
            near = distance[tuple((q+1).T)]
            if near.max() > 8:
                raise ValueError(f"{key}: unsupported vertex at {q[near.argmax()]}")
            info["max_support_squared"] = round(float(near.max())**2)
        publish(name, raw)
    for file in ("albedo.ktx2", "normal.ktx2", "orm.ktx2", "burned_orm.ktx2", "signal.qoi"):
        record(file, (output/file).read_bytes())
    publish("manifest.json", (json.dumps(package, sort_keys=True, indent=2)+"\n").encode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--grid", type=Path, required=True)
    parser.add_argument("--out", type=Path, default=ROOT)
    parser.add_argument("--verify", action="store_true")
    opt = parser.parse_args()
    export(opt.grid, opt.out, opt.verify)
