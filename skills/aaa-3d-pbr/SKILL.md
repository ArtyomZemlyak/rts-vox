---
name: aaa-3d-pbr
description: Build AAA-detail 3D units with smooth/beveled/subdivided geometry, Nano Banana 2K PBR textures (albedo, normal, ORM, emissive + HDR Bloom), Cycles GPU baking, and VXM2 voxel-destructible compilation for live rendering in blast.exe.
---

# AAA 3D PBR (`VXM2` Hybrid Blender + Nano Banana Pipeline)

Child skill of [`voxel-studio`](../voxel-studio/SKILL.md). Use this pipeline when a unit requires **true AAA surface quality** inside live `blast.exe`:
- Smooth organic curves (`Subsurf`), chamfered hard-surface silhouettes (`Bevel`), recessed bays (`Boolean`), smooth vertex normals & tangents;
- Micro-surface detail via **Nano Banana (`image-generator`)** seamless 2K albedo/height/trim maps + **Cycles GPU** raytraced Ambient Occlusion + geometry Pointiness edge wear;
- Full PBR shader in Bevy (`albedo`, `normal`, `ORM` [R=AO, G=Roughness, B=Metallic], `emissive` driving HDR Bloom);
- **Voxel destruction**: every triangle is sliced along the physical voxel grid (exported as `RangeBody` in `scene.ron` / `duel.ron`) so combat impacts blow real holes through the 3D shell, expose charred steel cut faces (`scar_cap`), detach physical flying fragments, and toggle cleanly to `F3` voxel view.

> **Never use Image-to-3D AI mesh generators** — their topology, symmetry, proportions, and UVs are unreliable for articulated RTS units. Always build clean parametric/subdivided geometry in Blender (`bpy`) and use Nano Banana strictly for **2D concept sheets and seamless PBR textures**.

## Universal Engine Coexistence

`VXM2` coexists seamlessly with every older pipeline in the same `blast.exe` binary:
- Voxel view (`F3`). For the Classic roster build render with `--no-default-features`
- Legacy Studio `VXP` (`model.vxp`)
- Foundry Parametric `VXM1` (all 31 fleet units)
- AAA PBR `VXM2` (`model.vxm`, loaded automatically by `--studio <dir>` or Foundry catalog)

## Prerequisites

Dedicated Python 3.11 tools environment (outside the git repo, e.g. `D:\rts-vox-tools\venv`):

```powershell
uv venv D:\rts-vox-tools\venv --python 3.11
uv pip install --link-mode=copy --python D:\rts-vox-tools\venv\Scripts\python.exe numpy pillow scipy trimesh bpy
```

Check the Blender version, then confirm the selected Cycles device in the bake log.
```powershell
D:\rts-vox-tools\venv\Scripts\python.exe -c "import bpy; print('BPY:', bpy.app.version_string)"
```

## 4-Stage Production Workflow

### Stage 1 — Concept & Seamless 2K PBR Textures (Nano Banana)

Use `image-generator` (Nano Banana) to create:
1. Optional 3/4 + ortho concept sheet (or work from user-supplied concept art).
2. **Flat orthographic top-down seamless PBR texture tiles** (no perspective, no shadows, evenly lit):
   - Armor plate albedo (e.g. `behemoth_armor_albedo.jpg`, `nimbus_carapace_albedo.jpg`)
   - The pilot kit derives registered height and roughness from the albedo tile. A separate height sheet requires explicit material wiring.
   - Track tread / mechanical texture (`track_tread_albedo.jpg`)

Inspect generated textures via `python scripts/image-preview.py <img...>` before baking.

### Stage 2 — High-Detail 3D Modeling & Cycles GPU PBR Baking (`scripts/aaa_blender_kit.py`)

Write a clean parametric Blender builder script (see reference pilots `scripts/aaa_behemoth_t3000.py` and `scripts/aaa_nimbus_t3000.py`) using `scripts/aaa_blender_kit.py`:

