"""CPU-only regression tests for the Studio library. No baking or renderer calls."""

from contextlib import redirect_stdout
from hashlib import sha256
from io import StringIO
from itertools import product
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

if __package__:
    from . import studio_library as lib, studio_models as models, world_kit
    from . import asset_studio_cuboids as cuboids
else:
    import studio_library as lib
    import studio_models as models
    import world_kit
    import asset_studio_cuboids as cuboids


def plan(*placements, **kwargs):
    return dict(schema="studio-plan/1", placements=list(placements), **kwargs)


def placed(key, x=80, z=80, **kwargs):
    return dict(id=key, at=[x, z], **kwargs)


def touches(p, q):
    spans = [min(a, b) - max(c, d) for a, b, c, d in zip(p["max"], q["max"], p["min"], q["min"])]
    return min(spans) >= 0 and spans.count(0) <= 1


class PhysicalExport(unittest.TestCase):
    def test_new_assets_keep_glass_and_ore_separate_from_leaves_and_gravel(self):
        studio = lib._local("asset-studio")
        self.assertEqual((studio.SOLIDS["glass"], studio.SOLIDS["ore"]), (4, 8))
        self.assertEqual(studio.SURFACES["ore"], 8)
        raw = plan(placed("wall", variant="glass"), placed("pine", 160, 90),
                   placed("crag", 240, 120, variant="ore"))
        recipe, scene, report = lib.compile_plan(raw)
        ids = [block[6] for block in world_kit.blocks(scene)]
        self.assertEqual({ids[i] for i in report["owners"]["arc_g_band_q0"]}, {12})
        self.assertEqual(ids.count(4), 3)
        self.assertIn(17, ids)
        self.assertNotIn(8, ids)
        self.assertEqual(studio.compile_scene(recipe), scene)

    def test_terrain_only_and_reserved_lane(self):
        terrain = {"cell": 32, "rows": ["."*16]*16, "legend": {".": [85, "grass"]}}
        with self.assertRaisesRegex(ValueError, "empty"):
            lib.compile_plan(plan())
        _, scene, report = lib.compile_plan(plan(terrain=terrain, reserved=[[0, 170, 512, 245]]))
        self.assertEqual(report["placements"], [])
        self.assertEqual(report["owners"], {})
        self.assertIn("85,85,85", scene)
        self.assertNotIn("material:", scene)

    def test_assemble_without_a_kit_keeps_existing_outputs(self):
        with TemporaryDirectory() as folder, patch.object(lib, "ROOT", Path(folder).resolve()):
            raw = plan(terrain={"cell": 32, "rows": ["."*16]*16, "legend": {".": [85, "grass"]}})
            target, args, report = lib.assemble(raw)
            self.assertEqual(len(args), 2)
            self.assertEqual(args[0], "--scene")
            self.assertEqual((lib.ROOT / args[1]).parent, target)
            self.assertFalse(report["checked"])
            self.assertFalse((target / "kit").exists())
            with self.assertRaisesRegex(ValueError, "fresh"):
                lib.assemble(raw, target)
            self.assertEqual(lib.verify(target, require_assembly=True)["scene_sha256"], report["scene_sha256"])
            manifest = target / "assembly.json"
            saved = manifest.read_bytes()
            manifest.unlink()
            with self.assertRaisesRegex(ValueError, "assembly.json"):
                lib.verify(target)
            manifest.write_bytes(saved)
            report.pop("export")  # Older assemblies had no discriminator.
            (target / "report.json").write_text(json.dumps(report), "utf8")
            self.assertEqual(lib.verify(target, require_assembly=True)["export"], "assembly")
            manifest.write_text("{}", "utf8")
            with self.assertRaisesRegex(ValueError, "assembled models"):
                lib.verify(target)

    def test_layout_replay_never_attests_native_check_or_ignores_baked_assets(self):
        with TemporaryDirectory() as tmp, patch.object(lib, "ROOT", Path(tmp).resolve()):
            folder = lib.ROOT / "layout"
            report = lib.place(plan(placed("wall"), placed("ranger", z=195)), folder)
            self.assertTrue((folder / "kit.json").is_file())
            report.pop("export")
            report["checked"] = True
            path = folder / "report.json"
            path.write_text(json.dumps(report), "utf8")
            verified = lib.verify(folder)
            self.assertEqual(verified["export"], "layout")
            self.assertNotIn("checked", verified)
            output = StringIO()
            with redirect_stdout(output):
                lib.main(["verify", str(folder)])
            self.assertIn("native checker not run", output.getvalue())
            with self.assertRaisesRegex(ValueError, "assembly.json"):
                lib.verify(folder, require_assembly=True)
            for name in ("models", "kit"):
                directory = folder / name
                directory.mkdir()
                with self.assertRaisesRegex(ValueError, "assembly.json"):
                    lib.verify(folder)
                directory.rmdir()
            report["checked"] = 1
            path.write_text(json.dumps(report), "utf8")
            with self.assertRaisesRegex(ValueError, "malformed"):
                lib.verify(folder)

    def test_assembly_rejects_an_unselected_runtime_variant_before_readback(self):
        with TemporaryDirectory() as tmp, patch.object(lib, "ROOT", Path(tmp).resolve()):
            folder = lib.ROOT / "layout"
            report = lib.place(plan(placed("ranger")), folder)
            report.pop("export")
            (folder / "report.json").write_text(json.dumps(report), "utf8")
            (folder / "assembly.json").write_text("{}", "utf8")
            for variant in ("default", "energy"):
                (folder / "models" / "ranger" / variant / "1").mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, "unexpected assembled model"):
                lib.verify(folder)


    def test_assemble_only_the_needed_unique_hulls_and_reject_broken_cache(self):
        raw = plan(placed("ranger"), placed("ranger", 200, 80, yaw=2),
                   placed("scout", 90, 290, variant="mast"))
        _, _, report = lib.compile_plan(raw)
        self.assertEqual(lib._units(report), [("ranger", "default", 1), ("scout", "mast", 1)])
        self.assertEqual(lib._units(lib.compile_plan(lib.example_plan("fleet"))[2]), [])
        with TemporaryDirectory() as folder, patch.object(lib, "ROOT", Path(folder).resolve()):
            target = lib.ROOT / "yard"
            with self.assertRaises(FileNotFoundError):
                lib.assemble(raw, target, body_dir=lib.ROOT / "absent")
            self.assertFalse(target.exists())
            self.assertEqual(list(lib.ROOT.iterdir()), [])


