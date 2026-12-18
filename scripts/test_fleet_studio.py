"""Portable CPU checks of both rigid model import profiles and scale controls."""

import hashlib
import json
import tempfile
import unittest
from collections import Counter
from pathlib import Path
from unittest.mock import patch

import fleet_depth as depth
import fleet_glb
import fleet_import
import fleet_mounts
import fleet_part_contacts
import fleet_release
import fleet_resolution as grid
import fleet_sample
import meridian
import mesh_to_studio as mesh
import stock_fleet as stock

FLEET = Path(__file__).resolve().parents[1] / "data/asset-studio/fleet"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def cube_group():
    part = {
        "mm": 100,
        "split": 0,
        "size": (3, 3, 3),
        "origin": [0, 0, 0],
        "axes": [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
    }
    return stock.Group(part, None, {(1, 1, 1): 1})


def shapes(group, spans):
    model = meridian.Model()
    for lo, hi in spans:
        model.box(1, (lo, 1.1, 1.1), (hi, 1.7, 1.7))
    report = Counter()
    return stock.anchored(group, model, report)[0], report


class FleetRegistration(unittest.TestCase):
    def test_accuracy_audit_and_builder_share_studio_options(self):
        meta = {"studio": {"bearing_mm": 1600, "fit_shell": True}}
        self.assertEqual(mesh.bake_options(meta, 200), {"fit": True, "rotating_at": 8})
        self.assertEqual(
            mesh.bake_options(meta, 100, fit_shell=False), {"fit": False, "rotating_at": 16}
        )
        with self.assertRaisesRegex(ValueError, "must align"):
            mesh.bake_options(meta, 200, bearing_mm=310)
        with self.assertRaisesRegex(ValueError, "boolean"):
            mesh.bake_options({"studio": {"fit_shell": "false"}}, 200)

    def test_finish_strengths_are_unsigned_bytes_with_a_fixed_length(self):
        for value in (True, [0] * 16, [300] * 15, [0] * 14 + [True], [-1] * 15):
            meta = {"studio": {"team_paint": value}}
            piece = (1, 1, [[(0.2, 0.2, 0.2)]])
            with self.assertRaisesRegex(ValueError, "team_paint"):
                mesh.bake([[piece]], 200, mesh.DEFAULT_COVERAGE, meta)

    def test_invalid_scene_cannot_overwrite_a_good_pack(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            pack = out / "model.vxp"
            pack.write_bytes(b"previous")
            source = out / "mock.glb"
            source.write_bytes(b"glb")
            argv = ["mesh_to_studio.py", str(source), "--out", str(out), "--fleet"]
            with (
                patch("sys.argv", argv),
                patch.object(mesh, "load_glb", return_value=[[]]),
                patch.object(mesh, "bake", return_value=((1, 1, 1), 1, b"x", b"new", [])),
                patch.object(mesh, "scene", side_effect=["scene", ValueError("invalid trial")]),
                self.assertRaisesRegex(ValueError, "invalid trial"),
            ):
                mesh.main()
            self.assertEqual(pack.read_bytes(), b"previous")
            self.assertFalse((out / "scene.ron").exists())

    def test_cli_wont_pair_new_pack_with_old_duel_or_fleet(self):
        for name in ("fleet.ron", "02-Group.cmd", "duel.ron", "03-Duel.cmd"):
            with self.subTest(name=name), tempfile.TemporaryDirectory() as tmp:
                out = Path(tmp)
                original = {name: b"old", "model.vxp": b"good", "notes.json": b"notes"}
                for file, value in original.items():
                    (out / file).write_bytes(value)
                source = out / "mock.glb"
                source.write_bytes(b"glb")
                argv = ["mesh_to_studio.py", str(source), "--out", str(out)]
                if "duel" in name.lower():
                    argv.append("--fleet")
                with (
                    patch("sys.argv", argv),
                    patch.object(mesh, "load_glb", return_value=[[]]),
                    patch.object(mesh, "bake", return_value=((1, 1, 1), 1, b"x", b"new", [])),
                    patch.object(mesh, "scene", return_value="scene"),
                    self.assertRaisesRegex(ValueError, "fresh --out"),
                ):
                    mesh.main()
                self.assertFalse((out / "scene.ron").exists())
                for file, value in original.items():
                    self.assertEqual((out / file).read_bytes(), value)

    def test_external_aurora_has_its_own_geometry_and_five_free_joints(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "Aurora.glb"
            fleet_sample.build(source)
            meta = {}
            rig = mesh.load_glb(source, meta)
            _, _, body, compiled, stats = mesh.bake(
                rig, 200, mesh.DEFAULT_COVERAGE, meta, **mesh.bake_options(meta, 200)
            )
            self.assertNotEqual(
                digest(FLEET / "meridian/model.vxp"), hashlib.sha256(compiled).hexdigest()
            )
            self.assertEqual(sum(map(bool, body)), 7450)
            self.assertEqual([row["disconnected"] for row in stats], [0] * 5)
            graph = fleet_part_contacts.measure(source)
            self.assertEqual(graph["crossing_bearing"], 0)
            self.assertEqual(graph["separate_bearing"]["components_in_nodes"], 6)
            self.assertEqual(len(graph["joints"]["single_breaks"]), 5)
            self.assertEqual(graph["joints"]["missing"], [])
            self.assertEqual(graph["joints"]["incidental"], [])

    def test_oversize_grid_counts_empty_slots_and_never_switches_pitch_implicitly(self):
        for size, count, can_fit in (
            ((80, 80, 80), 512000, True),
            ((129, 1, 1), 129, True),
            ((257, 1, 1), 257, False),
        ):
            with self.subTest(size=size):
                vertex = tuple(n / 10 for n in size)
                with self.assertRaisesRegex(ValueError, f"{count} slots") as caught:
                    mesh.bake([[(1, 1, [[vertex]])]], 100, mesh.DEFAULT_COVERAGE)
                self.assertEqual("--mm 200" in str(caught.exception), can_fit)

    def test_peer_in_pitch_example_keeps_its_stock_grid(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            model = FLEET / "meridian/model.glb"
            mesh.build_pack(model, out, mm=100, stock_peers=[(283, 324, True, 2)])
            text = (out / "scene.ron").read_text(encoding="utf-8")
            self.assertEqual(text.count("kind:Meridian"), 2)
            self.assertIn("unit_yaws:[2,2]", text)
            self.assertIn("cell_mm:Some(100)", text)
            self.assertEqual(text.count("voxels:Some"), 1)
            self.assertNotIn("unit_body_refs", text)
            report = json.loads((out / "binding.json").read_bytes())
            self.assertEqual(report["source_hash"], digest(model))
            self.assertEqual(report["cells"], 52866)
            self.assertEqual(report["pitch_mm"], 100)
            self.assertEqual(report["pack_hash"], digest(out / "model.vxp"))
            self.assertNotEqual(report["pack_hash"], digest(model.with_suffix(".vxp")))
            fleet_import.write_launcher(
                out / "09-Pitch.cmd", "--studio Examples/Pitch", 0, grid=True
            )
            self.assertIn("RTS_VOX_GRID=1", (out / "09-Pitch.cmd").read_text(encoding="ascii"))

    def test_art_and_runtime_have_the_same_digest_and_physical_anchors(self):
        path = FLEET / "series"
        files = json.loads((path / "report.json").read_bytes())
        self.assertEqual(len(files), 28)
        self.assertEqual(set(files), set(stock.ART))
        self.assertEqual(set(files), {p.stem for p in path.glob("*.vxf")})
        self.assertEqual(set(files), {p.stem for p in (FLEET / "registered").glob("*.glb")})
        for kind, report in files.items():
            with self.subTest(kind=kind):
                glb = FLEET / "registered" / (kind + ".glb")
                vxf = path / (kind + ".vxf")
                self.assertEqual(report["glb_sha256"], digest(glb))
                self.assertEqual(report["vxf_sha256"], digest(vxf))
                self.assertEqual(report["bytes"], vxf.stat().st_size)
                self.assertEqual(report["out_of_bounds"], 0)
                self.assertEqual(report["solids"], report["designed"])
                self.assertGreater(report["owners"], 0)
                self.assertLessEqual(report["max_cell_offset_sq"], 5)

    def test_real_glbs_rebuild_the_native_chassis_and_scene(self):
        for kind, groups, height in [("meridian", 5, 18), ("iris", 13, 35), ("fumarole", 2, 23)]:
            with self.subTest(kind=kind):
                root = FLEET / kind
                data = json.loads((root / "binding.json").read_bytes())
                source, pack = root / "model.glb", root / "model.vxp"
                self.assertEqual(data["source_sha256"], digest(source))
                self.assertEqual(data["pack_sha256"], digest(pack))
                meta = {}
                rig = mesh.load_glb(source, meta)
                self.assertEqual(len(rig), groups)
                options = meta["studio"]
                self.assertEqual(options["bearing_mm"], height * 200)
                size, core, body, compiled, stats = mesh.bake(
                    rig,
                    200,
                    mesh.DEFAULT_COVERAGE,
                    meta,
                    fit=options["fit_shell"],
                    rotating_at=height,
                )
                self.assertEqual(digest(pack), hashlib.sha256(compiled).hexdigest())
                self.assertEqual(list(size), data["grid"])
                self.assertEqual([row["disconnected"] for row in stats], [0] * groups)
                self.assertEqual(data["weapon_cells"], sum(c % 16 == 4 for c in body))
                drive = mesh.DRIVES[groups]
                template = mesh.body_definition(size, core, body, 200, drive, height)
                self.assertTrue(template == (root / "body.ron").read_text().strip())
                scene = mesh.scene(
                    size, core, body, 200, drive, [(208, 256, True, 2)], rotating_at=height
                )
                self.assertTrue(scene == (root / "scene.ron").read_text())

    def test_moving_parts_retain_contact_without_welding_the_bearing(self):
        for kind in ("meridian", "iris", "fumarole"):
            with self.subTest(kind=kind):
                result = fleet_part_contacts.measure(FLEET / kind / "model.glb")
                moving = result["moving_groups"]
                self.assertEqual(moving, result["nodes"] + 1)
                self.assertEqual(result["crossing_bearing"], 0)
                contact = result["separate_bearing"]
                self.assertEqual(contact["components_in_nodes"], moving)
                self.assertEqual(contact["independent_singletons"], 0)
                self.assertEqual(contact["components_if_welded"], 1)
                self.assertEqual(result["joints"]["missing"], [])
                self.assertEqual(result["joints"]["incidental"], [])
                trials = result["joints"]["single_breaks"]
                self.assertEqual(len(trials), moving - 1)
                self.assertTrue(all(x["contacts"] and x["solids"] for x in trials))
                expected = ([3] * 4 + [2] * 4 + [1] * 5) if kind == "iris" else [1] * (moving - 1)
                self.assertEqual(sorted(len(x["detached"]) for x in trials), sorted(expected))

    def test_trim_cannot_bridge_the_pivot_or_vote_away_the_centre_line(self):
        # The lower cell is closer but belongs to another moving frame.
        live = {(0, 0, 0): 17, (2, 1, 0): 17}
        location = (0, 1, 0)
        _, owners, _, _ = mesh.bind_group((4, 2, 1), {location: []}, [], live, 0, 0, split=1)
        self.assertEqual(owners[location], owners[(2, 1, 0)])
        with self.assertRaisesRegex(ValueError, "unbound geometry"):
            mesh.bind_group((4, 2, 1), {location: []}, [], {(0, 0, 0): 17}, 0, 0, split=1)
        plate = (17, 0.81, [])
        self.assertEqual(mesh.select([plate, plate, (100, 0.75, [])], 0.38), 100)
        self.assertEqual(mesh.select([plate, (100, 0.25, []), (100, 0.25, [])], 0.38), 17)

    def test_support_flood_accepts_a_lens_on_a_mount_but_rejects_an_island(self):
        g = cube_group()
        pieces, stats = shapes(g, [(2, 2.2), (2.2, 2.5), (2.52, 2.8), (6.2, 6.7)])
        self.assertEqual(stats["out_of_bounds"], 1)
        self.assertEqual(len(pieces), 3)
        self.assertEqual(fleet_mounts.unsupported(pieces, g.cells), {2})

    def test_only_the_exact_stock_rig_can_supply_a_reference_hull(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            g = cube_group()
            for suffix in ["bin", "json"]:
                (root / ("Rig." + suffix)).write_bytes(b"fixture")
            spec = fleet_glb.descriptor(root, "Rig", [g])
            pieces, _ = shapes(g, [(1.8, 2.2), (2.2, 2.5)])
            path = root / "Rig.glb"
            fleet_glb.export(path, spec, [(g, pieces)])
            with self.assertRaises(ValueError):
                mesh.load_glb(path)
            with self.assertRaisesRegex(ValueError, "different physical template"):
                list(fleet_glb.read(path, dict(spec, template="another")))
            (reloaded,) = list(fleet_glb.read(path, spec))
            pieces, owners = stock.anchored(g, reloaded, Counter())
            self.assertEqual(len(pieces), 2)
            self.assertEqual(set(owners.values()), set(g.cells))
            self.assertFalse(fleet_mounts.unsupported(pieces, g.cells))

    def test_even_centre_and_shared_instances_are_deterministic(self):
        # x is contiguous, then y, then z. Two equal lanes around z=1.
        body = bytes([3, 1, 4, 4, 1, 1, 4, 4])
        values = (2, 2, 2), 1, body, 200, "Wheels"
        result = mesh.scene(*values, [(64, 64, True, 0), (120, 64, False, 2)], rotating_at=1)
        self.assertIn("barrel:Some(((0,1,1),(2,2,2),0))", result)
        self.assertEqual(result.count("voxels:Some"), 1)
        self.assertIn("unit_body_refs:{1:0}", result)
        with self.assertRaisesRegex(ValueError, "below the rotating"):
            mesh.body_definition(*values, rotating_at=2)
        with self.assertRaisesRegex(ValueError, "no continuous"):
            mesh.body_definition(values[0], 1, bytes([3, 1, 4, 1, 1, 1, 1, 4]), 200, "Wheels", 1)


class PortableClient(unittest.TestCase):
    def test_import_passes_paths_from_the_invoking_directory_to_the_subprocess(self):
        src, out = Path("my test/ship.glb"), Path("my test/pack")
        with (
            tempfile.TemporaryDirectory() as top,
            patch.object(fleet_import, "ROOT", Path(top)),
            patch.object(fleet_import.subprocess, "run") as invoke,
        ):
            fleet_import.compile_model(src, out)
            argv = invoke.call_args.args[0]
            self.assertEqual(invoke.call_args.kwargs["cwd"], Path(top))
            self.assertEqual(Path(argv[2]), src.resolve())
            self.assertEqual(Path(argv[argv.index("--out") + 1]), out.resolve())

    def test_import_failure_removes_only_the_new_empty_directory(self):
        with tempfile.TemporaryDirectory() as top:
            root = Path(top)
            source = root / "input.glb"
            source.write_bytes(b"bad")
            previous = root / "imports" / "studio-previous"
            previous.mkdir(parents=True)
            note = previous / "player.txt"
            note.write_text("untouched", encoding="utf-8")
            argv = ["fleet_import.py", str(source), "--build-only"]
            with patch.object(fleet_import, "ROOT", root), patch("sys.argv", argv):
                with patch.object(
                    fleet_import, "compile_model", return_value=2
                ) as compile_mock:
                    self.assertEqual(fleet_import.main(), 2)
                self.assertIsNone(compile_mock.call_args.args[3])
                self.assertEqual(list(previous.parent.iterdir()), [previous])

                def partial(model, out, mm, assembly):
                    self.assertEqual(model, source.resolve())
                    self.assertEqual(mm, 200)
                    self.assertIsNone(assembly)
                    (out / "diagnostics.txt").write_text("keep", encoding="utf-8")
                    return 2

                with patch.object(fleet_import, "compile_model", side_effect=partial):
                    self.assertEqual(fleet_import.main(), 2)
                records = list(previous.parent.glob("*/diagnostics.txt"))
                self.assertEqual(len(records), 1)
                self.assertEqual(records[0].read_text(encoding="utf-8"), "keep")
                self.assertEqual(note.read_text(encoding="utf-8"), "untouched")

    def test_import_forwards_assembly_option_from_cli_to_compile_model(self):
        with tempfile.TemporaryDirectory() as top:
            root = Path(top)
            source = root / "input.glb"
            source.write_bytes(b"glb")
            recipe = root / "recipe.json"
            recipe.write_text("{}", encoding="utf-8")
            out = root / "pack"
            for option, expected in (
                ("legacy", "legacy"),
                (str(recipe), str(recipe.resolve())),
            ):
                argv = [
                    "fleet_import.py",
                    str(source),
                    "--build-only",
                    "--assembly",
                    option,
                ]
                with (
                    patch.object(fleet_import, "ROOT", root),
                    patch("sys.argv", argv),
                    patch.object(
                        fleet_import, "compile_model", return_value=2
                    ) as compile_mock,
                ):
                    self.assertEqual(fleet_import.main(), 2)
                self.assertEqual(compile_mock.call_args.args[3], option)
                self.assertEqual(list((root / "imports").iterdir()), [])
                with (
                    patch.object(fleet_import, "ROOT", root),
                    patch.object(fleet_import.subprocess, "run") as invoke,
                ):
                    fleet_import.compile_model(source, out, 200, option)
                cmd = invoke.call_args.args[0]
                self.assertEqual(cmd[cmd.index("--assembly") + 1], expected)

    def test_portable_import_offers_a_duel_only_for_combat_models(self):
        with tempfile.TemporaryDirectory() as root:
            top = Path(root) / "Периметр & 3D" / "imports" / "custom"
            top.mkdir(parents=True)
            fleet_import.import_launchers(top)
            self.assertEqual(len(list(top.glob("*.cmd"))), 2)
            scene = mesh.scene(
                (2, 2, 2),
                1,
                bytes([3, 1, 4, 4, 1, 1, 4, 4]),
                200,
                "Wheels",
                [(208, 192, True, 1), (179, 358, False, 3)],
                rotating_at=1,
                battle=True,
            )
            self.assertIn("idle_enemies:false", scene)
            self.assertIn("allied:true", scene)
            self.assertIn("allied:false", scene)
            self.assertIn("unit_body_refs:{1:0}", scene)
            self.assertEqual(scene.count("voxels:Some"), 1)
            (top / "duel.ron").write_text(scene)
            fleet_import.import_launchers(top)
            files = list(top.glob("*.cmd"))
            self.assertEqual(len(files), 3)
            for path in files:
                contents = path.read_text(encoding="ascii")
                self.assertIn(r'cd /d "%~dp0..\.."', contents)
                self.assertIn('--studio "%~dp0."', contents)
                self.assertEqual("--start-battle" in contents, "Duel" in path.name)
                self.assertNotIn(str(top), contents)

    def test_line_battle_matches_both_teams_with_all_three_drives(self):
        scene = fleet_release.line_battle()
        self.assertIn("idle_enemies:false", scene)
        self.assertEqual(scene.count("allied:true"), 16)
        self.assertEqual(scene.count("allied:false"), 16)
        units = [s for s in scene.splitlines() if "(kind:" in s]
        halves = [
            [s.split("(kind:")[1].split(", at:")[0] for s in group]
            for group in (units[:16], units[16:])
        ]
        self.assertEqual(halves[0], halves[1])
        self.assertEqual(set(halves[0]), set(fleet_release.DRIVES))

    def test_gallery_named_package_resolves_its_own_executable(self):
        with tempfile.TemporaryDirectory() as root:
            top = Path(root) / "Периметр & тест" / "Gallery"
            menu = top / "00-Main.cmd"
            nested = top / "Gallery" / "Iris.cmd"
            fleet_release.launcher(menu, "--main-menu")
            fleet_release.launcher(nested, "--skip-menu", nested=True)
            for path, base in ((menu, "%~dp0"), (nested, "%~dp0..")):
                batch = path.read_bytes()
                self.assertIn(f'cd /d "{base}" || exit /b 1\r\n'.encode(), batch)
                self.assertIn(b"--fps-limit 200", batch)
                self.assertIn(b"setlocal DisableDelayedExpansion", batch)

    def test_catalogue_and_scenes_cover_each_kind_once(self):
        series = json.loads((FLEET / "series/report.json").read_bytes())
        expected = set(series).union(fleet_release.DRIVES)
        scenes = list(fleet_release.scenes())
        single = [name for name, _, _ in scenes if name in fleet_release.CAMERAS]
        self.assertEqual(sorted(single), sorted(expected))
        self.assertEqual(len({name for name, _, _ in scenes}), len(scenes))


class GridExperiment(unittest.TestCase):
    def test_subcells_preserve_interface_and_do_not_create_new_owners(self):
        parents = {(0, 0, 0): 1, (1, 0, 0): 1, (2, 0, 0): 3}
        samples = {(0, 0, 0), (1, 1, 1), (2, 0, 0), (3, 0, 0), (5, 0, 0), (12, 0, 0)}
        raw, stats = depth.surface_masks(parents, samples)
        self.assertEqual(raw, {(0, 0, 0): 129, (1, 0, 0): 3, (2, 0, 0): 255})
        self.assertEqual((stats["broken_faces"], stats["disconnected"]), (1, 1))
        guarded, stats = depth.surface_masks(parents, samples, protect=True)
        self.assertEqual(stats["changed"], 0)
        self.assertEqual(len(depth.expand(depth.mask_boxes(parents, guarded))), 24)
        with self.assertRaisesRegex(ValueError, "no aligned"):
            depth.surface_masks(parents, [(7, 0, 0)])
        for d in (1, 2, 4):
            self.assertTrue(depth.connected(1 | 1 << d))
            self.assertFalse(depth.connected(1 | 1 << (7 - d)))
            left, right = (0, 0, 0), tuple(int(k == d) for k in (1, 2, 4))
            self.assertEqual(list(depth.seams({left: 1 << d, right: 1})), [])
            self.assertEqual(list(depth.seams({left: 1, right: 255})), [(left, right)])

    def test_mixed_boxes_roundtrip_roles_and_both_depths_with_a_cavity(self):
        cells = depth.points((4, 4, 4), bytes([1] * 42 + [0, 2] + [1] * 20))
        boxes = list(depth.dyadic_boxes(cells, 200))
        self.assertEqual(len(boxes), 14)
        self.assertEqual(depth.expand(boxes), cells)
        for axes in depth.AXES:
            naive = [(p, (1, 1, 1), r) for p, r in cells.items()]
            self.assertEqual(depth.project(naive, axes), depth.project(boxes, axes))
        with self.assertRaisesRegex(ValueError, "overlap"):
            depth.expand(boxes + boxes)

    def test_same_counts_in_different_cells_fail_registration(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "T.json").write_text(json.dumps([{"size": [2, 1, 1], "mm": 100, "split": 0}]))
            (root / "T.bin").write_bytes(bytes([0, 5]))
            (root / "T.roles").write_bytes(bytes([1, 0]))
            with self.assertRaisesRegex(ValueError, "mismatched registrations"):
                list(grid.volumes(root, "T"))
            self.assertEqual(
                grid.storage(root, "T"), {"slots": 2, "volumes": 1, "occupancy_bytes": 8}
            )

    def test_dyadic_merge_is_limited_by_pitch_role_and_colour(self):
        size = (4, 4, 4)
        roles = bytes([1] * 64)
        tags = bytes([1] * 63 + [2])
        result = grid.dyadic(size, 100, roles, tags)
        self.assertEqual(result["shape_leaves"], 1)
        self.assertEqual(result["role_leaves"], 1)
        self.assertEqual(result["paint_leaves"], 15)
        self.assertEqual(grid.dyadic(size, 100, tags, tags)["role_leaves"], 15)
        self.assertEqual(grid.dyadic(size, 400, roles, roles)["role_leaves"], 8)
        self.assertEqual(grid.dyadic(size, 600, roles, roles)["role_leaves"], 64)
        hollow = bytes([0]) + roles[1:]
        self.assertEqual(grid.dyadic(size, 100, hollow, hollow)["role_leaves"], 14)

    def test_majority_loses_a_foot_and_fills_a_gap_but_a_mask_preserves_both(self):
        sample = bytes([3, 0, 0, 0, 0, 0, 0, 0])
        rows = grid.scale((2, 2, 2), 100, sample, sample, 1000)
        self.assertEqual(
            (rows["lost_functional"], rows["any_extra"], rows["role_leaves"]), (1, 7, 1)
        )
        gap = bytes([1, 1, 1, 1, 1, 1, 0, 0])
        rows = grid.scale((2, 2, 2), 100, gap, gap, 1000)
        self.assertEqual((rows["extra"], rows["role_leaves"]), (2, 6))
        self.assertEqual(grid.shape_counts((2, 2, 2), gap), {"wedge": 1})
        self.assertEqual(grid.shape_counts((2, 2, 2), bytes([1] * 4 + [0] * 4)), {"slab": 1})


if __name__ == "__main__":
    unittest.main()
