# V9 exterior armor

## Inputs

Use the original files in `D:/rts-vox-aaa-20261219/v9-bespoke-armor/nanobanana`.
Keep those inputs outside the game. The content hashes in `scripts/aaa_sources.py`
pin all nine square originals. A file with the same name and different content
fails preflight. The source is user-supplied Nano Banana art. Original generation
seeds, exact prompts and independent rights records are unavailable. Record them
when commissioning replacements. Review new crops before updating hashes.

| Original JPEG | Use |
| --- | --- |
| eclipse_albedo, aegis_albedo, behemoth_albedo, nimbus_albedo | Interior rectangles in `CROPS`, normalized left/top/right/bottom. Decode sRGB, remove ramps and sample pigment independently. |
| 07_clean_finish_fields | Read quadrants in row order as obsidian, ochre, military grey and titanium. Remove low frequencies before applying the pigment. |
| roughness_breakup | Three interiors in `FINISH_CROPS` provide patina, wipes and mineral grain alongside the metric brush passes. Keep printed outlines and bolts outside crops. |
| 08_deposit_masks | Black is clear. Use the 3×3 opacity cells for gravity trails, plume, seam, oil, wipe, scuff and thrown mud. |
| 09_mechanical_relief, armor_height | Subtract neutral ground and remove negative shadows from the raised welds. Taper the outer 6% of each cell with a raised cosine before differentiation. |

The geometry builders also require the existing `textures/track_tread_albedo.jpg`
where listed in `ModelSpec.sources`. Preserve the registered V8.1 geometry GLBs
and the current four Foundry bodies. Use Blender 5.0.1 with OptiX, the existing
Python 3.11 environment, Three.js r170 and esbuild from the local web prefix.

## Rebuild and review

Run in PowerShell from the repository root. Keep a single GPU bake active.
Use a fresh output directory for each collection. The direct path includes
geometry, UVs, Cycles, resolve, GLB, compilation, audit, replay, captures,
preview and the per-model HTML. Only a complete build advances CURRENT.

```powershell
$env:CARGO_TARGET_DIR='D:/rts-vox-assemblies-20261217/cargo-target'
$env:CARGO_BUILD_JOBS='2'
$env:OPENBLAS_NUM_THREADS='2'
$py='D:/rts-vox-tools/venv/Scripts/python.exe'
$base='D:/rts-vox-aaa-20261219'
$v9="$base/v9-bespoke-armor"
$old="$base/carbon-master-fix/v81"
$web="$base/astra-review/web"
$runs="$v9/rebuild"
$collection="$v9/rebuilt-projects"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo-local.ps1 build -p render --profile sim-test --bin blast
if ($LASTEXITCODE) { throw 'blast build failed' }
foreach ($m in 'eclipse_t1','aegis_vortex_t1','behemoth','nimbus') {
    $reference=(Get-ChildItem "$old/$m/baked/*.glb").FullName
    & $py -B scripts/aaa_build.py $m --quality v8 --surface v9 --surface-root "$v9/nanobanana" --out $runs --reference-glb $reference --jobs 2 --stages all
    if ($LASTEXITCODE) { throw "Build failed for $m" }
    $run="$runs/$m/$(Get-Content "$runs/$m/CURRENT")"
    $glb=(Get-ChildItem "$run/baked/*.glb").FullName
    & $py -B scripts/aaa_strip_test.py $glb --out "$v9/rebuilt-strips/$m" --steps 9
    if ($LASTEXITCODE) { throw "Strip failed for $m" }
    & $py -B scripts/aaa_measure.py $m $run --v9
    if ($LASTEXITCODE) { throw "Readback failed for $m" }
    & $py -B scripts/aaa_panel_check.py $m $run
    if ($LASTEXITCODE) { throw "Repeated coating pattern or missing hero patches on $m" }
}
& $py -B scripts/aaa_collect_v9.py --runs $runs --concepts "$old/showcase.json" --out $collection
if ($LASTEXITCODE) { throw 'Collection failed' }
& $py -B scripts/aaa_showcase_html.py --config "$collection/showcase.json" --web-root $web --out "$v9/rebuilt.html"
```

