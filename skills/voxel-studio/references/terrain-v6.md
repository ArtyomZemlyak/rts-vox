# Terrain V6 · heightfields and water blocks

Run from the repository root with Python, NumPy, SciPy and Pillow. The offline
[converter](../../../scripts/terrain_relief_v6.py) freezes geometry before Asset Studio
or the game reads it. Keep a fresh output directory for each bake.

For an existing playable RON, use the [world survey workflow](../../../docs/22-world-survey.md)
to sample the simulator after grading and road cuts. It produces a separate
surface pack, an offline inspector with editable PNG masks, optional native
captures and a reproducibility check. To compare mesh and voxel lighting,
use the neutral target in `scripts/world_light_meter.py`.

```powershell
# Use the active project Python environment.
$py = 'python'
$bin = if ($env:CARGO_TARGET_DIR) { "$env:CARGO_TARGET_DIR/sim-test" } else { 'target/sim-test' }
$env:OPENBLAS_NUM_THREADS = '1'
$env:OMP_NUM_THREADS = '1'
$env:RAYON_NUM_THREADS = '1'
$out = 'out/terrain-v6/a'
& $py -B scripts/test_terrain_relief_v6.py
& $py -B scripts/terrain_relief_v6.py --demo --seed 42 --out $out
# If missing or stale, build the same tools used by the full world editor.
cargo build --locked --offline --profile sim-test -j1 -p sim-cli --features foundry --bin asset-studio-check --bin landscape-sample
& $py -B scripts/asset-studio.py build "$out/recipe.json" --out "$out/scene.ron" --checker "$bin/asset-studio-check.exe"
python scripts/image-preview.py "$out/pilot-sheet.png"
```

The example covers 1 km. Each sample spans 8 world cells of 100 mm.
The two pads, road and ore spur are level at cell 256. The demo freezes four
original PNGs. Repeat from those bytes or supply registered orthographic images.

```powershell
$src = "$out/inputs"
$again = 'out/terrain-v6/b'
& $py -B scripts/terrain_relief_v6.py --depth "$src/depth.png" --normal "$src/normal.png" --layout "$src/layout.png" --protected "$src/protected.png" --samples 1250 --cell 8 --ground 256 --ceiling 1024 --hmin-cells 170 --hmax-cells 944 --out $again
& $py -B scripts/asset-studio.py build "$again/recipe.json" --out "$again/scene.ron" --checker "$bin/asset-studio-check.exe"
foreach ($file in 'manifest.json','elevation.r16','material-ids.u8','scene.ron') {
    if ((Get-FileHash "$out/$file").Hash -ne (Get-FileHash "$again/$file").Hash) { throw $file }
}
```

## Input contract

- Rows increase along world Z, columns along X. Check matching pixel centres,
  dimensions and asymmetric landmarks. Supply grayscale depth with white high.
  Use 16-bit PNG for a master. Eight-bit PNG and grayscale JPEG also work.
- Optional RGB normals encode unit vectors proportional to `(-dx,-dz,+1)`.
  One reversed axis can be calibrated. Two reversed axes are ambiguous and
  trigger depth-only fallback. Check `parameters.meta.fusion` for signs, signed
  correlations, monotone knots, positive bands, gain and rejection reason.
  Both axes and the mid band must reach 0.25 correlation and at least 60% of
  distinct depth bands must have positive slopes. Flat inputs fail closed.
  Use mirror integration for terrain. Use the periodic FFT API for tile gradients.
- Prefer an L PNG containing dry IDs. P PNG indices are IDs. An RGB layout
  uses the nearest swatch within 55 RGB units, including for JPEG. Inspect
  lossy classifications and supply ore explicitly. Omitted layout defaults to 0.

| ID | Surface | RGB |
| --- | --- | --- |
| 0 | Natural | 139, 112, 82 |
| 6 | Rock | 113, 127, 141 |
| 7 | Grass | 83, 128, 79 |
| 8 | Ore | 242, 122, 42 |
| 10 | Sand | 225, 199, 144 |

- Mark bases, routes and ore pads white in a registered protection image.
  Values of 128 and above preserve the resampled master. A one-sample ring
  covers bilinear interpolation, then the delta fades in over five samples.
  Check the master grade before baking. Protection cannot flatten an uneven source.
  Protected clipping aborts export. Review both clipping fractions and changed counts.
- Erosion uses seeded droplet batches and simultaneous thermal transfers.
  Set `--droplets 0 --thermal-iters 0` for a control. Compare the same seed,
  height limits, layout and protection. Mass diagnostics are sums of normalized
  height changes before and after masking. Wear, deposit, flow and openness
  are visual sidecars. Flow never implies water. ID 11 requires a separate
  block pass. This V6 exporter caps water at 262,144 cells and blocks at
  384 in [studio_land.py](../../../scripts/studio_land.py). For subsequent
  [full map edits](editable-worlds.md), open `$out/scene.ron` with `world editor`.
  Read the remaining water and block budgets in the build panel. They come
  from the native checker after deducting the original scene. The combined
  map limit uses [authoring_limit](../../../crates/modding/src/water.rs).

## Small ponds