- **Coordinate convention (Blender):** `+X` forward nose, `+Y` left, `+Z` up, in metres. The glTF exporter converts automatically to engine `+X` forward, `+Y` up, `-Z` left.
- **Turret separation & pivot alignment (`Z_SPLIT`):** Reserve the `hull_` prefix for fixed parts, including optics. Name every rotating turret/barrel/shield/VLS/cupola object with one of the turret tokens (`turret`, `cannon`, `railgun`, `barrel`, `mantlet`, `shield`, `vls`, `optic`, `mast`, `bustle`, `cupola` — matching `TURRET_TOKENS` in `scripts/vxm2_compile.py`), keep hull geometry strictly below `Z_SPLIT` and turret geometry strictly above `Z_SPLIT`, set `turret_pivot = (cx, 0.0, Z_SPLIT)`, and pass `--turret-y-glb <Z_SPLIT> --turret-pivot-x <cx> --turret-pivot-z 0.0` to `vxm2_compile.py` so the turret rotates cleanly around its authored bearing axis (`pivot_error_m < 0.01`) and `cross_turret_y_tris == 0`.
- **Faction identification (`team_tint`):** Name tactical stripe/panel materials containing `"team"` (e.g. `armor_team`, `carapace_team`) on neutral light-silver surfaces so `vxm2_compile.py` sets `TEAM_TINT_FLAG` and `blast.exe` tints allies vs enemies clearly in duels.
- **Geometry tools:** `make_box` / `make_oriented_box` / `make_prism_z` / `make_prism_y` (with Bevel), `make_loft` (faceted stealth armor or `subsurf=2` organic curves), `make_lathe` (barrels/collars/wheels — remember closed end caps occlude recessed interiors unless Boolean-hollowed!), `make_cylinder_between` (telescoping hydraulic pistons/antennas), `make_torus_ring` (accelerator coils/launch rings), `make_geodesic_shield_dome` (gap-free hemispherical energy dome + proud Goldberg geodesic wireframe lattice), `boolean_cut` (transfers cutter material to recessed bays/grooves). Include internal structural bulkheads/spars/pipes inside the hull so combat breaches reveal inner structure instead of a hollow shell.
- **Shader, Normals & Baking (`make_pbr_material` + `smart_uv_and_bake_pbr`):**
  - **Scene-linear RGB invariant:** All Blender shader RGB sockets are scene-linear — always convert sRGB swatches via `srgb_to_linear`, and **never** use negative linear `ShaderNodeBrightContrast` (clamps R/G < 0 into dark navy blotches).
  - **16-bit registered micro-relief:** Never feed 8-bit height PNGs into Cycles `ShaderNodeBump`. Use `prepare_registered_detail_maps` (`float32 -> uint16` `I;16` PNG) and preserve authored texture character (`texture_blend ~ 0.65..0.78`) with distinct roughness/metallic contrast between armor types (weathered steel vs satin titanium vs matte carbon/rubber).
  - **Face-area Weighted Normals, MikkTSpace Tangents & UV Margin:** Apply `WEIGHTED_NORMAL(mode="FACE_AREA", weight=100, keep_sharp=True)` with `default_smooth_angle=19.0` on faceted stealth armor (`38.0..48.0` on Subsurf/cylinders), use the kit’s island margin of `0.0022` and bake margin of `max(8, tex_size // 200)` pixels. Check seams at gameplay distance and inspect mips 2–5. Constant emission uses separate swatches in the upper 1/16 of the atlas. Export authored MikkTSpace tangents (`export_tangents=True`).
  - **Emissives & Wreck Power-Off:** Bake dark absorptive glass (`sRGB ~ (0.03, 0.06, 0.10)`) into `albedo.png` for emissive meshes so dead wrecks power off cleanly (no painted cyan stickers), and keep `R <= 0.04` in `emissive_srgb` (two-tone `cyan_deep` + `cyan_core`) with `--emissive-strength 6.0..7.0` so Bevy **AgX** tonemapping (`crates/render/src/bin/blast.rs`) preserves electric blue-cyan HDR Bloom instead of desaturating to flat white.
  - Outputs `model.glb` (with `TANGENT` attribute) + 4 OpenGL (`+X/+Y/+Z`) PNG maps (`albedo.png`, `normal.png`, `orm.png`, `emissive.png`). Use `--tex-size 1024` for fast iteration and `--tex-size 2048` for final production.

### Stage 3 — Compile to Engine `VXM2` + Playable Studio Bundle (`scripts/vxm2_compile.py`)

```powershell
D:\rts-vox-tools\venv\Scripts\python.exe scripts/vxm2_compile.py `
  --glb D:\out\baked\model.glb `
  --albedo D:\out\baked\albedo.png `
  --normal D:\out\baked\normal.png `
  --orm D:\out\baked\orm.png `
  --emissive D:\out\baked\emissive.png `
  --out D:\out\studio `
  --title "T-3000 BEHEMOTH" `
  --callsign "BHM-3K" `
  --target-length 9.8 `
  --mm 200 `
  --tex-size 2048 `
  --turret-y-glb 1.84 `
  --turret-pivot-x -0.28 `
  --turret-pivot-z 0.0 `
  --emissive-strength 6.5