The runner expects the matching `sim-test/examples/studio-destruction.exe`.
Build it with the same wrapper and `build -p sim-cli --profile sim-test --example studio-destruction`
if missing. For CPU-only finish iterations first use `--stages bake` and keep
the printed `.work-*` run. Repeat the command with `--stages all --from-samples <run>`.
The cache contains a tangent-corrected geometry GLB, 8192² passes, triangle
ownership in `baked/samples/surface.npz` and a fingerprinted manifest. Keep
that directory immutable. A V8 resolved `--from-baked` import cannot supply
ownership. When selected runs live under separate parents use
`--override eclipse_t1=<other-runs>` on the collector.

Readback and collection both recompute `panel_ncc` in `panel-metrics.json`.
The check includes primary and secondary exterior plates with at least 0.09
square metres of 3D area, including steep skirts and vertical fairings. It
projects the outward skin onto the plate's dominant tangent plane and requires
512 sampled interior cells on a 64 × 64 grid. It excludes markings and removes
the fitted dependence on contact AO before comparing lightness and roughness
under reflection, quarter turns and translations up to three samples. Scores
above 0.80 fail publication. Inspect tiny parts separately in native views.

## Physical interpretation

The generated `surface-plan.json` records a pre-join frame/name/seed key,
bounds, crop, tint, value, roughness and phase. Explicit `part_id` wins.
Otherwise the semantic stem and bounds at 0.1 mm resolution identify the
part independently of Blender duplicate numbering. Pin a unique `part_id`
when a finish must survive geometry edits. Share only constant optical and buried swatches. The two
raster checks reject collisions at 4096 and 8192. Model coordinates are
+X forward, +Y port, +Z up. Meter the primary roughness distribution from
the standard close view, apply one monotonic curve to the whole finish,
then check the decoded result independently. Fit port-side stencils on the
topmost visible painted polygons with 40 mm of clearance. Leave Nimbus unmarked.

Wide contact uses 0.28 or 0.40 m. Near and inside probes use 35 mm. Retain
the 64-sample control, blend alternative visibility estimates and deepen
contact with the signed dihedral and relief. A stamp's height drives tangent
slopes with image Y reversed. Gate deposits by frame, face and receiver
distance. These are local projections, so inspect tight openings for overspray.
For new equipment select a physical contact, an accessible service lid and
a sheltered return. Place wear on walker bearings and feet or roof drains
and building plinths. Keep large silhouette changes in geometry.

## Publication

Review `story.json`, `layout.json`, `audit.json`, `panel-metrics.json`, the strip
sheet, and the matching clean, rear, turn and break slots. Compare preview
JPEGs generated by `python scripts/image-preview.py`. Check the 0°, 90° and
180° controls, power and cold separately. Browser mip generation and PMREM
differ from the native path. Use the game for final validation. Require zero
mirrored samples, emission leaks, buried visible samples and occupied albedo
or ORM texels with any absolute error above 64. Verify the grid, pins and
bore in all four projects before replacing any artwork.

```powershell
& $py -B scripts/vxm2_to_foundry.py $collection --preserve-body
if ($LASTEXITCODE) { throw 'Foundry promotion failed' }
# Use the fleet reference interpreter. Python 3.11 changes Walker04 GLB bytes.
& C:/Python314/python.exe -B scripts/foundry_fleet.py --verify --jobs 2
if ($LASTEXITCODE) { throw 'Fleet validation failed' }
```

Rebuild embedded packs before benchmarking. Keep a same-revision control,
the 200 FPS ceiling and worker counts fixed. Save the state hashes, timing
CSVs, selected look and camera alongside the evidence. A still cannot
establish frame pacing or a verified cold wreck.
