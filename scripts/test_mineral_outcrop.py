"""GPU-free contracts for the physical ore finish. Also run the composed Naga test."""

from itertools import product
import math
from pathlib import Path
import re
import unittest

DRAW = (Path(__file__).resolve().parents[1] / "crates/render/src/gas_draw.wgsl").read_text(encoding="utf-8")


def function(name):
    start = DRAW.index(f"fn {name}(")
    depth = 0
    for i in range(DRAW.index("{", start), len(DRAW)):
        depth += (DRAW[i] == "{") - (DRAW[i] == "}")
        if depth == 0:
            return re.sub(r"\s+", "", re.sub(r"//[^\n]*", "", DRAW[start:i + 1]))
    raise ValueError(name)


ORE = function("mineral_outcrop")
PBR = function("evaluate_terrain_pbr")


def vectors(line):
    return [tuple(map(float, v.split(","))) for v in re.findall(r"vec3\(([-.,0-9]+)\)", line)]


def expression(name):
    return ORE.split(f"let{name}=", 1)[1].split(";", 1)[0]


def smooth(a, b, x):
    t = min(1.0, max(0.0, (x - a) / (b - a)))
    return t * t * (3.0 - 2.0 * t)


class MineralOutcrop(unittest.TestCase):
    def test_visible_hit_only_and_no_non_ore_work(self):
        self.assertEqual(set(re.findall(r"m==(\d+)u", function("ore_material"))), {"9", "11", "14"})
        self.assertEqual(DRAW.count("mineral_outcrop("), 2)  # declaration + one use
        call = PBR.index("ifore_material(code){letore=mineral_outcrop(")
        self.assertLess(PBR.index("range_ground("), call)
        self.assertLess(call, PBR.index("albedo*=stamps.albedo_mul;", call))
        self.assertIn("code,pos,face_n,px_fp,height_val);", PBR[call:])
        self.assertIn("n_world=ore.normal;", PBR[call:])
        self.assertIn("!ore_material(neighbour)", function("biome_material"))
        self.assertIn("||ore_material(m)||", function("biome_material"))
        self.assertNotIn("ore_vein_mask(", PBR)

    def test_rim_reads_only_four_neighbours_on_resolved_tops(self):
        self.assertEqual(ORE.count("for("), 1)
        self.assertEqual(ORE.count("raw_material("), 1)
        self.assertEqual(ORE.count("noise2_grad("), 2)
        self.assertIn("ifn.y>.60&&fp<6.", ORE)
        self.assertIn("for(vark=0u;k<4u;k++)", ORE)
        self.assertIn("step_xz=vec2(-step_xz.y,step_xz.x)", ORE)
        self.assertIn("ifnatural_ground(other)&&!ore_material(other){rim+=", ORE)
        self.assertRegex(expression("exposure"), r"-rim,\.16,1\.\)$")
        self.assertNotRegex(ORE, r"texture|atomic|discard|@binding|trace_|dpdx|dpdy|loop\{|while\(")

    def test_oblique_facets_and_grazing_filter(self):
        axes = vectors(expression("planes"))
        pitch, = vectors(expression("pitch"))
        scale, = vectors(expression("slope"))
        self.assertEqual(len(axes), 3)
        self.assertIn("pos*planes", expression("phase"))
        self.assertIn("fp*vec3(", expression("pitch"))
        self.assertEqual(expression("fade"), "vec3(1.)-smoothstep(vec3(.16),vec3(.50),pitch)")
        self.assertIn("fade*", expression("facet"))
        self.assertIn("fade*", expression("cracks"))
        self.assertIn("fade.x", expression("lamina"))
        self.assertIn("slope-n*dot(slope,n)", ORE)
        # Worst-case sign combinations, projected onto all axis-aligned faces.
        for normal_axis in range(3):
            lengths = []
            for signs in product((-1, 1), repeat=3):
                slope = [sum(axis[i] * w * sign for axis, w, sign in zip(axes, scale, signs))
                         for i in range(3)]
                slope[normal_axis] = 0.0
                lengths.append(math.hypot(*slope))
            self.assertGreater(max(lengths), 0.45)
            self.assertLess(max(lengths), 1.25)
        for axis, rate in zip(axes, pitch):
            self.assertGreaterEqual(rate, math.hypot(*axis))
            # Same footprint as the terrain fragment at 1 dm per frontal pixel.
            weights = [1.0 - smooth(.16, .50, rate / c) for c in (1., .7, .5, .32, .18)]
            self.assertGreater(weights[0], .5)
            self.assertEqual(weights[-1], 0.)
            self.assertEqual(weights, sorted(weights, reverse=True))

    def test_all_three_averaged_ores_stay_distinct(self):
        # Unresolved joints, mean host grain and fold. Linear RGB before lighting.
        palettes = vectors(ORE.split("varmatrix=", 1)[1].split("letrock=", 1)[0])
        self.assertEqual(len(palettes), 6)
        self.assertIn("mix(matrix,vein,grade)", expression("rock"))
        grade = float(expression("grade").split("(", 1)[1].split("+", 1)[0])
        for i, channel in enumerate((0, 2, 1)):  # ferrite, magnetite, energy
            host, vein = palettes[2*i:2*i+2]
            rgb = [a + grade * (b - a) for a, b in zip(host, vein)]
            self.assertGreater(rgb[channel], sorted(rgb)[1] * 1.15)
            self.assertTrue(all(0.0 < c < .65 for c in (*host, *vein)))
        self.assertIn("ifcode==11u{s.crevice=", ORE)


if __name__ == "__main__":
    unittest.main()
