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
        self.assertIn("code,pos,face_n,px_fp,height_val,derivs,stamps.blast_fracture,canopy_w,host_share);", PBR[call:])
        self.assertIn("n_world=ore.normal;", PBR[call:])
        self.assertIn("!ore_material(neighbour)", function("biome_material"))
        self.assertIn("||ore_material(m)||", function("biome_material"))
        self.assertNotIn("ore_vein_mask(", PBR)

    def test_rim_reads_three_or_four_neighbours_on_resolved_tops(self):
        near, far = ORE.split("}elseifn.y>.60&&fp<6.{")
        self.assertEqual(ORE.count("for("), 2)
        self.assertEqual(near.count("raw_material("), 1)
        self.assertEqual(far.count("raw_material("), 1)
        self.assertIn("for(vark=0u;k<4u;k++)", far)
        self.assertIn("step_xz=vec2(-step_xz.y,step_xz.x)", far)
        self.assertIn("ifnatural_ground(other)&&!ore_material(other){wide+=.49;}", far)
        self.assertIn("collar=mix(collar,wide,smoothstep(.8,1.6,fp));", far)
        self.assertIn("1.-smoothstep(.25,.8,fp)", near)
        self.assertIn("varcollar=1.96*sqrt(saturate(host_share));", near)
        self.assertEqual(ORE.count("noise2_grad("), 4)
        self.assertIn("ifn.y>.60&&fp<.8", near)
        self.assertIn("for(vark=1u;k<4u;k++)", near)
        self.assertIn("vec2<i32>(i32(k&1u),i32(k>>1u))", ORE)
        self.assertIn("delta=fract(pos.xz)-.5;", ORE)
        self.assertIn("step_xz=side*axes", ORE)
        self.assertIn("other=raw_material(cell+vec3(step_xz.x,0,step_xz.y));", ORE)
        self.assertIn("ifnatural_ground(other)&&!ore_material(other){letw=select(vec2(1.)-f,f,axes!=vec2(0));cover+=w.x*w.y;", ORE)
        self.assertEqual(expression("host_weight"), "rim*crown")
        self.assertIn("1.-smoothstep(.06,.78,damage)", expression("crown"))
        for channel in ("albedo", "normal", "roughness", "f0", "ao", "crevice"):
            self.assertIn(f"mix(s.{channel},src.{channel},host_weight)", ORE)
        self.assertNotRegex(ORE, r"texture|atomic|discard|@binding|trace_|dpdx|dpdy|loop\{|while\(")

    def test_broad_cover_reuses_ground_samples_and_meets_far_curve(self):
        planar = function("sample_planar_ground")
        self.assertEqual(planar.count("planar_neighbor_material("), 4)
        self.assertIn("ifore_material(code)&&px_fp<1.6&&normal.y>.60{", planar)
        for key in ("00", "10", "01", "11"):
            self.assertIn(f"h{key}=select(0.,1.,natural_ground(m{key})&&!ore_material(m{key}))", planar)
        self.assertIn("*host_share=mix(mix(h00,h10,f.x),mix(h01,h11,f.x),f.y);", planar)
        self.assertEqual(PBR.count("&host_share"), 2)
        for share, wide in product((0., .1, .5, 1.), (0., .49, .98, 1.47, 1.96)):
            broad = 1.96 * math.sqrt(share)
            def collar(fp):
                return broad + (wide - broad) * smooth(.8, 1.6, fp)
            self.assertAlmostEqual(collar(.8-1e-7), collar(.8+1e-7))
            self.assertAlmostEqual(collar(1.6), wide)
            self.assertAlmostEqual(collar(2.), wide)

    def test_edge_filter_is_continuous_and_respects_single_cell_ore(self):
        self.assertEqual(expression("edge"), "smoothstep(.015,.37+.16*chip+.08*fold,cover)")
        # A straight shared edge always returns the underlying surface.
        # At a true cell centre even a lone ore hit keeps its full finish.
        for chip, fold in product((-.5, .5), repeat=2):
            limit = .37 + .16*chip + .08*fold
            self.assertEqual(smooth(.015, limit, 0), 0)
            self.assertEqual(smooth(.015, limit, .5), 1)
            self.assertGreater(smooth(.015, limit, .25), .45)

        # Test every ordered pair across an ore-to-ore edge. Neighbour
        # status may differ at either end of this edge or across it.
        def fraction(x, z, host):
            i, j = math.floor(x), math.floor(z)
            dx, dz = x-i-.5, z-j-.5
            f, g = abs(dx), abs(dz)
            u, v = i+(1 if dx>0 else -1), j+(1 if dz>0 else -1)
            return (f*(1-g)*host.get((u,j),0) + g*(1-f)*host.get((i,v),0)
                    + f*g*host.get((u,v),0))

        for bits in product((0,1), repeat=4):
            host = dict(zip(((0,1), (1,1), (0,-1), (1,-1)), bits))
            for z in (.001, .25, .5, .75, .999):
                for x in (.5, 1., 1.5):
                    self.assertAlmostEqual(fraction(x-1e-8,z,host), fraction(x+1e-8,z,host), places=6)
            self.assertEqual(fraction(.5,.5,host), 0)

    def test_oblique_facets_and_grazing_filter(self):
        self.assertIn("select(1.,-1.,code==11u)", expression("tilt"))
        for sign in (1,-1):
            planes = re.sub(r"([-0-9.]+)\*tilt", lambda m: str(sign * float(m[1])), expression("planes"))
            self.check_axes(vectors(planes))

    def check_axes(self, axes):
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