class LibraryModels(unittest.TestCase):
    def test_bearing_keeps_all_role_and_finish_bytes_and_legacy_cuboids(self):
        studio = lib._local("asset-studio")
        for key, split in (("ranger",12),("scout",10)):
            variants = next(c["variants"] for c in lib.catalog() if c["id"]==key)
            for variant in variants:
                for scale,yaw in ((1,0),(2,1),(1,2),(2,3)):
                    with self.subTest(key=key,variant=variant,scale=scale,yaw=yaw):
                        raw = plan(placed(key, variant=variant, scale=scale, yaw=yaw))
                        recipe,scene,report = lib.compile_plan(raw)
                        body = recipe["assets"][0]
                        self.assertEqual(body["rotating_at"],split)
                        self.assertEqual(report["placements"][0]["rotating_at"],split)
                        volume,_ = cuboids.encode(cuboids.volume_of(body["parts"]),body["size"],{})
                        self.assertIn(f'voxels:Some("{volume.hex()}"),rotating_at:Some({split})',scene)
                        self.assertEqual(studio.compile_scene(recipe),scene)
                # Standalone recipes without a drive keep their original RON.
                del body["rotating_at"]
                legacy = studio.compile_scene(recipe)
                self.assertNotIn("rotating_at",legacy)
                self.assertIn("parts:[",legacy)
                for invalid in (0,1,split+1,body["size"][1],True):
                    body["rotating_at"] = invalid
                    with self.assertRaisesRegex(ValueError,"rotating_at"):
                        studio.compile_scene(recipe)

    def test_external_profile_yaws_keep_the_surface_attached_to_the_owner(self):
        for family in ("industry", "rail", "modules", "base"):
            for c in lib.catalog():
                if c["family"] != family or c["type"] != "object":
                    continue
                for v in c["variants"]:
                    a = lib.model(c["id"], variant=v)
                    for yaw in (1, 2, 3):
                        b = lib.model(c["id"], variant=v, yaw=yaw)
                        for p, q in zip(a["parts"], b["parts"]):
                            name = p["owner"]
                            self.assertTrue(name.startswith(("arc_", "fab_")))
                            self.assertEqual(q["owner"], name[:-1]+str((int(name[-1])+yaw)%4))
                            self.assertIn(q["owner"], world_kit._PROFILE_SOURCE)

    def test_shore_packed_profiles_are_closed_and_fit_the_turned_boxes(self):
        coast = world_kit.littoral
        prefix = (lib.ROOT / "data/asset-studio/world/mesh.bin").read_bytes()
        raw = prefix + b"".join(map(world_kit.mesh, coast.NAMES))
        decoded = world_kit.read_meshes(raw)
        self.assertEqual(list(decoded), [*world_kit.MATERIALS, *coast.NAMES])
        for name in coast.NAMES:
            with self.subTest(owner=name):
                points = [p[:3] for p in decoded[name]]
                edges = set()
                for i in range(0, len(points), 3):
                    a, b, c = points[i:i+3]
                    edges.update(((a, b), (b, c), (c, a)))
                self.assertEqual(len(edges), len(points))
                self.assertEqual(edges, {(b, a) for a, b in edges})
                turn = name[:-1] + str((int(name[-1])+1) % 4)
                for p, q in zip(points, decoded[turn], strict=True):
                    self.assertLess(max(abs(a-b) for a, b in zip((1-p[2], p[1], p[0]), q)), 1e-6)
                self.assertTrue(world_kit.allowed_owner(name, coast.OWNERS[name]))
                self.assertFalse(world_kit.allowed_owner(name, 8))
        self.assertEqual(coast.MATERIALS["shore_boards_q0"][2:], (5, 0))
        self.assertEqual(coast.MATERIALS["shore_arm_q0"][2:], (12, 0))

    def test_shore_cost_and_material_per_instance(self):
        triangles = {"windfall": {"default": 960, "snag": 1032},
                     "bank": {"default": 1488, "basalt": 2304, "shingle": 2664},
                     "breakwater": {"default": 1104, "weathered": 1104},
                     "jetty": {"default": 1616, "fender": 1856}}
        studio = lib._local("asset-studio")
        counts = {}
        for key, variants in triangles.items():
            for variant, expected in variants.items():
                initial = lib.model(key, variant)["parts"]
                for yaw in range(4):
                    cost = 0
                    for p, q in zip(initial, lib.model(key, variant, yaw=yaw)["parts"], strict=True):
                        name = q["owner"]
                        self.assertTrue(world_kit.allowed_owner(name, studio.SOLIDS[q["material"]]))
                        self.assertEqual(name, p["owner"][:-1] + str((int(p["owner"][-1])+yaw) % 4))
                        if name not in counts:
                            payload = world_kit.mesh(name)
                            counts[name] = (len(payload)-16-len(name)) // (3*world_kit.VERTEX_STRIDE)
                        cost += counts[name]
                    self.assertEqual(cost, expected, (key, variant, yaw))

    def test_crag_closed_geometry_rotation_and_legacy_prefix(self):
        crags = world_kit.crags
        prefix = (lib.ROOT / "data/asset-studio/world/mesh.bin").read_bytes()
        raw = prefix + b"".join(map(world_kit.mesh, crags.NAMES))
        decoded = world_kit.read_meshes(raw)
        self.assertEqual(list(decoded), [*world_kit.MATERIALS, *crags.NAMES])
        for name in crags.NAMES:
            with self.subTest(name=name):
                vertices = decoded[name]
                # Closed, consistently oriented faces and a substantial solid
                # fill distinguish the shell from a flat card or round pebble.
                edges, volume = set(), 0
                for i in range(0, len(vertices), 3):
                    a, b, c = (p[:3] for p in vertices[i:i+3])
                    for edge in ((a, b), (b, c), (c, a)):
                        self.assertNotIn(edge, edges)
                        edges.add(edge)
                    volume += sum(a[k] * (b[k-2]*c[k-1] - b[k-1]*c[k-2]) for k in range(3))
                self.assertEqual(edges, {(b, a) for a, b in edges})
                self.assertGreater(volume / 6, .55)
                self.assertLess(volume / 6, 1)
                turn = name[:-1] + str((int(name[-1])+1) % 4)
                for p, q in zip(vertices, decoded[turn], strict=True):
                    for a, b in zip((1-p[2], p[1], p[0]), q[:3]):
                        self.assertAlmostEqual(a, b, places=6)

    def test_crag_bearings_and_split_summits(self):
        for kind in ("bed", "blade", "cap", "chip"):
            with self.subTest(kind=kind):
                name = f"crag_{kind}_q0"
                vertices = world_kit.crags.vertices(name)
                self.assertEqual(len(vertices), 192*3)
                self.assertEqual(vertices, world_kit.crags.vertices(name))
                bearing = [0., 0.]
                ridge = {}
                for i in range(0, len(vertices), 3):
                    a, b, c = (p[:3] for p in vertices[i:i+3])
                    if a[1] == b[1] == c[1] and a[1] in (0, 1):
                        bearing[int(a[1])] += abs((b[0]-a[0])*(c[2]-a[2])
                                                  - (c[0]-a[0])*(b[2]-a[2])) / 2
                    high = {p for p in (a, b, c) if p[1] > .84}
                    for p in high:
                        ridge.setdefault(p, set()).update(high)
                self.assertGreater(bearing[0], .55)
                if kind in ("bed", "blade"):
                    # Broad central support with the outer shoulder cut away.
                    self.assertGreater(bearing[1], .20)
                    self.assertLess(bearing[1], .55)
                    continue
                self.assertEqual(bearing[1], 0)
                # Two distinct summits separated by a real saddle, even if
                # all normal maps, vertex colours and shadows are disabled.
                todo = [max(ridge, key=lambda p: p[1])]
                while todo:
                    todo.extend(ridge.pop(todo.pop(), ()))
                self.assertTrue(any(p[1] > .90 for p in ridge))

    def test_crag_crest_tapers_without_any_projecting_skirt(self):
        # Once the base is excluded, every triangle on a free crest must
        # face upward. Even a small downward-facing flap can read as a lid.
        def projected(poly):
            return sum(a[2]*b[0]-a[0]*b[2]
                       for a, b in zip(poly, poly[1:] + poly[:1])) / 2

        for name in world_kit.crags.NAMES:
            if not name.startswith(("crag_cap_", "crag_chip_")):
                continue
            vertices = world_kit.crags.vertices(name)
            foot = slopes = tip = 0.
            for i in range(0, len(vertices), 3):
                face = vertices[i:i+3]
                if all(v[1] == 0 for v in face):
                    foot -= projected(face)
                    continue
                self.assertGreater(projected(face), 0., (name, i))
                slopes += projected(face)
                # Intersect with the upper tenth. A broad table can have
                # two distinct peaks and still look flat in silhouette.
                poly = []
                for p, q in zip(face, face[1:] + face[:1]):
                    if p[1] >= .9:
                        poly.append(p)
                    if (p[1] >= .9) != (q[1] >= .9):
                        t = (.9-p[1])/(q[1]-p[1])
                        poly.append(tuple(p[k]+t*(q[k]-p[k]) for k in range(3)))
                tip += projected(poly)
            self.assertAlmostEqual(slopes, foot, places=6)
            self.assertGreater(tip, 0.)
            self.assertLess(tip, .15*foot, name)

    def test_crag_stack_joints_have_no_flared_lips(self):
        # Contact area cannot detect a knife edge just above the bearing.
        # Inspect geometric normals before smoothing, in the owner's unit box.
        for name in world_kit.crags.NAMES:
            vertices = world_kit.crags.vertices(name)
            for i in range(0, len(vertices), 3):
                a, b, c = vertices[i:i+3]
                lo, hi = min(a[1], b[1], c[1]), max(a[1], b[1], c[1])
                if lo == hi:
                    continue
                u = [b[j]-a[j] for j in range(3)]
                v = [c[j]-a[j] for j in range(3)]
                n = [u[j-2]*v[j-1] - u[j-1]*v[j-2] for j in range(3)]
                ny = n[1] / sum(q*q for q in n)**.5
                if lo == 0:
                    self.assertGreater(ny, -.30, (name, i))
                if hi == 1 and name.startswith(("crag_bed_", "crag_blade_")):
                    self.assertLess(abs(ny), .50, (name, i))

    def test_crag_monolith_bears_on_the_actual_faces_in_each_stack(self):
        # Support is the intersection of the two coplanar triangulations.
        # Overlapping physical boxes alone allow a large hollow under a cap.
        def turn(a, b, p):
            return (b[0]-a[0])*(p[1]-a[1]) - (b[1]-a[1])*(p[0]-a[0])

        def area(poly):
            return abs(sum(turn((0, 0), a, b)
                           for a, b in zip(poly, poly[1:] + poly[:1]))) / 2

        def contact(poly, triangle):
            for a, b in zip(triangle, triangle[1:] + triangle[:1]):
                clipped = []
                for c, d in zip(poly, poly[1:] + poly[:1]):
                    u, v = turn(a, b, c), turn(a, b, d)
                    if u >= 0:
                        clipped.append(c)
                    if (u >= 0) != (v >= 0):
                        clipped.append(tuple(x+(y-x)*u/(u-v) for x, y in zip(c, d)))
                poly = clipped
            return area(poly)

        def plane(part, height):
            lo, hi = part["min"], part["max"]
            vertices = world_kit.crags.vertices(part["owner"])
            self.assertLessEqual(len(vertices) // 3, 512)
            for i in range(0, len(vertices), 3):
                face = vertices[i:i+3]
                if all(p[1] == height for p in face):
                    tri = [tuple(lo[j] + p[j]*(hi[j]-lo[j]) for j in (0, 2)) for p in face]
                    if turn(*tri) < 0:
                        tri.reverse()
                    yield tri

        parts = models.source("crag", "default")["parts"]
        joints = 0
        for upper in parts:
            if upper["min"][1] == 0:
                continue
            foot = list(plane(upper, 0))
            bearings = [t for part in parts if part["max"][1] == upper["min"][1]
                        for t in plane(part, 1)]
            supported = sum(contact(a, b) for a in foot for b in bearings)
            total = sum(map(area, foot))
            self.assertGreater(supported, 0.94 * total, upper["owner"])
            self.assertLessEqual(supported, total + 1e-6)
            # Also measure the exposed ledge on the lower member. A small
            # foot can be fully supported but surrounded by a wide shelf.
            seat = sum(map(area, bearings))
            coverage = .75 if upper["owner"].startswith("crag_cap_") else 2/3
            self.assertGreater(supported, coverage * seat, upper["owner"])
            joints += 1
        self.assertEqual(joints, 6)

        # The split boulder also uses the edge of the rotated lower bed.
        # Preserve contact under its projecting, off-centre splinter.
        parts = models.source("erratic", "split")["parts"]
        chip = next(p for p in parts if p["owner"].startswith("crag_chip_")
                    and p["min"][1] > 0)
        foot = list(plane(chip, 0))
        bearings = [t for p in parts if p["max"][1] == chip["min"][1]
                    for t in plane(p, 1)]
        supported = sum(contact(a, b) for a in foot for b in bearings)
        self.assertGreater(supported, .47 * sum(map(area, foot)))

    def test_crag_owners_follow_yaw_and_bind_ferrite(self):
        for key, variant in (("crag", "ore"), ("erratic", "split")):
            original = lib.model(key, variant)["parts"]
            for yaw in range(4):
                turned = lib.model(key, variant, scale=3, yaw=yaw)["parts"]
                for p, q in zip(original, turned, strict=True):
                    if p["material"] == "ore":
                        self.assertTrue(q["owner"].startswith("fab_heap_q"))
                        self.assertTrue(world_kit.allowed_owner(q["owner"], 17))
                        self.assertEqual(world_kit._OPTIONAL[q["owner"]], (.92, 0., 7, 0))
                    else:
                        self.assertIn(q["owner"], world_kit.crags.NAMES)
                    name = p["owner"]
                    self.assertEqual(q["owner"], name[:-1] + str((int(name[-1])+yaw) % 4))
        _, scene, report = lib.compile_plan(plan(placed("crag", variant="ore", yaw=1)))
        blocks = world_kit.blocks(scene)
        spec = dict(schema="world-kit/1", world_mm=100, map="test.ron",
                    blocks_sha256=report["blocks_sha256"], owners=report["owners"])
        # Exercise real owner selection without recompiling the pine library.
        with patch.object(world_kit, "mesh", lambda name: (name + " ").encode()):
            parts = world_kit.compile_kit(spec, scene.encode(), 1)
        expected = [*world_kit.MATERIALS, *(k for k in world_kit._OPTIONAL if k in spec["owners"])]
        self.assertEqual(parts["mesh.bin"][4:].decode().split(), expected)
        owners = json.loads(parts["owners.bin"])
        self.assertEqual(world_kit.check_bindings(scene, parts["owners.bin"]), len(blocks))
        self.assertTrue(all(owners["kinds"]))
        self.assertEqual([k for k, b in zip(owners["kinds"], blocks) if b[6] == 17],
                         ["fab_heap_q1", "fab_heap_q2", "fab_heap_q3"])
        ore = next(i for i, block in enumerate(blocks) if block[6] == 17)
        owners["kinds"][ore] = "crag_chip_q0"
        with self.assertRaises(ValueError):
            world_kit.check_bindings(scene, json.dumps(owners))
        for kind, index in (("crag_chip_q0", ore), ("fab_heap_q1", 0),
                            ("boulder_slab", 0), ("crag_bed_q4", 0)):
            with self.assertRaises(ValueError):
                world_kit.compile_kit(dict(spec, owners={kind: [index]}), scene.encode(), 1)

    def test_ferrite_outcrop_physics_survives_every_turn_and_scale(self):
        for yaw, scale in product(range(4), (1, 2, 3)):
            raw = plan(placed("crag", variant="ore", yaw=yaw, scale=scale))
            _, scene, report = lib.compile_plan(raw)
            blocks = world_kit.blocks(scene)
            self.assertEqual([i for i, b in enumerate(blocks) if b[6] == 17], [3, 7, 11])
            for i, (index, volume) in enumerate(((3, 180), (7, 300), (11, 210))):
                self.assertEqual(report["owners"][f"fab_heap_q{(i+yaw)%4}"], [index])
                x, y, z, u, v, w, _ = blocks[index]
                self.assertEqual((u-x)*(v-y)*(w-z), volume*scale**3)

    def test_catalog_coverage_bounds_variants_and_supports(self):
        cards = lib.catalog()
        self.assertEqual({c["family"] for c in cards},
                         {"nature", "shore", "rail", "base", "modules", "industry", "units"})
        self.assertEqual(len(cards), len({c["id"] for c in cards}))
        for card in cards:
            variants = set()
            for v in card["variants"]:
                with self.subTest(key=card["id"], variant=v):
                    model = lib.model(card["id"], v)
                    parts = model["parts"]
                    self.assertTrue(parts)
                    self.assertTrue(all(p["material"] in lib.PALETTE for p in parts))
                    for p in parts:
                        self.assertTrue(all(0 <= x < y <= cap for x, y, cap in
                                            zip(p["min"], p["max"], model["size"])))
                    variants.add(json.dumps(parts))
                    if card["type"] != "object":
                        continue
                    # A later solid must not unexpectedly cut an earlier WKM3 owner.
                    for i, p in enumerate(parts):
                        for q in parts[:i]:
                            self.assertFalse(all(a < d and c < b for a, b, c, d in
                                                 zip(p["min"], p["max"], q["min"], q["max"])))
                    # Every physical component needs a path to the ground through
                    # an overlapping volume or a shared face, never a lone corner.
                    reached = {i for i, p in enumerate(parts) if not p["min"][1]}
                    while reached:
                        linked = {i for i, p in enumerate(parts) if any(touches(p, parts[j]) for j in reached)}
                        if linked == reached:
                            break
                        reached = linked
                    self.assertEqual(len(reached), len(parts))
            self.assertEqual(len(variants), len(card["variants"]), card["id"])

    def test_authored_bodies_have_a_connected_core_and_intact_equipment(self):
        for card in lib.catalog():
            if card["type"] not in ("building", "unit"):
                continue
            for v in card["variants"]:
                recipe, _, _ = lib.compile_plan(plan(placed(card["id"], variant=v, scale=2, yaw=1)))
                body = recipe["assets"][0]
                self.assertEqual(body["cell_mm"], 200)
                self.assertEqual(body["yaw"], 1)
                self.assertEqual(body["at"], [80+body["size"][2], 80+body["size"][0]])
                solid = cuboids.volume_of(body["parts"])
                role = {xyz: cuboids.ROLES[(code & 15)-1] for xyz, code in solid.items()}
                core = [p for p in role if role[p] == "Core"]
                self.assertEqual(len(core), body["core_size"]**3)
                for axis in zip(*core):
                    self.assertEqual(max(axis)-min(axis)+1, body["core_size"])
                linked, queue = {core[0]}, [core[0]]
                while queue:
                    x, y, z = queue.pop()
                    for p in ((x-1,y,z), (x+1,y,z), (x,y-1,z), (x,y+1,z), (x,y,z-1), (x,y,z+1)):
                        if p in solid and p not in linked:
                            linked.add(p)
                            queue.append(p)
                self.assertEqual(len(linked), len(solid), (card["id"], v))
                if card["type"] == "unit":
                    self.assertEqual(role[tuple(body["fuel"])], "Engine")
                    self.assertIn("Sensor", role.values())
                    for cell in cuboids.part_cells(body["barrel"]):
                        self.assertEqual(role[cell], "Weapon")

    def test_foundry_physical_preview_reconstructs_every_original_byte(self):
        for card in lib.catalog():
            if card["type"] != "stock":
                continue
            model = lib.model(card["id"])
            raw = (models.FOUNDRY / card["kind"] / "body.json").read_bytes()
            self.assertEqual(model["body_sha256"], sha256(raw).hexdigest())
            frame = json.loads(raw)["frames"][0]
            nx, ny, nz = frame["size"]
            self.assertEqual(model["size"], [2*nx, 2*ny, 2*nz])
            actual = bytearray(nx*ny*nz)
            for p in model["parts"]:
                code = ((cuboids.FINISHES.index(p["material"])+1) << 4) | (cuboids.ROLES.index(p["role"])+1)
                for x, y, z in product(*(range(lo//2, hi//2) for lo, hi in zip(p["min"], p["max"]))):
                    i = x + nx*(y + ny*z)
                    self.assertFalse(actual[i])
                    actual[i] = code
            self.assertEqual(actual.hex(), frame["cells"].lower())

    def test_yaw_rotation_and_repeated_steps_are_in_world_dm(self):
        before = lib.model("platform", "shelter")
        after = lib.model("platform", "shelter", yaw=1)
        self.assertEqual(after["size"], before["size"][::-1])
        self.assertEqual(after["step"], [40, 60])
        for p, q in zip(before["parts"], after["parts"]):
            x, y, z = p["min"]
            u, v, w = p["max"]
            self.assertEqual(q["min"], [30-w, y, x])
            self.assertEqual(q["max"], [30-z, v, u])
        recipe, _, _ = lib.compile_plan(plan(placed("platform", yaw=1, repeat=[1, 3])))
        self.assertEqual([p["at"] for p in recipe["assets"]], [[80, 80], [80, 140], [80, 200]])
        self.assertEqual(lib.model("gate", yaw=1, scale=2)["step"], [32, 128])

    def test_archways_have_clearance_and_closed_variant_has_a_real_door(self):
        for key, z, x, height in (("gate", 6, 32, 28), ("hangar", 25, 29, 30)):
            # The gate opens across Z. The hangar opens along X.
            axis = 2 if key == "gate" else 0
            def crosses(p):
                across = 2-axis
                return p["min"][across] <= (x, 0, z)[across] < p["max"][across] and p["min"][1] < height
            self.assertFalse(any(map(crosses, lib.model(key)["parts"])))
            self.assertTrue(any(map(crosses, lib.model(key, "closed" if key == "gate" else "sealed")["parts"])))


class LibraryPlans(unittest.TestCase):
    def test_layouts_round_trip_through_studio_and_owner_readback(self):
        for name in ("harbor", "depot", "outpost", "grove", "fleet", "quay"):
            with self.subTest(name=name):
                source = lib.example_plan(name)
                recipe, scene, report = lib.compile_plan(source)
                self.assertEqual((recipe, scene, report), lib.compile_plan(lib.example_plan(name)))
                self.assertEqual(lib._local("asset-studio").compile_scene(recipe), scene)
                self.assertEqual(report["scene_sha256"], sha256(scene.encode()).hexdigest())
                blocks = world_kit.blocks(scene)
                self.assertEqual(len(blocks), report["blocks"])
                self.assertEqual(sha256(json.dumps(blocks).encode()).hexdigest(), report["blocks_sha256"])
                owners = [""]*len(blocks)
                for kind, ids in report["owners"].items():
                    for index in ids:
                        self.assertFalse(owners[index])
                        owners[index] = kind
                table = json.dumps(dict(schema="world-kit/1", ground=80, blocks=blocks, kinds=owners))
                self.assertEqual(world_kit.check_bindings(scene, table), len(blocks))
                self.assertEqual(len(recipe["assets"]), len(report["placements"]))
                for record in report["placements"]:
                    if record["id"] == "pine":
                        lo, hi = record["blocks"]
                        self.assertEqual(owners[lo:hi], ["pine"]*4)
                        self.assertEqual([p[6] for p in blocks[lo:hi]], [5, 4, 4, 4])

    def test_fleet_uses_real_kinds_but_no_second_body_or_block(self):
        recipe, scene, report = lib.compile_plan(plan(placed("eclipse", yaw=1, allied=False)))
        self.assertEqual((report["blocks"], report["authored_bodies"]), (0, 0))
        self.assertEqual(recipe["assets"][0]["at"], [100, 121])
        self.assertIn("kind:EclipseT1", scene)
        self.assertIn("allied:false", scene)
        self.assertNotIn("core_size:", scene)

    def test_reserved_terrain_mask_seed_and_priorities(self):
        source = lib.example_plan("grove")
        a = lib.compile_plan(source)[2]
        b = lib.compile_plan(dict(source, seed=432))[2]
        self.assertEqual(a["placements"][:11], b["placements"][:11])
        self.assertNotEqual(a["placements"][11:], b["placements"][11:])
        self.assertEqual([g["count"] for g in a["scatter"]], [5, 8])
        terrain = source["terrain"]
        cell, rows, legend = terrain["cell"], terrain["rows"], terrain["legend"]
        self.assertEqual(cell * len(rows), 512)
        self.assertEqual(source["reserved"], [[224, 0, 288, 512]])
        for row in rows:
            for i in range(224 // cell, 288 // cell):
                self.assertEqual(legend[row[i]][0], 80)
        for report in (a, b):
            tree_levels = set()
            self.assertEqual(len(report["placements"]), 24)
            for p in report["placements"]:
                x, y, z = p["at"]
                dx, _, dz = p["size"]
                self.assertTrue(x >= 288 or x+dx <= 224)
                if p["id"] == "pine":
                    tree_levels.add(y)
                for j in range(z//cell, (z+dz-1)//cell+1):
                    for i in range(x//cell, (x+dx-1)//cell+1):
                        height, surface = legend[rows[j][i]]
                        self.assertEqual(height, y)
                        if p["id"] in ("pine", "windfall"):
                            self.assertEqual(surface, "grass")
            self.assertGreaterEqual(len(tree_levels), 2)
        source["scatter"][0]["surfaces"] = ["ore"]
        with self.assertRaisesRegex(ValueError, "placed 0/5"):
            lib.compile_plan(source)

    def test_invalid_footprints_and_budgets_are_rejected(self):
        grove = lib.example_plan("grove")
        for spec, message in (
            (plan(placed("gate"), placed("pine", 143, 89)), "overlap"),
            (plan(placed("gate", yaw=1), reserved=[[80, 142, 90, 145]]), "reserved"),
            (plan(placed("gate", 32, 32), terrain=grove["terrain"]), "uneven"),
            (plan(placed("signal", scale=2)), "scale"),
            (plan(placed("gate", yaw=True)), "yaw"),
            (plan(placed("pine", variant="unknown")), "variant"),
            (plan(placed("pine", 430, 80, scale=3)), "outside"),
            (plan(placed("ranger", repeat=[3, 3])), "8 authored"),
            (plan(placed("gantry", repeat=[5, 4])), "384 physical"),
            (plan(placed("pine", repeat=[5, 5])), "24 placements"),
            (plan(placed("scout", allied=1)), "allied"),
            (plan(placed("wall", x=31)), "32-cell"),
            (plan(placed("wall"), version=2), "version"),
        ):
            with self.subTest(message=message), self.assertRaisesRegex(ValueError, message):
                lib.compile_plan(spec)
        lib.compile_plan(plan(placed("gate"), placed("pine", 144, 89)))

    def test_fresh_directory_only_and_publish_after_success(self):
        with TemporaryDirectory() as tmp, patch.object(lib, "ROOT", Path(tmp).resolve()):
            folder = Path(tmp) / "layout"
            source = plan(placed("wall"))
            with patch.object(lib._local("asset-studio"), "publish", side_effect=OSError("no checker")):
                with self.assertRaisesRegex(OSError, "no checker"):
                    lib.place(source, folder, Path(tmp)/"checker")
            self.assertFalse(list(Path(tmp).iterdir()))
            report = lib.place(source, folder)
            self.assertFalse(report["checked"])
            manifest = json.loads((folder / "kit.json").read_text("utf8"))
            self.assertEqual(manifest["map"], "layout/scene.ron")
            redo = lib._local("asset-studio").load_layout(folder / "recipe.json")[0]
            self.assertEqual(lib._local("asset-studio").compile_scene(redo), (folder/"scene.ron").read_text("utf8"))
            with self.assertRaisesRegex(ValueError, "fresh"):
                lib.place(source, folder)

    def test_only_exact_legacy_ore_bindings_replay_and_physics_is_unchanged(self):
        raw = plan(placed("crag", variant="ore"), placed("pallet", x=210, variant="ore"))
        source = lib.source

        def old_model(key, variant):
            shape = source(key, variant)
            if key == "crag" and variant == "ore":
                for part in shape["parts"]:
                    if part["material"] == "ore":
                        part.pop("owner")
            return shape

        with TemporaryDirectory() as tmp, patch.object(lib, "ROOT", Path(tmp).resolve()):
            folder = lib.ROOT / "old"
            with patch.object(lib, "source", old_model):
                old = lib.place(raw, folder)
            old.pop("export")
            path = folder / "report.json"
            path.write_text(json.dumps(old), "utf8")
            self.assertEqual(lib.verify(folder)["owners"], old["owners"])
            recipe, scene, current = lib.compile_plan(raw)
            self.assertEqual(current["blocks_sha256"], old["blocks_sha256"])
            self.assertEqual(scene.encode(), (folder / "scene.ron").read_bytes())
            self.assertEqual(recipe, json.loads((folder / "recipe.json").read_text("utf8")))
            self.assertEqual(current["owners"]["fab_heap_q0"], [3, *old["owners"]["fab_heap_q0"]])
            # Even simultaneous edits to both documents cannot unbind a pallet.
            old["owners"]["fab_heap_q0"].pop()
            path.write_text(json.dumps(old), "utf8")
            (folder / "kit.json").write_text(json.dumps(lib._kit(folder, old)), "utf8")
            with self.assertRaisesRegex(ValueError, "world-kit"):
                lib.verify(folder)

    def test_replay_rejects_stale_scene_kit_or_foundry_source(self):
        with TemporaryDirectory() as tmp, patch.object(lib, "ROOT", Path(tmp).resolve()):
            folder = Path(tmp) / "layout"
            lib.place(plan(placed("wall"), placed("aegis", z=160)), folder)
            self.assertEqual(lib.verify(folder)["blocks"], len(lib.model("wall")["parts"]))
            for filename, message in (("kit.json", "world-kit"), ("report.json", "physical template"),
                                      ("scene.ron", "scene.ron")):
                path = folder / filename
                original = path.read_bytes()
                if filename == "report.json":
                    stale = json.loads(original)
                    stale["placements"][1]["body_sha256"] = "0"*64
                    path.write_text(json.dumps(stale), "utf8")
                else:
                    path.write_bytes(b"{}")
                with self.assertRaisesRegex(ValueError, message):
                    lib.verify(folder)
                path.write_bytes(original)

    def test_resource_inventory_and_stock_template(self):
        rows = lib.resources()
        self.assertEqual({r["family"] for r in rows}, {"foundry", "rail", "world"})
        self.assertFalse([r for r in rows if r["missing"]])
        recipe = lib.stock_recipe("Iris", yaw=3)
        self.assertIn("kind:Iris", lib._local("asset-studio").compile_scene(recipe))
        with self.assertRaisesRegex(ValueError, "Foundry"):
            lib.stock_recipe("Bogie")

    def test_catalog_search_and_cli_dispatch(self):
        output = StringIO()
        studio = lib._local("asset-studio")
        with patch("sys.argv", ["asset-studio.py", "library", "catalog", "shelter", "--json"]), redirect_stdout(output):
            studio.main()
        self.assertIn("hangar", {row["id"] for row in json.loads(output.getvalue())})


if __name__ == "__main__":
    unittest.main()
