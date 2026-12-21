"""Write a small contoured test lake using the existing packed range format."""
import argparse
import math
from pathlib import Path


def sample(x, z):
    u, v = (x - 384) / 68, (z - 384) / 52
    a = math.atan2(v, u)
    distance = math.hypot(u, v) - 0.88 - 0.07 * math.sin(3 * a) - 0.06 * math.cos(5 * a)
    # Continuous near-shore slope, shallow beach and a deeper off-centre pool.
    h = 78 + min(6, max(-13, round(distance * (18 + 5 * math.sin(2 * a)))))
    if distance > 0.30:
        h = 80 + round(4 * max(0, 1 - (distance - 0.30) / 0.50))
    material = 10 if distance < 0.21 else (6 if math.sin(0.026 * z + 0.014 * x) > 0.76 else 7)
    return f"{(h << 4) | material:04x}"


def recipe():
    packed = "".join(sample(x, z) for z in range(0, 768, 4) for x in range(0, 768, 4))
    # Water::seed excludes every solid cell. The bounding volume alone fits
    # the stock limit, including the dry margin around the entire contour.
    assert 148 * 13 * 120 <= 262144
    return """(
    size:(768,320,768),ground_level:80,
    battle:true,endless_battle:true,idle_enemies:true,
    gun_point:true,gun:(238,80,350),target:(410,80,385),
    airburst_on_target:false,clear_min:(32,32),clear_max:(80,80),
    procedural_relief:false,authored_surface:true,forest_regions:Some([]),
    heightfield:Some((origin:(0,0),cell:4,size:(192,192),packed:"%s")),
    units:[
        (kind:EclipseT1,at:(228,80,330),allied:true),
        (kind:BehemothT3,at:(555,80,365),allied:false),
    ],
    unit_yaws:[0,2],
    blocks:[(min:(310,65,324),max:(458,78,444),material:11)],
    power_milli:[1000],unit_resistance:180,
)
""" % packed


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.parse_args().output.write_text(recipe(), encoding="utf-8")
