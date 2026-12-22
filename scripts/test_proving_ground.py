"""GPU-free checks for the distributed Полигон v2 map and world-kit owners."""
from hashlib import sha256
import json
import re
import unittest

if __package__:
    from . import aaa_world_gallery as gallery, proving_ground as pg, world_kit as kit
else:
    import aaa_world_gallery as gallery
    import proving_ground as pg
    import world_kit as kit


class ProvingGroundTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scene = pg.MAP.read_bytes()
        cls.text = cls.scene.decode("utf8")
        cls.owners = json.loads(pg.BINDINGS.read_bytes())
        cls.spec = json.loads(pg.RECIPE.read_bytes())
        field = re.search(r'origin: \(0,0\), cell: 16, size: \(625,625\),\s*packed: "([0-9a-f]+)"',
                          cls.text)
        if not field or len(field[1]) != 625 * 625 * 4:
            raise ValueError("Expected a complete packed kilometre heightfield")
        raw = bytes.fromhex(field[1])
        cls.samples = [int.from_bytes(raw[i:i+2], "big") for i in range(0, len(raw), 2)]

    def test_published_scene_and_owners(self):
        battle, solo, recipe = pg.scenes()
        self.assertEqual(sha256(self.scene).digest(), sha256(battle).digest())
        self.assertEqual(recipe, self.spec)
        self.assertIn(b"battle: false", solo)
        self.assertNotIn(b"economy:", solo)
        for scene, jobs in ((self.scene, 1), (solo, 2)):
            parts = kit.compile_kit(self.spec, scene, jobs)
            self.assertEqual(parts["owners.bin"], pg.BINDINGS.read_bytes())
            self.assertEqual(parts["mesh.bin"], (pg.HOME / "mesh.bin").read_bytes())
        blocks, ground = kit.legacy._parse_scene_blocks_and_ground(self.text)
        self.assertEqual(self.owners["blocks"], blocks)
        self.assertEqual(self.owners["ground"], ground)
        self.assertLessEqual(len(blocks), 384)
        for block, kind in zip(blocks, self.owners["kinds"], strict=True):
            self.assertEqual(bool(kind), block[6] not in (0, 11))
            for lo, hi, limit in zip(block[:3], block[3:6], (10000, 1024, 10000)):
                self.assertTrue(0 <= lo < hi <= limit)

    def heights(self, x, z, u, w):
        # Include every sample contributing to bilinear interpolation over
        # this half-open rectangle, including its outermost corners.
        return {self.samples[j*625+i] >> 4
                for j in range((z-8)//16, (w-9)//16+2)
                for i in range((x-8)//16, (u-9)//16+2)}

    def test_terrain_and_water(self):
        self.assertIn("authored_surface: true", self.text)
        self.assertIn("procedural_relief: false", self.text)
        self.assertTrue(all(0 < v >> 4 < 1024 and v & 15 in (0, 6, 7, 8, 10)
                            for v in self.samples))
        self.assertLessEqual(len(pg.WOODS), 16)
        self.assertTrue(all(1 <= d <= 100 and 0 <= x < u <= 10000 and 0 <= z < w <= 10000
                            for x,z,u,w,d in pg.WOODS))
        self.assertGreater(max(self.heights(5300,4400,5900,4700)), 460)
        for x in (5304,5480,5640,5816):
            self.assertGreater(min(self.heights(x,3890,x+1,3900)), 292)
        water, = [b for b in self.owners["blocks"] if b[6] == 11]
        x,y,z,u,v,w,_ = water
        self.assertEqual(self.heights(x,z,u,w), {y})
        self.assertLess(v, pg.GROUND)
        self.assertLessEqual((u-x)*(v-y)*(w-z), 262144)

    def test_bases_and_firing_lines(self):
        self.assertIn("battle: true", self.text)
        self.assertIn("ai: Some((", self.text)
        units = re.findall(r'kind: (\w+), allied: (true|false), at: \((\d+),(\d+),(\d+)\)', self.text)
        for side in ("true", "false"):
            kinds = [k for k,s,*_ in units if s == side]
            self.assertEqual(len(kinds), 13)
            self.assertTrue({"Commander","Base","Tank","Crawler","KilFactoryT1"} <= set(kinds))
        for _,_,x,y,z in units:
            x,y,z = int(x),int(y),int(z)
            self.assertEqual(self.heights(x-48,z-48,x+49,z+49), {y})
            self.assertFalse(any(a <= x < b and c <= z < d for a,c,b,d,_ in pg.WOODS))
        for x, target in ((5400,4026), (5560,4136), (5720,4206)):
            self.assertIn(f"spawn: ({x},290,3570), target: ({x},290,{target})", self.text)
            self.assertEqual(self.heights(x-12,3570,x+13,target), {pg.GROUND})
            hits = [(z,m) for a,b,z,u,v,w,m in self.owners["blocks"]
                    if a <= x < u and b <= 290 < v and w > 3570 and m]
            self.assertEqual(min(hits), (target-1, 3))

    def test_gallery_pair(self):
        scene, = [s for s in gallery.SCENES if s.path == pg.MAP]
        self.assertEqual(scene.looks, ("golden", "dusk"))
        self.assertEqual(gallery.LIMIT, 5_000_000)
        images = {(s.slug, look): look.encode() for s in gallery.SCENES for look in s.looks}
        page = gallery.sized_gallery(images)
        self.assertLess(len(page), gallery.LIMIT)
        for look in scene.looks:
            self.assertIn(f'{scene.title} · {look.title()}'.encode(), page)


if __name__ == "__main__":
    unittest.main()