```

Checks and diagnostics from `vxm2_compile.py` (written into `stats.json`):
- **Turret pivot & split plane:** Symmetrically centers physical grid around `--turret-pivot-x/z` and snaps isotropic scale so `--turret-y-glb` lands on exact integer `turret_y` (`pivot_error_m < 0.01`, `cross_turret_y_tris == 0`).
- **Voxelization & subsystems:** Dense surface sampling + 3D fill + 6-connectivity per bearing half; compact `ENGINE` (check `engine_components == 1`), breech-to-muzzle `WEAPON`, canonical finish codes (`Plate=1, Gun=2, Optic=3, Core=5, Steel=6`), and synced `fuel` between `stats.json` and `scene.ron`/`duel.ron`.
- **Slicing & ownership preflight:** Playable packages use per-voxel slicing + post-weld area filter enforcing `max_tri_span <= 1.001`, `outside_owner_tris == 0`, `degenerate_tris == 0`, `wrong_layer_tris == 0`.
- **Orthonormal tangents:** Reads Blender MikkTSpace `TANGENT` (the fallback is an approximation) and runs Gram–Schmidt orthonormalization after every clip & weld, enforcing `max_abs_nt < 0.01`.
- **Engine budget preflight:** Enforces `mm in {100, 200}`, `max(dims) <= 128`, `nx*ny*nz <= 64^3`, valid UTF-8 labels (`<= 24` chars), total decoded texture pixels `<= 4 * 2048^2`, and space-aware QOI resampling (linear RGB for sRGB maps, renormalized vectors for normal maps).

### Stage 4 — Live In-Game RTX Verification & Interactive Showcase

Iterate in the cached `sim-test` build of `blast.exe`; build `--release` once after visuals pass:

```powershell
$common = @("--profile-background", "--window", "1600,900", "--fps-limit", "200", "--compute-workers", "2", "--physics-workers", "2", "--nav-workers", "2")

# 1. Pristine Front 3/4 (`exposed`) & Rear 3/4 (`sheltered`) close-ups
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\blast.exe @common `
  --studio D:\out\studio --view exposed --zoom 0.54 --paused --shots D:\out\captures\showcase --frames 8
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\blast.exe @common `
  --studio D:\out\studio --view sheltered --zoom 0.54 --paused --shots D:\out\captures\rear --frames 8

# 2. Authoritative physical voxel fracture (`sim-cli --features foundry --example studio-destruction`)
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\examples\studio-destruction.exe D:\out\studio\scene.ron D:\out\break
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\blast.exe @common `
  --studio D:\out\studio --load D:\out\break\break.bin --view exposed --zoom 0.58 --paused --shots D:\out\captures\combat\break --frames 8

# 3. Live combat duel (NOTE: always pass `--start-battle` in `--studio` mode so AI & weapons fire!)
D:\rts-vox-assemblies-20261217\cargo-target\sim-test\blast.exe @common `
  --studio D:\out\studio --range D:\out\studio\duel.ron --start-battle --view exposed --zoom 0.72 `
  --shots D:\out\captures\combat\duel --frames 240

# 4. Generate compact previews and inspect *.preview.jpg (never open raw PNGs)
Get-ChildItem D:\out\captures -Recurse -Filter *.png | ForEach-Object { python scripts/image-preview.py $_.FullName }
```

`--no-slice` prints diagnostics only and leaves the Studio package untouched. With a detected GLB bearing, check the pivot against the actual node. A manually supplied pivot without that node cannot be independently verified.

Build the offline HTML with local dependencies. The delivered file includes Three.js and its license.

```powershell
npm install --prefix out/web --no-audit --no-fund three@0.170.0 esbuild@0.25.12
python scripts/aaa_showcase_html.py --config out/showcase_config.json --out out/AAA-Showcase.html --web-root out/web
```

When building standalone WebGL/Three.js previews (`scripts/aaa_showcase_html.py`), always bind `PMREMGenerator` + `RoomEnvironment` (`scene.environment`) so `metallic > 0.7` reflects environment lighting instead of rendering black, plus `EffectComposer` + `UnrealBloomPass` + `OutputPass` and `flipY = false` on glTF textures.

Check every capture for:
1. Silhouette, bearing-ring seating & proportions vs. concept sheet (turret pivot stays centered across 0°/90°/180° rotation, railgun length, stance width).
2. Material read under Bevy **AgX** lighting (distinct roughness/metallic contrast across steel/titanium/rubber/glass, readable micro-normal panel seams, AO crevices, chipped edge wear).
3. HDR Bloom intensity (glowing vents/coils/shield bloom crisply without washing out adjacent armor; zero black cracks on geodesic dome).
4. Faction team-color readability (`team_tint_tris > 0` clearly distinguishes ally vs enemy in duels).
5. Honest voxel holes with charred steel `scar_cap` + internal structure on `break.bin`, immediate emissive power-off + matte burned ORM on death, and `F3` voxel grid legibility.

## Engine Files Reference

- `crates/render/src/model/qoi.rs` — zero-dep QOI stream validator/decoder + linear/sRGB/normal mip generator reusing the decoded vector
- `crates/render/src/model/pbr_mesh.rs` — `VXM2` binary parser (with pixel/geometry validation), indexed `draw_pbr` with CSR `owner_offsets` & O(1) dense cell lookup, charred `scar_cap` cuts, `F3` `Cells` fallback
- `crates/render/src/model/polygon.rs` & `foundry.rs` — `Pack::parse` handles `VXP`/`VXM2` directly; Foundry `parse_variant` dispatches `VXM1` and `VXM2`
- `crates/render/src/bin/blast/model_atlas.rs` — `PbrMaterialBank` (independent of `RTS_VOX_MODEL_ATLAS`) preparing Studio textures on one startup worker and uploading the maps into Bevy `StandardMaterial` + HDR emissive + matte burned wreck twin (with error caching)
