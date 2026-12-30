"""Fast single-map geometry tests, no game, no baking, no asset writes."""
from pathlib import Path
import json
import unittest

if __package__:
    from . import studio_cover as cover
else:
    import studio_cover as cover


SAMPLE = ('(size:(256,256,256),ground_level:112,procedural_relief:false,'
          'forest_regions:Some([]),heightfield:Some((origin:(0,0),cell:32,size:(2,2),'
          'packed:"0780070007000700",)),units:[],blocks:[])')


def small():
    return dict(variants={'one': ['a']}, outcrops={'a': dict(cell=2, beds=[
        dict(axis='x', sections=[[90, 80, 90, 100, 0], [100, 80, 90, 100, 24],
                                 [110, 80, 90, 100, 0]])])})


class PhysicalCover(unittest.TestCase):
    def test_old_cells_and_new_footprint(self):
        output, patches, _, _ = cover.generate(SAMPLE, small(), 'one')
        field, span = cover.field_of(output)
        self.assertEqual(field['size'], [4, 4])
        self.assertEqual(field['packed'], '0780' + '0700'*15)
        self.assertEqual(field['relief'], patches)
        old = cover.field_of(SAMPLE)[1]
        self.assertEqual(SAMPLE[:old[0]]+SAMPLE[old[1]:], output[:span[0]]+output[span[1]:])
        delta = cover.terrain(patches)
        self.assertEqual(delta[100, 90], 24)
        self.assertTrue(all(90 < x < 110 and 80 < z < 100 for x, z in delta))
        with self.assertRaisesRegex(ValueError, 'overlapping'):
            cover.generate(output, small(), 'one')

    def test_non_neutral_boundary_and_ceiling(self):
        with self.assertRaisesRegex(ValueError, 'non-neutral'):
            cover.generate(SAMPLE.replace('07000700"', '07000706"'), small(), 'one')
        with self.assertRaisesRegex(ValueError, 'ceiling'):
            cover.generate(SAMPLE.replace('256,256,256', '256,136,256'), small(), 'one')
        data = small()
        data['outcrops']['a']['beds'][0]['sections'][1][-1] = 128
        with self.assertRaisesRegex(ValueError, 'rise'):
            cover.generate(SAMPLE, data, 'one')

    def test_interpolation_halo_protects_one_cell(self):
        # x=91 lies between a zero rim and the first positive node.
        for kind in ('units:[(kind:Tank,allied:true,at:(90,112,90))]',
                     'units:[(allied:false,kind:Tank,at:(90,112,90))]',
                     'blocks:[(min:(91,96,89),max:(92,112,90),material:18)]'):
            key = kind.split(':')[0]
            plan = small()
            plan['half_extents'] = {'Tank': [2, 1]}
            with self.assertRaisesRegex(ValueError, 'touches reserve'):
                cover.generate(SAMPLE.replace(key+':[]', kind), plan, 'one')

    def test_ray_thickness(self):
        self.assertIsNone(cover.intercept({(1, 0): 12}, 0, [0, 1, 0], [3, 1, 3]))
        self.assertIsNone(cover.intercept({(1, 1): 12}, 0, [3, 12, 3], [0, 12, 0]))
        self.assertEqual(cover.intercept({(1, 1): 12}, 0, [3, 11, 3], [0, 11, 0]), (1, 1))
        self.assertIsNone(cover.intercept({(1, 1): 12}, 0, [3, 11, 3], [0, 11, 0], 10))

    def test_reusable_fan_and_reserves(self):
        recipe = json.loads(Path(__file__).with_name('cover-living.json').read_bytes())
        for mode, count, volume, direct, hits in [
            ('spur', 11509, 212130, 27, 3), ('saddle', 20360, 332014, 14, 4)
        ]:
            shapes = [cover.make_patch(recipe['outcrops'][k], 64) for k in recipe['variants'][mode]]
            delta = cover.terrain(shapes)
            self.assertEqual((len(delta), sum(delta.values())), (count, volume))
            self.assertTrue(all(not (a <= x < u and b <= z < v)
                                for x, z in delta for a, b, u, v in recipe['reserves']))
            self.assertEqual(sum(cover.intercept(delta, 112, a, b) is not None
                                 for a, b in recipe['lines'].values()), hits)
            self.assertEqual(sum(cover.intercept(delta, 112, [1520, 129, z], [899, 136, 779]) is None
                                 for z in range(650, 931, 10)), direct)


if __name__ == '__main__':
    unittest.main()