Pass an explicit binary `water_mask[z,x]` at **world-cell resolution** and an
integer `water_level_cells` to `export_asset_studio_v2`. For a 64 × 64 R16
layer at spacing 8, use a 512 × 512 mask. `water_ground(r16, 8)` reproduces
the engine's integer interpolation. Use the final first-free Y, including
any solid grading. Keep later structures out of the water volume.

`export_water_blocks(ground, mask, level)` returns half-open XYZ boxes with
material 11. The v2 recipe spells it `"water"` and excludes it from solid
placement support. Each wet column fills `[ground, level)`. The exporter
rejects dry selections, frame contact, a low unmasked face neighbour,
more than 384 blocks, or more than 262,144 cells. Reserve space for other
blocks with `max_blocks` and `max_budget`. Check `stats.water` in the
manifest and run the native build command above.

The 51.2 m pilot used level 93 and a terraced floor at 90–91. Its 359
blocks cover 45,799 water cells with 216,345 remaining. The checker
stepped and restored the scene. The overflow control rejected 262,145.

## Acceptance

The exporter prefilters reductions, samples heights linearly and takes nearest
material IDs. It rounds normalized height to U16 half up, then computes
`hmin + (u16 * (hmax - hmin) + 32767) // 65535` in int64. The little-endian
R16 stores absolute first-free Y, clamped to 1 through ceiling minus one.
Verify 2N² and N² bytes respectively. Each RON word must equal `(h << 4) | id`
at index `z*N+x`. The checker reads RangeLayout, steps the world and verifies
snapshot restoration. World dimensions also have to fit the snapshot memory limit.

Keep original images, the manifest with SHA-256 and library versions, and the
compiled scene. Compare repeat hashes in the same pinned environment. Only
the frozen recipe and integer layers enter the compiler. Inspect the sheet
preview and a hidden native capture with `--range PATH --skip-menu --view overview`
and the [shared flags](../SKILL.md#shared-checks). Before gameplay approval,
separately exercise vehicle routes, actual ore yield, digging and replay.

## Visual review at RTS scale

Use [the terrain workflow](../../../docs/22-world-survey.md) for executable
commands and [the graphics evaluation](../../../docs/24-graphics-radar.md) for
the scope and licensing of optional research tools. Work on one named
playable map. Compare the same lens, lighting, scene key and ground sample
pitch at ground level, at the normal command height and from the far side.

* Start with the untextured profile. Check cut faces parallel and normal to
  the strike. A straight grading mask can leave an apparent vegetation
  seam even with plausible individual plants. Trace several transects from
  the road to the crest and keep the playable lane and water perimeter clear.
* In an RTSVGS05 survey, treat plane 12 as a work-surface mask shared
  by tracks and groundcover. A change to this mask must leave navigation
  intact. For a distant ridge inspect both plane 11 (5 km square on the
  range) and plane 13 (four widening strips). Photograph the internal
  join, an outer join and a corner. For an exterior-only change verify
  the playable columns independently. A large change in the survey hash
  alone does not establish a gameplay change.
* Keep source rights, dimensions per repeat in metres and the immutable
  source hash with each material. For a single RGB tile,
  [material_tatami.py](../../../scripts/material_tatami.py) can prepare the
  optional local ComfyUI job. Preserve the 16-bit height until filtering.
  [material_intake.py](../../../scripts/material_intake.py) checks orientation
  against both height derivatives, packages a candidate and records any
  convention conversion. Inspect the decoded KTX2 against the existing
  layer with [material_lab.py](../../../scripts/material_lab.py) under
  opposing light, on a seam and at a distance. Verify the same scene in
  the client before replacing any shipped layer. Retain the source of
  individual metallic regions separately for a painted machine.
  For a candidate from the same registered source, compare plain processing
  with `--source-detail` in separate directories. The latter also blends the
  seams and requires the original Tatami result and matching file hashes.
  Chain layers with `--base` and check each with `--verify`. Run
  `world_proof.py <scene> --materials <candidate> --views ...` with a
  fixed survey, light, binary and cameras. See the [map workflow](../../../docs/22-world-survey.md#оценить-два-новых-слоя-в-игровом-клиенте).
  Retain the shipped layers unless inspection in the client supports the
  change. A larger normal tilt or higher source resolution alone is insufficient.
* Test ecological paint with [world_growth.py](../../../scripts/world_growth.py)
  and identical cameras in [world_proof.py](../../../scripts/world_proof.py).
  Retain the source digest so another edit cannot silently be overwritten.
  Check coverage across a tile corner and after removing its supporting cells.
* Use the native liquid sample and [water_lab.py](../../../scripts/water_lab.py)
  for a separate, fixed-bed wave experiment. A water normal test cannot
  approve liquid conservation or a crater in the simulation. Keep those
  checks in the native client. Run [water_contact.py](../../../scripts/water_contact.py)
  for the native response to a shell. Compare the entire lifetime on a deep
  pond and separated puddles, including the dry strip. Inspect resting and
  submerged rock, sediment and specular response at a grazing angle.
  Measure [CPU cost](../../../crates/render/src/gas/water_waves_budget.rs)
  separately using the same volume sample.
* Verify large worlds through the publication path with
  [landscape-budget](../../../crates/sim-cli/src/bin/landscape-budget.rs)
  and `--client`. Record the tick count and state hash. Compare an actual
  running battle independently of paused captures. Inspect the native
  frame sequence during motion with [world_action.py](../../../scripts/world_action.py).
