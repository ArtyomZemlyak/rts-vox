import json
import math
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import art_pipeline
from art_pipeline import (
    COLORS,
    ROLES,
    SH_C0,
    cells_to_boxes,
    convert_ply_to_pack,
    fixture,
    init_blender53_project,
    rasterize_boxes,
    read_ply_splats,
    read_vox,
    stats,
    voxelize_splats,
    write_pack,
)
import blender_rts_export


def _rgb_to_sh_dc(rgb_u8):
    return tuple((c / 255.0 - 0.5) / SH_C0 for c in rgb_u8[:3])


def _write_3dgs_ply_ascii(path, rows):
    header = (
        'ply\n'
        'format ascii 1.0\n'
        'comment rts-vox offline 3DGS test\n'
        f'element vertex {len(rows)}\n'
        'property float x\n'
        'property float y\n'
        'property float z\n'
        'property float f_dc_0\n'
        'property float f_dc_1\n'
        'property float f_dc_2\n'
        'property float opacity\n'
        'property float scale_0\n'
        'property float scale_1\n'
        'property float scale_2\n'
        'property float rot_0\n'
        'property float rot_1\n'
        'property float rot_2\n'
        'property float rot_3\n'
        'end_header\n'
    )
    body = '\n'.join(' '.join(f'{v:.8f}' for v in r) for r in rows) + '\n'
    Path(path).write_text(header + body, encoding='ascii')


def _write_3dgs_ply_binary(path, rows):
    header = (
        'ply\r\n'
        'format binary_little_endian 1.0\r\n'
        f'element vertex {len(rows)}\r\n'
        'property float x\r\n'
        'property float y\r\n'
        'property float z\r\n'
        'property float f_dc_0\r\n'
        'property float f_dc_1\r\n'
        'property float f_dc_2\r\n'
        'property float opacity\r\n'
        'property float scale_0\r\n'
        'property float scale_1\r\n'
        'property float scale_2\r\n'
        'property float rot_0\r\n'
        'property float rot_1\r\n'
        'property float rot_2\r\n'
        'property float rot_3\r\n'
        'end_header\r\n'
    ).encode('ascii')
    payload = b''.join(struct.pack('<14f', *r) for r in rows)
    Path(path).write_bytes(header + payload)


class _AttrElem:
    def __init__(self, value=None, vector=None, color=None, color_srgb=None):
        if value is not None:
            self.value = value
        if vector is not None:
            self.vector = vector
        if color is not None:
            self.color = color
        if color_srgb is not None:
            self.color_srgb = color_srgb


class _Attr:
    def __init__(self, data, data_type='FLOAT'):
        self.data = data
        self.data_type = data_type


class _FakePointCloud:
    def __init__(self, n_points, attributes):
        self.points = [type('Pt', (), {'co': (0.0, 0.0, 0.0), 'radius': 0.05})() for _ in range(n_points)]
        self.attributes = attributes


class _FakeVec3:
    def __init__(self, x, y, z):
        self.x, self.y, self.z = float(x), float(y), float(z)


class _FakeMat4:
    def __init__(self, rows=None):
        self._rows = rows or (
            (1.0, 0.0, 0.0, 0.0),
            (0.0, 1.0, 0.0, 0.0),
            (0.0, 0.0, 1.0, 0.0),
            (0.0, 0.0, 0.0, 1.0),
        )

    def __getitem__(self, idx):
        return self._rows[idx]

    def __matmul__(self, v):
        r = self._rows
        return _FakeVec3(
            r[0][0] * v.x + r[0][1] * v.y + r[0][2] * v.z + r[0][3],
            r[1][0] * v.x + r[1][1] * v.y + r[1][2] * v.z + r[1][3],
            r[2][0] * v.x + r[2][1] * v.y + r[2][2] * v.z + r[2][3],
        )


class _FakeBlenderObject:
    def __init__(self, name, obj_type, data, matrix_world=None, props=None):
        self.name = name
        self.type = obj_type
        self.data = data
        self.modifiers = []
        self.active_material = None
        self.matrix_world = matrix_world or _FakeMat4()
        self._props = dict(props or {})

    def get(self, key, default=None):
        return self._props.get(key, default)

    def evaluated_get(self, _depsgraph):
        return self


