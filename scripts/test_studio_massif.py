import unittest

if __package__:
    from .studio_massif import convert
else:
    from studio_massif import convert


BED = 'rockbed:Some((seed:0)),'
MAP = ('(procedural_relief:false,' + BED +
       'mounds:[(min:(4,16,50),max:(79,60,116))],'
       'rock_mounds:[],blocks:[(min:(79,8,60),max:(98,16,80),material:19)])')


class Profile(unittest.TestCase):
    def test_edits_only_the_bed_and_is_idempotent(self):
        result = convert(MAP)
        self.assertEqual(result.replace(',massifs:true', ''), MAP)
        self.assertEqual(convert(result), result)
        self.assertIn('seed:4294967295,', convert(result, 2**32-1))

    def test_new_profile_needs_explicit_seed(self):
        scene = MAP.replace(BED, '')
        with self.assertRaises(ValueError):
            convert(scene)
        self.assertIn('seed:37,massifs:true', convert(scene, 37))
        with self.assertRaises(ValueError):
            convert(scene, -1)

    def test_ore_projection_is_protected(self):
        with self.assertRaisesRegex(ValueError, 'overlaps hill'):
            convert(MAP.replace('min:(79', 'min:(78'))


if __name__ == '__main__':
    unittest.main()
