"""Read-only recipe and geometry checks. No BC encoding or on-disk generation."""
import unittest

if __package__:
    from . import studio_bodies as bodies
else:
    import studio_bodies as bodies


VARIANTS = {
    "ranger": ("default", "energy", "kinetic"),
    "scout": ("default", "mast"),
    "bastion": ("default", "uplink"),
    "stack": ("default", "shield"),
}


class StudioBodyTest(unittest.TestCase):
    def test_catalog_and_pivot_identity(self):
        self.assertEqual(set(bodies.KEYS), set(VARIANTS))
        custom = {k for k,(c,_) in bodies.MODELS.items() if c["type"] in ("building","unit")}
        self.assertEqual(custom, set(VARIANTS))
        for key, variants in VARIANTS.items():
            card = bodies.MODELS[key][0]
            self.assertEqual(tuple(card["variants"]), variants)
            self.assertEqual(tuple(card["scales"]), (1,2))
            for variant in variants:
                for scale in (1,2):
                    row = bodies.identity(key, variant, scale)
                    split = {"ranger": 12, "scout": 10}.get(key, 0)
                    self.assertEqual(row["split"], split)
                    self.assertEqual(bodies.pivot_glb(row), [0,split*scale/10,0])
                    self.assertEqual(row["mm"], 100*scale)
                    self.assertEqual(row["kind"], "Tank" if key in ("ranger","scout") else "Base")
        for invalid in (("eclipse","default",1),("scout","kinetic",1),
                        ("bastion","default",True),("ranger","energy",3)):
            with self.assertRaises(ValueError):
                bodies.identity(*invalid)

    def test_grid_matches_ordered_studio_z_y_x_writes(self):
        import numpy as np
        roles = ("Armour","Core","Engine","Weapon","Sensor")
        colors = ("Plate","Gun","Optic","Rubber","Core","Steel","Energy","Ivory")
        signatures = set()
        for key, variants in VARIANTS.items():
            for variant in variants:
                with self.subTest(key=key, variant=variant):
                    source = bodies.source(key, variant)
                    target = np.zeros(source["size"][::-1], dtype="u1")
                    for p in source["parts"]:
                        x,y,z = p["min"]
                        a,b,c = p["max"]
                        target[z:c,y:b,x:a] = 16*(colors.index(p["material"])+1)+roles.index(p["role"])+1
                    grid = bodies.physics(key, variant)
                    self.assertEqual(grid.T.tobytes(), target.tobytes())
                    self.assertEqual(np.count_nonzero((grid & 15)==2), source["core_size"]**3)
                    if "fuel" in source:
                        self.assertEqual(int(grid[tuple(source["fuel"])]) & 15, 3)
                    signatures.add(bodies.grid_sha256(grid))
        self.assertEqual(len(signatures), 9)

    def test_every_intact_sculpt_is_an_authored_surface(self):
        import numpy as np
        from studio_body_art import sculpt
        import vxm2_compile as vx

        for key, variants in VARIANTS.items():
            for variant in variants:
                with self.subTest(key=key, variant=variant):
                    size = tuple(bodies.source(key, variant)["size"])
                    p,n,uv,tangent,faces,layers,flags = sculpt(key, variant, size)
                    self.assertTrue(2500 < len(faces) < 95000)
                    self.assertTrue(np.all((p >= 0) & (p <= size)))
                    self.assertTrue(np.all((uv > 0) & (uv < 1)))
                    self.assertGreater(len(np.unique(np.floor(uv*4),axis=0)), 6)
                    self.assertEqual(set(flags), {0, vx.TEAM_TINT_FLAG})
                    split = {"ranger":12,"scout":10}.get(key,0)
                    self.assertEqual(set(layers), {0,1} if split else {0})
                    self.assertTrue(np.isfinite(tangent).all())
                    np.testing.assert_allclose(np.linalg.norm(n,axis=1), 1, atol=1e-5)
                    block = vx.intact_block(p,n,uv,tangent,faces,flags,size,split)
                    iv,it,end = vx.read_intact(block,0,size,split)
                    self.assertEqual(end,len(block))
                    self.assertEqual(len(it),len(faces))
                    self.assertTrue(len(iv))
                    if key in ("ranger","scout"):
                        self.assertAlmostEqual(p[:,0].max(), size[0], places=4)
                        self.assertLess(p[:,1].min(), .05)
                        self.check_traverse(key,variant,iv[:,:3],it,split)

    def check_traverse(self, key, variant, vertices, triangles, split):
        import numpy as np
        source = bodies.source(key,variant)
        nx,_,nz = source["size"]
        centre = np.array([nx/2,nz/2])
        fixed,upper = [vertices[np.unique(triangles["v"][triangles["l"]==i])]
                       for i in (0,1)]
        self.assertLess(fixed[:,1].max(),split)
        self.assertGreater(upper[:,1].min(),split)
        # These seal rings must be concentric even on the eccentric scout.
        for part,h,ratio in ((fixed,split-.008,.859),(upper,split+.008,.854)):
            ring = part[np.abs(part[:,1]-h)<1e-5][:,[0,2]]-centre
            self.assertGreaterEqual(len(ring),32)
            r = (4.951 if key=="ranger" else .986)*ratio
            np.testing.assert_allclose(ring.max(0),r,atol=1e-5)
            np.testing.assert_allclose(ring.min(0),-r,atol=1e-5)
            self.assertTrue(np.all(np.linalg.norm(ring,axis=1) <= r+1e-5))
        # The muzzle rim must share the physical barrel's transverse centre.
        # Firing originates one cell beyond this plane along the local X axis.
        muzzle = upper[upper[:,0]==nx]
        self.assertGreaterEqual(len(muzzle),28)
        path = source["barrel"]
        middle = (np.array(path["max"])+path["min"])/2
        middle[0] = path["max"][0]
        np.testing.assert_allclose((muzzle.max(0)+muzzle.min(0))/2,middle,atol=1e-5)
        for a in np.arange(8)*np.pi/4:
            f = np.array([np.cos(a),np.sin(a)])
            right = np.array([-f[1],f[0]])
            projected = (muzzle[:,[0,2]]-centre) @ np.stack([f,right])
            origin = (nx/2+1)*f+(middle[2]-nz/2)*right
            np.testing.assert_allclose((origin-projected)@f,1.,atol=1e-5)
        if key == "ranger":
            # The three breeches have different *geometry* in the same physical
            # weapon bay, including the pair of exposed recoil cylinders.
            bay = upper[(upper[:,0]>25) & (upper[:,0]<29)]
            shoulder = bay[np.abs(bay[:,2]-nz/2)>1.75]
            self.assertGreater(len(shoulder), 0)
            highest = {"default":15.921,"kinetic":15.949,"energy":15.9805}[variant]
            self.assertAlmostEqual(shoulder[:,1].max(),highest,places=4)
            self.assertTrue(np.all(shoulder[:,1] < 16))
            self.assertTrue(np.all(np.abs(shoulder[:,2]-nz/2) < 3))

    def test_coatings_share_the_fleet_atlas_and_preserve_iff(self):
        import numpy as np
        from studio_body_surface import tile
        from aaa_fleet_surface import uv_tile

        for name in ("steel","slab","iff","rubber"):
            color,normal,orm = tile("ranger",name)
            self.assertTrue(all(a.shape==(512,512,3) and a.dtype==np.uint8 for a in (color,normal,orm)))
            self.assertGreater(color.std(), 1)
            self.assertGreater(orm[...,1].std(), 1)
            self.assertTrue((normal[...,2] > 127).all())
            self.assertGreater(uv_tile(name,[.5,.5])[1],.25)
            if name in ("iff","rubber"):
                self.assertLess(orm[...,2].max(), 20)
            elif name == "steel":
                self.assertGreater(orm[...,2].min(), 150)


if __name__ == "__main__":
    unittest.main()