class ArtPipelineTests(unittest.TestCase):
    def test_fixture_roundtrip_and_greedy_cuboid_compression(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / 'pack'
            boxes = fixture()
            size, cells = write_pack(out, boxes)
            self.assertEqual(size, (36, 16, 22))
            self.assertEqual(len(cells), 4302)

            vox_path = out / 'units' / 'art_lab_scout.vox'
            ron_path = out / 'units' / 'art_lab_scout.ron'
            self.assertTrue(vox_path.is_file())
            self.assertTrue(ron_path.is_file())

            models, palette = read_vox(vox_path)
            self.assertEqual(len(models), 1)
            self.assertEqual(models[0], (size, cells))
            self.assertEqual(palette[:5], COLORS)

            st = stats(vox_path)
            self.assertEqual(st['models'][0]['indices'], {1: 3974, 2: 8, 3: 200, 4: 108, 5: 12})

            # Lossless round-trip on the complex 4,302-cell scout fixture.
            merged_fixture = cells_to_boxes(cells)
            self.assertEqual(rasterize_boxes(merged_fixture), cells)

            # Pure solid 16x12x10 volume (1,920 cells) must compress to 1 single cuboid.
            solid = {(x, y, z): ROLES['Armour'] for x in range(16) for y in range(12) for z in range(10)}
            solid_boxes = cells_to_boxes(solid)
            self.assertEqual(len(solid_boxes), 1)
            self.assertEqual(rasterize_boxes(solid_boxes), solid)

            # Multi-role 20x12x16 solid volume (3,840 cells) compresses dramatically and losslessly.
            multi = {(x, y, z): ROLES['Armour'] for x in range(20) for y in range(12) for z in range(16)}
            for x in range(9, 11):
                for y in range(5, 7):
                    for z in range(7, 9):
                        multi[x, y, z] = ROLES['Core']
            for x in range(2, 6):
                for y in range(3, 8):
                    for z in range(5, 11):
                        multi[x, y, z] = ROLES['Engine']
            for x in range(15, 20):
                for y in range(9, 11):
                    for z in range(7, 9):
                        multi[x, y, z] = ROLES['Weapon']
            for x in range(10, 12):
                for y in range(11, 12):
                    for z in range(7, 9):
                        multi[x, y, z] = ROLES['Sensor']

            compressed = cells_to_boxes(multi)
            self.assertLess(len(compressed), 25)
            self.assertEqual(rasterize_boxes(compressed), multi)

            # Re-exported greedy boxes pass write_pack and produce identical VOX cells.
            out2 = Path(tmp) / 'greedy-pack'
            size2, cells2 = write_pack(out2, compressed, name='compressed_unit', core_size=2)
            self.assertEqual(size2, (20, 12, 16))
            self.assertEqual(cells2, multi)

    def test_ply_ascii_and_binary_3dgs_and_pointcloud_fallback(self):
        sh_armour = _rgb_to_sh_dc(COLORS[ROLES['Armour'] - 1])
        sh_sensor = _rgb_to_sh_dc(COLORS[ROLES['Sensor'] - 1])
        rows = [
            (1.25, -0.5, 0.75, *sh_armour, 2.0, math.log(0.2), math.log(0.1), math.log(0.05), 2.0, 0.0, 0.0, 0.0),
            (-0.4, 0.8, 0.1, *sh_sensor, -50.0, math.log(0.08), math.log(0.08), math.log(0.08), 0.0, 0.0, 3.0, 4.0),
            (0.0, 0.0, 0.0, 10.0, -10.0, 0.0, 50.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            ascii_ply = Path(tmp) / 'test_ascii.ply'
            bin_ply = Path(tmp) / 'test_bin.ply'
            _write_3dgs_ply_ascii(ascii_ply, rows)
            _write_3dgs_ply_binary(bin_ply, rows)

            sp_ascii = read_ply_splats(ascii_ply, cell_m=0.1)
            sp_bin = read_ply_splats(bin_ply, cell_m=0.1)
            self.assertEqual(len(sp_ascii), 3)
            self.assertEqual(len(sp_bin), 3)

            for a, b in zip(sp_ascii, sp_bin):
                for k in ('xyz', 'rgb', 'sigma', 'rot'):
                    for va, vb in zip(a[k], b[k]):
                        self.assertAlmostEqual(va, vb, places=5)
                self.assertAlmostEqual(a['opacity'], b['opacity'], places=6)

            self.assertAlmostEqual(sp_bin[0]['opacity'], 1.0 / (1.0 + math.exp(-2.0)), places=6)
            self.assertAlmostEqual(sp_bin[0]['sigma'][0], 0.2, places=6)
            self.assertAlmostEqual(sp_bin[0]['rot'][0], 1.0, places=6)
            for got, exp in zip(sp_bin[0]['rgb'], COLORS[ROLES['Armour'] - 1][:3]):
                self.assertAlmostEqual(got, exp, places=3)

            self.assertLess(sp_bin[1]['opacity'], 1e-15)
            self.assertAlmostEqual(sp_bin[1]['rot'][2], 0.6, places=6)
            self.assertAlmostEqual(sp_bin[1]['rot'][3], 0.8, places=6)

            self.assertEqual(sp_bin[2]['rgb'], (255.0, 0.0, 127.5))
            self.assertAlmostEqual(sp_bin[2]['opacity'], 1.0, places=6)
            self.assertEqual(sp_bin[2]['rot'], (1.0, 0.0, 0.0, 0.0))

            # Full 62-property Inria / Postshot / Blender 5.3 3DGS PLY with f_rest_0..44 + trailing face list element.
            full_props = (
                ['x', 'y', 'z', 'nx', 'ny', 'nz', 'f_dc_0', 'f_dc_1', 'f_dc_2']
                + [f'f_rest_{i}' for i in range(45)]
                + ['opacity', 'scale_0', 'scale_1', 'scale_2', 'rot_0', 'rot_1', 'rot_2', 'rot_3']
            )
            full_header = (
                'ply\nformat binary_little_endian 1.0\n'
                'element vertex 1\n'
                + ''.join(f'property float {p}\n' for p in full_props)
                + 'element face 1\nproperty list uchar int vertex_indices\n'
                + 'end_header\n'
            ).encode('ascii')
            v62 = [0.2, -0.3, 0.4, 0.0, 0.0, 1.0, *sh_sensor] + [0.0] * 45 + [3.0, -2.3, -2.3, -2.3, 1.0, 0.0, 0.0, 0.0]
            full_ply = Path(tmp) / 'full_62prop.ply'
            full_ply.write_bytes(full_header + struct.pack('<62f', *v62) + struct.pack('<B3i', 3, 0, 0, 0))
            sp_62 = read_ply_splats(full_ply, cell_m=0.1)
            self.assertEqual(len(sp_62), 1)
            for got, exp in zip(sp_62[0]['rgb'], COLORS[ROLES['Sensor'] - 1][:3]):
                self.assertAlmostEqual(got, exp, places=3)

            # Fallback standard point-cloud PLY with uchar RGB + alpha and no scale/rot.
            pc_ply = Path(tmp) / 'pointcloud_rgb.ply'
            pc_ply.write_text(
                'ply\n'
                'format ascii 1.0\n'
                'element vertex 2\n'
                'property float x\n'
                'property float y\n'
                'property float z\n'
                'property uchar red\n'
                'property uchar green\n'
                'property uchar blue\n'
                'property uchar alpha\n'
                'end_header\n'
                '0.1 0.2 0.3 67 204 206 255\n'
                '0.4 0.5 0.6 118 130 133 128\n',
                encoding='ascii',
            )
            sp_pc = read_ply_splats(pc_ply, cell_m=0.2)
            self.assertEqual(sp_pc[0]['rgb'], (67.0, 204.0, 206.0))
            self.assertAlmostEqual(sp_pc[0]['opacity'], 1.0, places=6)
            self.assertEqual(sp_pc[0]['sigma'], (0.1, 0.1, 0.1))
            self.assertEqual(sp_pc[0]['rot'], (1.0, 0.0, 0.0, 0.0))
            self.assertAlmostEqual(sp_pc[1]['opacity'], 128.0 / 255.0, places=6)

            # Truncated binary PLY is rejected cleanly.
            bad_ply = Path(tmp) / 'truncated.ply'
            bad_ply.write_bytes(bin_ply.read_bytes()[:-10])
            with self.assertRaises(ValueError):
                read_ply_splats(bad_ply)

    def test_anisotropic_rotated_ellipsoid_noise_filtering_and_core_seating(self):
        s45 = math.sqrt(0.5)
        armour_rgb = COLORS[ROLES['Armour'] - 1][:3]
        core_orange_rgb = COLORS[ROLES['Core'] - 1][:3]

        base_splat = {
            'xyz': (0.0, 0.0, 0.0),
            'sigma': (0.45, 0.09, 0.09),
            'rot': (1.0, 0.0, 0.0, 0.0),
            'opacity': 0.95,
            'rgb': armour_rgb,
        }
        floater_noise = {
            'xyz': (45.0, -30.0, 60.0),
            'sigma': (0.5, 0.5, 0.5),
            'rot': (1.0, 0.0, 0.0, 0.0),
            'opacity': 0.12,
            'rgb': COLORS[ROLES['Sensor'] - 1][:3],
        }
        stray_orange = {
            'xyz': (0.65, 0.0, 0.0),
            'sigma': (0.12, 0.09, 0.09),
            'rot': (1.0, 0.0, 0.0, 0.0),
            'opacity': 0.95,
            'rgb': core_orange_rgb,
        }

        cells_x = voxelize_splats([base_splat, floater_noise, stray_orange], cell_m=0.1, opacity_min=0.35, core_size=2)
        size_x = tuple(max(p[i] for p in cells_x) + 1 for i in range(3))
        self.assertGreaterEqual(size_x[0], 14)
        self.assertLessEqual(size_x[1], 4)
        self.assertLessEqual(size_x[2], 4)

        # Rotate 90 degrees around Z-up Z axis -> local +X maps to Blender +Y -> Engine -Z!
        rot_z90 = dict(base_splat, rot=(s45, 0.0, 0.0, s45))
        cells_z = voxelize_splats([rot_z90, floater_noise], cell_m=0.1, opacity_min=0.35, core_size=2)
        size_z = tuple(max(p[i] for p in cells_z) + 1 for i in range(3))
        self.assertGreaterEqual(size_z[2], 14)
        self.assertLessEqual(size_z[0], 4)
        self.assertLessEqual(size_z[1], 4)

        # Rotate 90 degrees around Z-up Y axis -> local +X maps to Blender -Z -> Engine -Y!
        rot_y90 = dict(base_splat, rot=(s45, 0.0, s45, 0.0))
        cells_y = voxelize_splats([rot_y90], cell_m=0.1, opacity_min=0.35, core_size=2)
        size_y = tuple(max(p[i] for p in cells_y) + 1 for i in range(3))
        self.assertGreaterEqual(size_y[1], 14)
        self.assertLessEqual(size_y[0], 4)
        self.assertLessEqual(size_y[2], 4)

        # Direct engine Y-up mode (z_up=False) + role_overrides.
        cells_yup = voxelize_splats(
            [rot_z90],
            cell_m=0.1,
            z_up=False,
            core_size=2,
            role_overrides={(0, 0, 0): 'Sensor'},
        )
        size_yup = tuple(max(p[i] for p in cells_yup) + 1 for i in range(3))
        self.assertGreaterEqual(size_yup[1], 14)

        # Verify exact Core cube count (2^3 == 8) despite stray orange splat, and pass write_pack!
        core_cells = [p for p, ci in cells_x.items() if ci == ROLES['Core']]
        self.assertEqual(len(core_cells), 8)
        with tempfile.TemporaryDirectory() as tmp:
            pack_size, packed = write_pack(tmp, cells_to_boxes(cells_x), name='rotated_probe', core_size=2)
            self.assertEqual(pack_size, size_x)
            self.assertEqual(packed, cells_x)

        # Verify 6-connected interior pinhole sealing.
        pinhole_splats = []
        for x in range(5):
            for y in range(5):
                for z in range(5):
                    if (x, y, z) == (2, 2, 2):
                        continue
                    pinhole_splats.append({
                        'xyz': ((x + 0.5) * 0.1, -(z + 0.5) * 0.1, (y + 0.5) * 0.1),
                        'sigma': (0.03, 0.03, 0.03),
                        'rot': (1.0, 0.0, 0.0, 0.0),
                        'opacity': 0.99,
                        'rgb': armour_rgb,
                    })
        sealed = voxelize_splats(pinhole_splats, cell_m=0.1, core_size=1)
        self.assertEqual(len(sealed), 125)
        self.assertIn((2, 2, 2), sealed)

        # Reject models exceeding 128^3 importer limit.
        oversized = [
            dict(base_splat, xyz=(0.0, 0.0, 0.0)),
            dict(base_splat, xyz=(15.0, 0.0, 0.0)),
        ]
        with self.assertRaises(ValueError):
            voxelize_splats(oversized, cell_m=0.1)

    def test_convert_ply_to_pack_end_to_end_and_cli(self):
        rows = []
        sh_armour = _rgb_to_sh_dc(COLORS[ROLES['Armour'] - 1])
        sh_engine = _rgb_to_sh_dc(COLORS[ROLES['Engine'] - 1])
        sh_weapon = _rgb_to_sh_dc(COLORS[ROLES['Weapon'] - 1])
        sh_sensor = _rgb_to_sh_dc(COLORS[ROLES['Sensor'] - 1])
        sh_orange = _rgb_to_sh_dc(COLORS[ROLES['Core'] - 1])

        rows.append((0.0, 0.0, 0.0, *sh_armour, 4.0, math.log(0.35), math.log(0.25), math.log(0.2), 1.0, 0.0, 0.0, 0.0))
        rows.append((-0.45, 0.0, 0.0, *sh_engine, 4.0, math.log(0.18), math.log(0.18), math.log(0.15), 1.0, 0.0, 0.0, 0.0))
        rows.append((0.55, 0.0, 0.15, *sh_weapon, 4.0, math.log(0.28), math.log(0.08), math.log(0.08), 1.0, 0.0, 0.0, 0.0))
        rows.append((0.05, 0.0, 0.38, *sh_sensor, 4.0, math.log(0.1), math.log(0.1), math.log(0.1), 1.0, 0.0, 0.0, 0.0))
        rows.append((0.1, 0.25, 0.05, *sh_orange, 3.0, math.log(0.08), math.log(0.08), math.log(0.08), 1.0, 0.0, 0.0, 0.0))
        rows.append((25.0, -25.0, 25.0, *sh_sensor, -4.0, math.log(0.2), math.log(0.2), math.log(0.2), 1.0, 0.0, 0.0, 0.0))

        with tempfile.TemporaryDirectory() as tmp:
            ply_path = Path(tmp) / 'unit_3dgs.ply'
            _write_3dgs_ply_binary(ply_path, rows)

            out_dir = Path(tmp) / 'splat-pack'
            summary = convert_ply_to_pack(ply_path, out_dir, name='splat_tank', cell_m=0.1, core_size=2)
            self.assertTrue(all(0 < n <= 128 for n in summary['size']))
            self.assertLess(summary['boxes'], summary['cells'])

            vox_file = out_dir / 'units' / 'splat_tank.vox'
            ron_file = out_dir / 'units' / 'splat_tank.ron'
            boxes_file = out_dir / 'splat_tank-boxes.json'
            self.assertTrue(vox_file.is_file())
            self.assertTrue(ron_file.is_file())
            self.assertTrue(boxes_file.is_file())

            models, _ = read_vox(vox_file)
            vox_size, vox_cells = models[0]
            self.assertEqual(list(vox_size), list(summary['size']))
            self.assertEqual(sum(1 for ci in vox_cells.values() if ci == ROLES['Core']), 8)
            for required_role in ('Armour', 'Core', 'Engine', 'Weapon', 'Sensor'):
                self.assertIn(ROLES[required_role], set(vox_cells.values()))

            boxes_doc = json.loads(boxes_file.read_text(encoding='utf-8'))
            self.assertEqual(rasterize_boxes(boxes_doc['boxes']), vox_cells)

            cli_ply_out = Path(tmp) / 'cli-ply'
            proc = subprocess.run(
                [
                    sys.executable,
                    str(Path(art_pipeline.__file__).resolve()),
                    '--ply',
                    str(ply_path),
                    '--out',
                    str(cli_ply_out),
                    '--cell-mm',
                    '100',
                    '--name',
                    'cli_splat',
                    '--init-blender-project',
                ],
                check=True,
                capture_output=True,
                text=True,
            )
            cli_summary = json.loads(proc.stdout.strip())
            self.assertEqual(cli_summary['name'], 'cli_splat')
            self.assertTrue((cli_ply_out / 'units' / 'cli_splat.vox').is_file())
            self.assertTrue((cli_ply_out / '.blender_project' / 'blender_project.toml').is_file())

            cli_legacy_out = Path(tmp) / 'cli-legacy'
            proc_legacy = subprocess.run(
                [sys.executable, str(Path(art_pipeline.__file__).resolve()), '--out', str(cli_legacy_out)],
                check=True,
                capture_output=True,
                text=True,
            )
            legacy_summary = json.loads(proc_legacy.stdout.strip())
            self.assertEqual(legacy_summary['cells'], 4302)
            self.assertTrue((cli_legacy_out / 'scout-source.json').is_file())
            self.assertTrue((cli_legacy_out / 'solid-probe.vox').is_file())
            self.assertTrue((cli_legacy_out / 'exact-pack' / 'units' / 'art_lab_scout.vox').is_file())

    def test_init_blender53_project_is_deterministic(self):
        with tempfile.TemporaryDirectory() as tmp1, tempfile.TemporaryDirectory() as tmp2:
            info1 = init_blender53_project(tmp1, cell_m=0.1)
            info2 = init_blender53_project(tmp2, cell_m=0.1)
            self.assertEqual(info1['cell_mm'], 100)
            self.assertEqual(info2['cell_mm'], 100)

            rel_paths = [
                Path('.blender_project/blender_project.toml'),
                Path('.blender_project/blender_project.json'),
                Path('assets/blender_assets.cats.txt'),
                Path('rts_palette.json'),
            ]
            for rel in rel_paths:
                p1 = Path(tmp1) / rel
                p2 = Path(tmp2) / rel
                self.assertTrue(p1.is_file(), f'missing {p1}')
                self.assertTrue(p2.is_file(), f'missing {p2}')
                self.assertEqual(p1.read_bytes(), p2.read_bytes())

            palette_doc = json.loads((Path(tmp1) / 'rts_palette.json').read_text(encoding='utf-8'))
            self.assertEqual(len(palette_doc['roles']), 5)
            role_names = [entry['role'] for entry in palette_doc['roles']]
            self.assertEqual(role_names, ['Armour', 'Core', 'Engine', 'Weapon', 'Sensor'])
            cats_txt = (Path(tmp1) / 'assets' / 'blender_assets.cats.txt').read_text(encoding='utf-8')
            self.assertIn('VERSION 1', cats_txt)

    def test_blender_rts_export_splat_and_cuboid_modes(self):
        hull_pc = _FakePointCloud(
            2,
            {
                'position': _Attr([_AttrElem(vector=(0.0, 0.0, 0.0)), _AttrElem(vector=(-0.35, 0.0, 0.0))]),
                'scale': _Attr([_AttrElem(vector=(0.3, 0.2, 0.2)), _AttrElem(vector=(0.15, 0.15, 0.15))], 'FLOAT_VECTOR'),
                'rot': _Attr([_AttrElem(value=(1.0, 0.0, 0.0, 0.0)), _AttrElem(value=(1.0, 0.0, 0.0, 0.0))], 'QUATERNION'),
                'opacity': _Attr([_AttrElem(value=0.95), _AttrElem(value=0.95)]),
                'color': _Attr(
                    [
                        _AttrElem(color_srgb=(88 / 255.0, 108 / 255.0, 99 / 255.0, 1.0)),
                        _AttrElem(color_srgb=(58 / 255.0, 68 / 255.0, 76 / 255.0, 1.0)),
                    ],
                    'BYTE_COLOR',
                ),
            },
        )
        sensor_pc = _FakePointCloud(
            1,
            {
                'position': _Attr([_AttrElem(vector=(0.0, 0.0, 0.0))]),
                'radius': _Attr([_AttrElem(value=0.12)]),
                'opacity': _Attr([_AttrElem(value=0.9)]),
            },
        )
        hull_obj = _FakeBlenderObject('00_hull_splats', 'POINTCLOUD', hull_pc)
        sensor_obj = _FakeBlenderObject(
            '01_sensor_pod',
            'POINTCLOUD',
            sensor_pc,
            matrix_world=_FakeMat4((
                (1.0, 0.0, 0.0, 0.1),
                (0.0, 1.0, 0.0, 0.0),
                (0.0, 0.0, 1.0, 0.3),
                (0.0, 0.0, 0.0, 1.0),
            )),
            props={'rts_role': 'Sensor'},
        )

        # Also construct strict cuboid mesh objects to verify export_pack stays intact.
        def _make_cuboid(name, role, lo, hi, cell_m=0.1):
            xs = (lo[0] * cell_m, hi[0] * cell_m)
            ys = (-lo[2] * cell_m, -hi[2] * cell_m)
            zs = (lo[1] * cell_m, hi[1] * cell_m)
            verts = [
                type('Vert', (), {'co': _FakeVec3(x, y, z)})()
                for x in xs for y in ys for z in zs
            ]
            polys = [
                type('Poly', (), {'vertices': idxs})()
                for idxs in (
                    (0, 1, 3, 2), (4, 5, 7, 6),
                    (0, 1, 5, 4), (2, 3, 7, 6),
                    (0, 2, 6, 4), (1, 3, 7, 5),
                )
            ]
            mesh = type('Mesh', (), {'vertices': verts, 'polygons': polys})()
            return _FakeBlenderObject(name, 'MESH', mesh, props={'rts_role': role})

        cuboid_hull = _make_cuboid('hull', 'Armour', (0, 0, 0), (4, 4, 4))
        cuboid_core = _make_cuboid('core', 'Core', (1, 1, 1), (3, 3, 3))

        fake_scene = type('Scene', (), {'objects': [sensor_obj, hull_obj, cuboid_hull, cuboid_core]})()
        fake_ctx = type('Context', (), {'scene': fake_scene, 'evaluated_depsgraph_get': staticmethod(lambda: object())})()
        fake_bpy = type('FakeBpy', (), {'context': fake_ctx})()

        old_bpy = blender_rts_export.bpy
        blender_rts_export.bpy = fake_bpy
        try:
            with tempfile.TemporaryDirectory() as tmp:
                size, cells = blender_rts_export.export_splat_objects(tmp, 0.1, name='blender53_splat', core_size=2)
                self.assertTrue(all(0 < n <= 128 for n in size))
                self.assertEqual(sum(1 for ci in cells.values() if ci == ROLES['Core']), 8)
                self.assertIn(ROLES['Sensor'], set(cells.values()))
                self.assertIn(ROLES['Engine'], set(cells.values()))
                self.assertTrue((Path(tmp) / 'units' / 'blender53_splat.vox').is_file())
                self.assertTrue((Path(tmp) / 'blender53_splat-boxes.json').is_file())

                # Strict cuboid mode must reject non-MESH objects tagged with rts_role.
                with self.assertRaises(ValueError):
                    blender_rts_export.export_pack(Path(tmp) / 'must-fail', 0.1)

                fake_scene.objects = [cuboid_hull, cuboid_core]
                c_out = Path(tmp) / 'cuboid-pack'
                c_size, c_cells = blender_rts_export.export_pack(c_out, 0.1, name='strict_box', core_size=2)
                self.assertEqual(c_size, (4, 4, 4))
                self.assertEqual(len(c_cells), 64)
                self.assertEqual(sum(1 for ci in c_cells.values() if ci == ROLES['Core']), 8)
        finally:
            blender_rts_export.bpy = old_bpy

    def test_nonuniform_scale_and_reflection_preserve_exact_splat_covariance(self):
        # 1. Review 717 #13 case: unit sphere rotated 45 deg around Z under object scale (2, 1, 1)
        # must yield principal radii (2, 1, 1), independent of any local sphere rotation.
        m_scale_211 = (
            (2.0, 0.0, 0.0, 3.0),
            (0.0, 1.0, 0.0, -2.0),
            (0.0, 0.0, 1.0, 5.0),
            (0.0, 0.0, 0.0, 1.0),
        )
        for deg in (0.0, 22.5, 45.0, 73.0, 135.0):
            half = math.radians(deg) * 0.5
            q_z = (math.cos(half), 0.0, 0.0, math.sin(half))
            wpos, radii, q_world = blender_rts_export._transform_splat_world(
                m_scale_211, (1.0, 2.0, 3.0), (1.0, 1.0, 1.0), q_z
            )
            self.assertEqual(wpos, (5.0, 0.0, 8.0))
            self.assertAlmostEqual(radii[0], 2.0, places=6)
            self.assertAlmostEqual(radii[1], 1.0, places=6)
            self.assertAlmostEqual(radii[2], 1.0, places=6)

        # 2. General anisotropic splat under rotation + non-uniform scale + negative-scale reflection:
        # verify R_world @ diag(radii^2) @ R_world^T == A @ A^T and det(R_world) == +1.
        for sx in (2.5, -2.5):
            ang = 0.61
            ca, sa = math.cos(ang), math.sin(ang)
            m4 = (
                (ca * sx, -sa * 0.7, 0.0, 0.0),
                (sa * sx, ca * 0.7, 0.0, 0.0),
                (0.2 * sx, 0.0, 1.8, 0.0),
                (0.0, 0.0, 0.0, 1.0),
            )
            sigma = (0.4, 1.3, 2.1)
            qn = math.sqrt(0.7 * 0.7 + 0.3 * 0.3 + 0.5 * 0.5 + 0.4 * 0.4)
            q_loc = (0.7 / qn, 0.3 / qn, -0.5 / qn, 0.4 / qn)
            _, radii, q_w = blender_rts_export._transform_splat_world(m4, (0.0, 0.0, 0.0), sigma, q_loc)
            r_loc = blender_rts_export._quat_to_mat3(q_loc)
            r_w = blender_rts_export._quat_to_mat3(q_w)
            det_rw = (
                r_w[0][0] * (r_w[1][1] * r_w[2][2] - r_w[1][2] * r_w[2][1])
                - r_w[0][1] * (r_w[1][0] * r_w[2][2] - r_w[1][2] * r_w[2][0])
                + r_w[0][2] * (r_w[1][0] * r_w[2][1] - r_w[1][1] * r_w[2][0])
            )
            self.assertAlmostEqual(det_rw, 1.0, places=5)

            # Target covariance A @ A^T
            cols = []
            for k in range(3):
                lx, ly, lz = r_loc[0][k] * sigma[k], r_loc[1][k] * sigma[k], r_loc[2][k] * sigma[k]
                cols.append([
                    m4[0][0] * lx + m4[0][1] * ly + m4[0][2] * lz,
                    m4[1][0] * lx + m4[1][1] * ly + m4[1][2] * lz,
                    m4[2][0] * lx + m4[2][1] * ly + m4[2][2] * lz,
                ])
            for r in range(3):
                for c in range(3):
                    expected = sum(cols[k][r] * cols[k][c] for k in range(3))
                    got = sum(r_w[r][k] * (radii[k] ** 2) * r_w[c][k] for k in range(3))
                    self.assertAlmostEqual(got, expected, places=5)


if __name__ == '__main__':
    unittest.main()
