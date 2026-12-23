# Terrain V6 · heightfields and water blocks

Run from the repository root with Python, NumPy, SciPy and Pillow. The offline
[converter](../../../scripts/terrain_relief_v6.py) freezes geometry before Asset Studio
or the game reads it. Keep a fresh output directory for each bake.

For an existing playable RON, use the [world survey workflow](../../../docs/world-survey.md)
to sample the simulator after grading and road cuts. It produces a separate
surface pack, an offline inspector with editable PNG masks, optional native
captures and a reproducibility check. To compare mesh and voxel lighting,
use the neutral target in `scripts/world_light_meter.py`.

```powershell
$py = 'D:\rts-vox-tools\venv\Scripts\python.exe'
$env:OPENBLAS_NUM_THREADS = '1'
$env:OMP_NUM_THREADS = '1'
$env:RAYON_NUM_THREADS = '2'
$out = 'out/terrain-v6/a'
& $py -B scripts/test_terrain_relief_v6.py
& $py -B scripts/terrain_relief_v6.py --demo --seed 42 --out $out
# Build the native checker if absent.
powershell -NoProfile -File scripts/cargo-local.ps1 build --locked --offline --profile sim-test -j 2 -p sim-cli --bin asset-studio-check
& $py -B scripts/asset-studio.py build "$out/recipe.json" --out "$out/scene.ron"
python scripts/image-preview.py "$out/pilot-sheet.png"
```

The example covers 1 km. Each sample spans 8 world cells of 100 mm.
The two pads, road and ore spur are level at cell 256. The demo freezes four
original PNGs. Repeat from those bytes or supply registered orthographic images.

```powershell
$src = "$out/inputs"
$again = 'out/terrain-v6/b'
& $py -B scripts/terrain_relief_v6.py --depth "$src/depth.png" --normal "$src/normal.png" --layout "$src/layout.png" --protected "$src/protected.png" --samples 1250 --cell 8 --ground 256 --ceiling 1024 --hmin-cells 170 --hmax-cells 944 --out $again
& $py -B scripts/asset-studio.py build "$again/recipe.json" --out "$again/scene.ron"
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
  block pass with the 262,144-cell budget in [range-water.ron](../../../data/range-water.ron).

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
