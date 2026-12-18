---
name: voxel-studio
description: Turn a prompt or concept image into an rts-vox scenario containing terrain, a rigid, wheeled, walking or wheel-legged unit, a static building, or destructible props. Use for generation, voxel import, and masked terrain revisions in this repository.
---

# Voxel Studio

Work from the repository root. Read `docs/19-asset-studio.md` for the recipe format and commands. Use `data/asset-studio/quarry.json` as a working example.

## Full-3D parametric Foundry fleet (default for `--features foundry`)

See [full-3D Foundry guide](../../docs/voxel-studio/full-3d.md) for the Russian reference. For the experimental 31-unit full-3D build (`--features foundry`, not yet pushed as the sole default build), Kimi-authored parametric volumes in `scripts/foundry/*.py` (22 modules) are the default authoring path. Common closed solids produce both the 3D surface mesh (`model.glb`, `model.vxm`) and the physical occupancy grid (`body.json`, `stats.json`) at integer pitch `mm >= 200` (default `200` mm, distinct from classic unit and terrain grids; no NeRF, no arbitrary skinning or mesh deformation). ImageGen and Nano Banana remain optional for concept or reference sheets (none were required or generated in this pass). The classic build and earlier `image-unit` / GLB workflows stay available as viable fallbacks.

- **Fleet scope and identity.** `REGISTRY` in `scripts/foundry_fleet.py` covers 31 fresh Kimi 3D `RangeUnitKind` models plus 2 extra `SkobaDrone` forms (`compact` and `cargo`, 33 compiled bodies across 22 `scripts/foundry` modules), preserving unit roles including support and recognizable silhouettes such as the 8-legged laser `Spider`, `Crawler`, `Meridian`, `Iris`, and `Fumarole`. All 3 `SkobaDrone` forms have exact `670` cells at `200` mm each. Registered kinds embed `data/asset-studio/foundry/catalog.in` and `<Kind>/body.json` at compile time via `crates/sim-core/src/foundry.rs` and guard snapshots with `catalog_fingerprint()`.
- **Authoring and strict checks.** Use `Model` and `Frame` from `scripts/foundry/form.py`: `core=(x, y, z, side)` auto-places role `2` (`CORE`) on `base` without straddling `split`; `segment(...)` creates motion frames (`parent` for kinematics, `carrier` for physical support, `pads`, `faces`, `hold`, `drive`); `Model.carry(child, parent)` rebinds carriers without cycles; `Model.leg(...)` registers articulated chains. Rest transforms require `rot=(0, 0, 0)` so `crates/sim-core/src/range_foundry_joints.rs` solves integer face (`6`), edge/corner (`20`), and single-voxel quantization-gap (`30`) contacts directly without baked socket tables. Validation checks `mm >= 200`, base connectivity, closed solids (`>= 4` faces), `barrels`, `VXM1`, and `SkobaDrone` `validate_form_set` (enforcing exact `670` solid cells across all 3 forms, matching `200` mm pitch, and no extra segments).
- **Adding a new kind.** Create or extend a module under `scripts/foundry/`, register the kind in `REGISTRY` in `scripts/foundry_fleet.py`, stage-compile to `--out` before copying into `data/asset-studio/foundry` or committing, verify artifacts and registry, and run focused unit and joint trials (avoid full-world tests). `--from-glb` supports read-only GLB ingestion (incompatible with `--registry-only`).
- **Staging, verification, sim-shots, capture, and packaging** (`--jobs` bounded to `1..3`, default occupancy `--threshold 0.18`):
  - Stage and verify:
    `python scripts/foundry_fleet.py Spider --out out/foundry-stage --jobs 2`,
    `python scripts/foundry_fleet.py --out out/foundry-stage --jobs 3`,
    `python scripts/foundry_fleet.py --out out/foundry-stage --verify`,
    `python scripts/foundry_fleet.py --out out/foundry-stage --registry-only --verify`.
  - Rust tests and sim-shots:
    `cargo test --locked --profile sim-test -j 2 --features foundry -p sim-core --lib`,
    `cargo run --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-joint-trials -- Spider list`,
    `cargo run --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-joint-trials -- ALL rep --powers 2450,4900,9800 --steps 40`.
  - Stock baseline before building Foundry (without `--features foundry`, needed for `Refit.html`):
    `cargo run --locked --profile sim-test -j 2 -p render --example studio-volume -- out/volumes-classic --fleet --joints`,
    `cargo build --release --locked -j 2 -p render --bin blast`,
    copy `target/release/blast.exe` to `D:/Classic/blast.exe`.
  - Foundry build, volume/joint export (BOTH `--fleet` and `--joints` required to generate `out/volumes-foundry/attachments.json`), 11 activation cases (`FOUNDRY_CATALOG`), `Parts.html` (pass `attachments.json` to `--bindings`, not old `assembly-stats.json`), mandatory `Refit.html` before packaging, optional gallery, and portable package (`--root` absolute without spaces, `ffmpeg` on `PATH`):
    `cargo build --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-assemblies`,
    `cargo build --release --locked -j 2 --features foundry -p render --bin blast`,
    `cargo run --locked --profile sim-test -j 2 --features foundry -p render --example studio-volume -- out/volumes-foundry --fleet --joints`,
    `python scripts/assembly_capture.py --foundry --root D:/ShowFoundry --sim target/sim-test/examples/studio-assemblies.exe --game target/release/blast.exe --resume`,
    `python scripts/assembly_films.py --manifest D:/ShowFoundry/manifest.json --frames D:/ShowFoundry/frames --out D:/ShowFoundry/video --reel`,
    `python scripts/assembly_replay.py --manifest D:/ShowFoundry/manifest.json --bindings out/volumes-foundry/attachments.json --out D:/ShowFoundry/Parts.html --embed`,
    `python scripts/assembly_compare.py --root D:/ShowFoundry --old D:/Classic/blast.exe --new target/release/blast.exe --grid out/volumes-classic --resume`,
    `python scripts/fleet_gallery.py --grid out/volumes-foundry --out D:/ShowFoundry/Gallery.html --foundry data/asset-studio/foundry`,
    `python scripts/fleet_release.py --binary target/release/blast.exe --foundry data/asset-studio/foundry --grid out/volumes-foundry --assemblies D:/ShowFoundry --out D:/ReleaseFoundry --zip`.

## New units from scratch — image-unit (classic workflow and concept reference)

For a new unit, the model owns the shape. Do not start with a programmed solid, an
existing body, a hand-drawn mask, a box recipe, or generated guide geometry. The
first generation uses only a text brief. Keep original files and prompts. Choose
ImageGen or Nano Banana via an available authorized provider. Do not silently use
a local model or paid fallback.

1. Use [the sheet prompt](../../data/asset-studio/image-units/kintsugi.txt) as a
   layout contract. Replace the subject, purpose and style. Require a square
   magenta 2×2 sheet with roof and side above, front and longitudinal cutaway
   below. Nose right except front. The fourth view must show air in magenta.
   Preview it. Reject mismatched objects, perspective, clipped views, text or
   disconnected designs. Regenerate the art when it fails.
2. Give the generator [the cell vocabulary](../../data/asset-studio/image-units/blocks.txt)
   with the brief. Retain the concept as the visual target. Check one oblique
   view against the result at the same yaw and scale. Do not mix a perspective
   view into the orthographic intersection. If the opposite flank or underside
   matters, ask for a separate verification sheet and record any disagreement.
3. Request two registered edits from the same original. Save
   [discrete depth](../../data/asset-studio/image-units/depth.txt) as
   `NAME-depth.png` and [colour and air plans](../../data/asset-studio/image-units/layers.txt)
   as `NAME-cuts.png` beside `NAME.png` or `NAME.jpg`. Colour identifies material,
   solid black marks interior air and magenta is exterior. Preserve direction,
   spacing and the original footprint. Never paint missing evidence by hand.
   When one view hides another part or a fin gets extruded across the full
   body, request a registered width edit of the depth sheet. Save it as
   `NAME-width.png`. In the side panel, gray 0 to 255 represents centered
   thickness from zero to full width. Use this only for centered features.
   Check the opposite angle, section, and original silhouette after import.
   See [Solstice](../../docs/voxel-studio/solstice.md) for a worked example.
   If floors read as solid blocks, request an additional edit of the four
   colour plans using [the room mask example](../../data/asset-studio/era/atlas-v2-rooms.txt).
   Keep the same level order and footprint. Cyan marks air, white marks
   structure and magenta marks the exterior. Save as `NAME-rooms.png` for
   auto discovery or supply `--rooms` with the studio profile and colour cuts.
   Check the fit and clearances in `image_unit.rooms` and inspect the slices.
   See [the comparison](../../docs/voxel-studio/rooms.md).
   To refine shape, compare a baseline with a registered second range pass
   from the original colour sheet. Use [the range example](../../data/asset-studio/era/link-v2-range.txt)
   and adapt the object-specific paragraph to the source. Save as `NAME-range.png`.
   Use `--projection range` for reliable quantitative depth. For a square concept
   on magenta, try `--projection oblique --concept HERO.png --camera AZ EL 0 0 1000 1000`
   with measured angles and crop. Compare the unpainted volumes, depth
   conflicts, joint motion and destruction. The concept used in fitting
   cannot serve as independent verification. See [the control study](../../docs/voxel-studio/projection.md).
4. Run `python scripts/asset-studio.py image-unit NAME.png --require-complete --out out/<id>`.
   Auto fits contour runs and discovers the companion sheets and writes an explicit studio recipe.
   Missing inputs stop the complete import. Omit --require-complete only for a labelled preview and request the missing edit. For
   nonstandard filenames use `--profile studio --fit-contours --depth D.png --layers C.png --voids C.png`. Add `--width W.png` when available.
   Inspect the source aspect ratios, silhouette overlap, shell, connectivity,
   amount removed by each pass, colour and shape counts in report.json.
   For four separate ground contacts, one per quadrant, try `--mobility Wheels`
   (outboard wheels), `Walk` (four legs with distinct feet) or `Hybrid`
   (a wheel at the end of each leg). For a Hybrid, keep a continuous patch of
   tread at ground level under each axle. Check the single-unit Tide fixture
   with studio-destruction --drive and --course in separate new directories.
   Require rolling on the flat, stepping across the ledge, then rolling again.
   Use `--max-edge` to cap the longest
   dimension in cells and `--cell-mm 100` or `--cell-mm 200` for the pitch.
   Keep the deck attached above the clear gap between the supports. Reject
   sheets with extra feet or floating panels. Preserve original JPEGs even
   when a generator mislabels the extension. Companions may be JPEG or PNG.
   Review the roof, both flanks, the underside, the longitudinal section and
   the plans at 12.5%, 37.5%, 62.5% and 87.5%. Reject incompatible passes.
   Compare against the same profile with one input removed at a time.
   Regenerate a failing pass from the original, keeping accepted inputs.
5. Keep the approved physical grid and render mesh together through damage,
   detached pieces, wrecks, save and restore. Verify a native capture and
   the checker, including gameplay roles and price on stock integration.
   Exercise the stock simulation through the destruction fixture using
   `cargo run -j 2 --profile sim-test -p sim-cli --example studio-destruction -- out/<id>/scene.ron out/<id>-break`.
   For a fixture like Solstice that transfers an intact shaped remnant to
   debris within six ticks and leaves it undisturbed, append `--expect-transfer`.
   It compares the surviving cells against detached pieces through tick +180.
   For articulated imports run the same example separately with a new
   output directory and `--drive`. Check the moving snapshots in the native
   client for sliding feet, clipped arches and panels attached to a wheel.
   Inspect the live, breaking and settled snapshots in the native client.
   Preserve older profile replay and repaint-only workflows. See the
   [requirements audit](../../docs/voxel-studio/audit.md) before changing defaults.
6. Deliver the validated scene, prompts, source sheets and report. This creates a
   playable range body with existing mechanics. Roster, production, original
   behaviour and custom joint layouts are separate integration work. Disclose that
   thickness, occluded faces and cavities are estimates. For other tasks and
   maintenance of existing models the older workflows below remain available.

## Detailed GLB with voxel physics in the main game

See [main build](../../docs/voxel-studio/fleet.md), [input format](../../docs/voxel-studio/glb.md) and [connected assemblies](../../docs/voxel-studio/assembly.md).
Choose the workflow per asset. Preserve auxiliary roles and gameplay ownership.

- For the three standalone drive classes, use the Studio import below. The
  production sources live in `data/asset-studio/fleet/{meridian,iris,fumarole}`.
  Keep the earlier, unarmed studies as controls. Inspect both team colours
  in a mixed scene. Set `asset.extras.studio.team_paint` for accents even on
  projected panels. Keep exposed cuts and tyres neutral. Maintain a single
  moving frame per solid, retain explicit joints through carving and check
  connectivity separately on each side of a moving bearing. Inspect the
  detached subtree with the contact report, then test F3/F4 and damage after
  save/load in the client. A gallery pose alone cannot validate a joint.
- For the existing 28 registered models, first export `studio-volume --fleet`.
  Edit the GLB with the reference surface, poses and registration intact.
  Recompile it through `stock_fleet.py --glb-in` and check for loose mounts
  and cross-frame attachment. Check the original paint, a real puncture,
  the resting wreck and its grid on both teams. The in-game hull, interiors and mechanics stay
  on the existing templates. Keep the two GLB profiles distinct.
- A whole-cell view must show the exact grid. Keep automatic rounding off.
  Use authored cuts where supported. The alternative sizes in
  [adaptive grid](../../docs/voxel-studio/adaptive-grid.md) are offline measurements.

Use this path when the task calls for a detailed polygon model with a separate
physical grid. Start with the completed mesh in metres. Keep the image prompts,
source and authorship clear. For example, ImageGen supplied the views for
[Meridian](../../docs/voxel-studio/meridian.md) and an asset script built the GLB
from measurements and authored parts. For a walking or articulated chassis,
see [the three-rig field trial](../../docs/voxel-studio/foundry.md). Its
Nano Banana passes supply outline, depth, cutaway, coloured panels and relief.
Keep original sheets and prompts. Register the views before measuring them.
The mechanical assemblies and joints are per-model code. Conversion into
occupied cells, ownership and fracture surfaces begins at the GLB.

1. Check the supported profile in `scripts/mesh_to_studio.py`. Each rigid node
   contains closed convex pieces in one rest frame. The converter needs the
   piece boundaries, role and finish metadata. A skinned mesh or arbitrary
   open triangle soup needs separate art preparation.
2. Run `python scripts/mesh_to_studio.py data/asset-studio/fleet/meridian/model.glb --mm 200 --out out/my-meridian`
   (pass `--assembly out/recipes/Meridian.json`, `auto` or `legacy`, or embed
   `asset.extras.studio.assembly` in the GLB for the named component graph below)
   and compare a finer grid where
   supported. The rover has a 100 mm control.
   Measure rover projections with `scripts/mesh_accuracy.py`. Use the independent
   `scripts/studio_silhouette.py` measurements in the other two bindings.
   Inspect real gaps and supported joint patches. Check the maximum owner
   distance and connected components per rigid group.
3. Pair each generated `scene.ron` with its own `model.vxp`. Start the main
   client with `--studio <directory> --view exposed --zoom 1.5 --realtime`. For
   multiple sources use `RTS_VOX_MODEL_PACK` and `RTS_VOX_MODEL=mesh`.
   F3 toggles voxel display, F4 changes the grid overlay. Check a moving
   damaged part and its detached fragment, then restore a save and repeat.
   Compare unpaused frame times with the same scene in both modes.
   The Windows player also accepts a semicolon-separated list of packs.
   Mixed scenes select a binding by the pristine shape and complete rig.
4. Exercise live rigs with `cargo run --locked --profile sim-test -j 2 -p sim-cli
   --example studio-convoy -- out/check --fleet`. Verify assembly ownership before
   and after damage and restoration. Run `scripts/fleet_part_contacts.py`
   after altering rigid mounts and compare both the silhouettes and first
   contacts with `scripts/fleet_depth.py` on the exported templates.
5. Regenerate the earlier demonstration with `scripts/meridian-review/fixtures.py`
   in a new output directory. Its two field rigs are generated by
   `scripts/field_studio.py`. Run the paired pre-impact, moving and post-impact
   fixtures through the real player. Compare the physical boundary and
   segmented parts on a stationary shot before assessing motion. Check
   empty space, upper/lower controls, the rotation of a local wound,
   conservation by source cell, and reloading after detachment. Include
   moving wrecks as well as stationary ones. See the field trial for the
   actual switch test, media and profiling commands.

### Connected component assembly graph

Author future Studio models with a detailed named connected component graph
alongside existing voxel physics, rigs, interiors, roles, weapons and 3D
surfaces. This graph encodes discrete rest-grid topology (named sub-parts,
finite face pins and parent sockets) without solving material stress, sheet
bending or arbitrary cracks across a solid plate. There is no mesh deformation.
Local punctures, fragmentation, contacts, gameplay rules and old maps stay on
the authoritative voxel grid. See
[connected assemblies](../../docs/voxel-studio/assembly.md) for the Russian
reference and the verified 5-frame `Meridian.json` recipe for
`data/asset-studio/fleet/meridian/model.glb` (save it to
`out/recipes/Meridian.json` or generate catalog recipes automatically with
`--recipes out/recipes`).

- **Name parts before concept generation.** Define meaningful, unique ASCII
  member names (`[a-zA-Z0-9._-]`, 1..64 chars) before generating concept views
  or GLB geometry so silhouettes, cutaways and node boundaries align with real
  subassemblies such as wheel `hub` and `rim`, tracked `bogie`, `tread` and
  `fairing`, rotating `crown` (`release_base: true`), articulated limb segments
  (`upper`, `lower`, `foot`) and clear spans such as factory roofs over an open
  hall (`L.wall`, `R.wall`, `roof`).
- **Physically aligned parts and finite face mounts.** Recipes classify existing
  occupied rest-grid cells via non-overlapping half-open local cuboids
  `[x0, y0, z0, x1, y1, z1]` without adding geometry. Remaining cells in each
  frame belong to `base`. Every child frame (`frame > 0`) requires a finite
  `socket` attached to its real parent frame across face-adjacent occupied cells
  at matching `mm` (Manhattan distance 1, shared corners never count). Internal
  `links` pick finite pin patches only on real shared faces.
- **Explicit recipe, auto and legacy modes.** Supply an explicit artist JSON
  recipe via `--assembly out/recipes/Meridian.json` or GLB
  `asset.extras.studio.assembly` rather than relying on `--assembly auto`, which
  only builds a minimal moving skeleton and rejects static single-frame bodies.
  Use `--assembly legacy` to disable the assembly graph and keep legacy packing
  and voxel-only fracture. New public Studio models with a jointed assembly
  graph require an integer pitch `>= 200` mm (default `200` mm). Stock archive
  dumps from `studio-volume --fleet` preserve their historical physical pitches
  when baked with `scripts/assembly_bake.py`.
- **Catalog hash, drive and scope boundaries.** When neither `--assembly` nor
  `asset.extras.studio.assembly` is given at `mm >= 200` on a multi-frame or
  rotating rig, `scripts/mesh_to_studio.py` compares `sha256(model.vxp)` against
  `pack_sha256` in `data/asset-studio/fleet/{meridian,iris,fumarole}/binding.json`
  and reuses the `scripts/assembly_catalog.py` recipe only on an exact hash
  match (never by filename). New or edited rigs fall back to `auto`. Optional
  `drive` members (up to 8 per unit) feed existing mobility thresholds
  `gear_section_pct` and `required_gears_pct` in `data/unit-integrity.ron`.
  `data/asset-studio/assemblies/response.ron` configures ejection energy only.
  In the classic pipeline (without `--features foundry`),
  `scripts/assembly_catalog.py` and `data/asset-studio/assemblies/fleet.ron`
  define the assembly graph for all 31 classic registered `RangeUnitKind`
  types when stock layouts opt in via `RangeLayout` `linked_parts: true`
  (older maps without that flag keep legacy behavior). Under
  `--features foundry`, all 31 fresh Foundry `RangeUnitKind` models plus 2
  extra `SkobaDrone` forms (`compact` and `cargo`) default to linked parts
  (`linked_parts: false` opts back out). Custom Studio scenes store validated
  `RangeBody.assembly`, which Rust rechecks for `mm`, occupancy `shape` hash,
  parent pose, real face contact and connectivity.
- **Verification commands.** Verify visibility (`model.vxp`) against physics in
  the native client under real combat damage, detachment, repair and save/load
  (`F3` toggles voxel display, `F4` changes the grid overlay, inspect PNG
  captures with `python scripts/image-preview.py`).
  - **Import and pack (active and legacy).**
    `python scripts/mesh_to_studio.py data/asset-studio/fleet/meridian/model.glb --mm 200 --out out/my-meridian --fleet --assembly out/recipes/Meridian.json`,
    `python scripts/fleet_import.py data/asset-studio/fleet/meridian/model.glb --mm 200 --assembly out/recipes/Meridian.json --build-only`,
    `python scripts/mesh_to_studio.py data/asset-studio/fleet/iris/model.glb --mm 200 --out out/my-iris-auto --fleet --assembly auto`
    and
    `python scripts/mesh_to_studio.py data/asset-studio/fleet/iris/model.glb --mm 200 --out out/my-iris-legacy --fleet --assembly legacy`.
  - **Stock catalog bake and tests.**
    `cargo run --locked --profile sim-test -j 2 -p render --example studio-volume -- out/volumes --fleet`,
    `python scripts/assembly_bake.py --volumes out/volumes --out out/assemblies/fleet.ron --stats out/assembly-stats.json --recipes out/recipes`
    (shipped catalog at `data/asset-studio/assemblies/fleet.ron`) and
    `cargo test --locked --profile sim-test -j 2 -p sim-core --lib -- blast::assembly::tests`.
  - **Capture binaries, films and browser inspection.**
    `cargo build --locked --profile sim-test -j 2 -p sim-cli --example studio-assemblies`,
    `cargo build --release --locked -j 2 -p render --bin blast`,
    `python scripts/assembly_capture.py --root D:/Show --sim target/sim-test/examples/studio-assemblies.exe --game target/release/blast.exe --resume`
    (`--root` must be an absolute path without spaces, add `--foundry` for the
    11 Foundry activation cases with `--features foundry` binaries, add `--only`
    to filter by case id),
    `python scripts/assembly_films.py --manifest D:/Show/manifest.json --frames D:/Show/frames --out D:/Show/video --reel`
    and
    `python scripts/assembly_replay.py --manifest D:/Show/manifest.json --bindings out/assembly-stats.json --out D:/Show/Parts.html --embed`
    (optional `--no-video`, uses `scripts/assembly-replay.html`; for Foundry
    use `--bindings out/volumes-foundry/attachments.json` from
    `studio-volume -- out/volumes-foundry --fleet --joints` and run
    `assembly_compare.py` for `Refit.html` before `fleet_release.py`).

## Other assets and existing recipes

For a new design in those workflows, search the [local style cards](../../data/asset-studio/styles.md) with `python scripts/asset-studio.py styles "VISUAL CLUES" --json`. Use a few concrete shape, surface, lighting or motion cues. Inspect the preview and the indicated source function. Transfer the chosen technique to the new subject. Record the original inputs and compare alternatives at the same camera and scale. For a from-scratch stock redesign, use the [two tower studies](../../data/asset-studio/turrets/README.md) as an example. Keep the simulation authoritative, verify the visual attachment across moving sections and disclose any difference in outlines.

1. Pick a distinct asset id and a recipe under `out/asset-studio/`. Translate the user's prompt into the recipe. For existing unit recipes and buildings, use the multipass workflow below. For cuboid recipes, explicitly assign physical roles and materials. For supplied top-down height and material rasters use `raster-map`.
2. Keep the requested silhouette and physical role. Footprints need clear, level pads. A tracked body needs a connected core, engine, sensor, and fuel anchor. A building uses the static Base chassis. For a terrain edit with a protected area, keep the exact grid and use `patch-map` with a binary mask.
   For a large vehicle, use 200 mm cells when the default 100 mm cells cannot hold the full silhouette. Choose `finish` per cuboid for the visible materials and use `loadout` for an existing weapon preset. Validate the role on a scene with suitable targets and a clear driving lane.
   For detailed or kilometre-scale maps, prepare one orthographic elevation master and a registered material pass. Record the actual dimensions of the generated files. For additional detail passes, check alignment and height changes before mixing in local detail. Bake the resulting elevation and material IDs into a version 2 recipe as described in the guide. Keep the provider outputs, the bake inputs and the world-space sampling interval with the scene.
3. Compile with `python scripts/asset-studio.py build RECIPE --out SCENE`. Build the optimized checker once if it is missing. Resolve any placement, shape, or snapshot errors in the recipe and rerun. Keep the recipe and scene so the user can iterate.
4. Open the validated scene with `blast --range SCENE --skip-menu --realtime --view overview --fps-limit 200` when the user asks to see it in the game. For visual acceptance, use the current game build and inspect a native capture via `scripts/image-preview.py`. Return the scene, source recipe, and results actually verified.

## Legacy bodies and buildings with a staged recipe

Use the [Eclipse comparisons](../../data/asset-studio/eclipse/index.html) and [recipe](../../data/asset-studio/eclipse/eclipse.json) for the workflow. Choose a shape method for the subject. Generate distinct original silhouettes in one study sheet, inspect previews at game scale and retain a short reason for the choice. Record the selected style, dimensions, protected openings, room bounds and source images. Keep the approved baseline separate.

1. For a solid body use `raster.blueprint` with `grid`. When hidden air, tapered supports or a hollow ring matter, specify `sections` with `grid` instead. Set rough XZ envelopes, layer heights and protected `air` in cells. Ask the image model to refine those masks. Use symmetry only along intended axes.
2. Run `python scripts/asset-studio.py studio RECIPE --out FRESH_DIRECTORY`. Read `report.json`. On `needs_art`, review the guide via `scripts/image-preview.py`, use the listed input images in order with ImageGen, add the chosen style study when useful and keep the exact final prompt. Save the original PNG under `target` relative to the recipe. Repeat in a new output directory. The CLI has no network step. Use another cloud provider only when available and authorized.
3. Inspect the actual shell before colouring. Add depth or normals only to test a specific visible improvement. Use separate deck panels for rooms and `wrap` for repeating bands across occluded or curved surfaces. Check angles, seams, individual lights, room equipment and open passages. When geometry changes, recheck all registered sheets. Keep an earlier pass if extra processing damages the silhouette or style.
4. On `validated`, review overlap and section adjustments, inspect slices in `inspect.html` and compare `scene.ron` variants in the native client at matched near and gameplay distances. A finish-only variant must preserve occupancy and role hashes. Test movement separately for mobile bodies. Save sources, prompts, checks and selected frames. Report remaining defects and distinguish a standalone scene from a roster replacement.

## Planar voxel styling

The [faceted studies](../../data/asset-studio/facets/README.md) include source art, before/after cameras and three playable layouts. Start with a grid-native silhouette. Reserve square landings, air gaps and one-cell fittings. For an inclined panel, repeat equal treads of one to four cells with a single rise. Ask ImageGen for stepped masks, broad unlit paint fields and one characteristic motif per subject. Review a small silhouette before adding accents. Keep a distinct marking for team colour.

* A signed edge cut in [Stvor](../../data/asset-studio/stvor/stvor-facets.json) removes actual cells before projection. Use it only when the design allows changed occupancy. For a painted cuboid, `studio` stages the assembled guide and then the missing isolated groups. Reuse an existing atlas only if it passes registration against the new geometry.
* For simple section profiles try `facets: true` without `smooth`. Keep complex profiles unchanged when a fit would damage a recess or opening. [Eclipse](../../data/asset-studio/eclipse/eclipse-facets.json) uses independent profiles, a square wall projection and a separate team swatch. Check both occupancy and role hashes after changing trim.
* Use [stock and instance placements](../../data/asset-studio/facets.json) to compare physical scale. For a field check, [reuse a local window of a baked map](../../data/asset-studio/field.json). Coordinates in the window are sample indices, placement coordinates are local decimetres. Inspect the entire footprint and clearance on the ground. On a small grade try `studio RECIPE --fit-ground 1 --out DIR`. The placement checker measures the minimum vertical correction per instance in decimetres and rechecks the combined scene. Review `lift_dm` and visible ground contact. Reposition a vehicle if terrain is too steep. See the [quarry shift](../../data/asset-studio/shift.json).
* Return an edited terrain window with `patch-map BASE CROP MASK --origin X Z --out DIR`. Read the sample origin from the window report. Match mask dimensions to the crop. Inspect `boundary.added_over_cell` and `boundary.steepest_pair` in `patch.json`, then validate the resulting recipe with `studio`. Keep deliberate ledges when warranted by the design.
* A version 2 map accepts `studio RECIPE --window X Z N --out FRESH_DIRECTORY`. Inspect the relief and step heat map with `scripts/image-preview.py`. Respect original spacing. Use the full map for final simulation validation. Keep zones, roads and level pads protected. Compare pre/post heights and materials outside a patch.

## Refinish a recipe with cuboid parts

For an existing authored unit or building with `parts`, follow [Stvor](../../data/asset-studio/stvor/README.md). Keep the original cuboids and roles. Use `python scripts/asset-studio.py paint-guide RECIPE --asset ID --out guide.png` to project their actual first visible surfaces. Edit the six views in place with ImageGen. Keep magenta, pitch, outlines, gaps and alignment. Save the art separately and add `paint.grid` with its relative PNG path.

For small or obscured assemblies add disjoint `paint.groups` with `grid` and zero-based `parts`. Export each guide with `--group N` and request a dedicated material pass. Apply `mirror_z` only to an exact reflected copy. For a continuous row of repeated hubs give `rollers` a `count` and a `height` in cells. Verify the side and end views independently. Rebuild with `--inspect FILE.html`, compare occupancy and roles, and capture matching in-game views. Keep the guides and accepted art with the recipe.

## Refinish an existing unit

If the user wants a visual upgrade of an existing stock unit, start with its actual template. Read the [T1 example](../../data/asset-studio/tank-t1/README.md). Preserve its simulation body, movement, attachments and team identity.

For the [Nautilus crawler](../../data/asset-studio/crawler/nautilus/README.md), rebuild the registered shell with `scripts/asset-studio-crawler.py`. The client reads `surface.bin` and `tiles.txt`. The crawler masks below illustrate the retired paint workflow. For the [KIL factory](../../data/asset-studio/kil/README.md), export all four tiers and project the T1 livery with `scripts/asset-studio-kil.py`.

1. Run `python scripts/asset-studio-skin.py --unit Tank --guide out/t1/guide.png` with the requested stock kind. For an existing skin include `--base path/to/paint.bin` to project the current paint into the next guide.
2. Use ImageGen to edit this six-view guide in place. Preserve each silhouette, common pitch, gaps, magenta and view alignment. Request flat albedo, clear clusters and a readable team-colour region in dark petrol blue. Keep seams and repeats aligned to the physical panels.
3. Run `python scripts/asset-studio-skin.py --unit Tank --art out/t1/art.png --out out/t1/new.bin`. To edit only named volumes, supply the existing `--base` and repeat `--layer N` for each one. Zero is the root body. Check unchanged records elsewhere. Reject poor overlap and rerun the art pass on the same guide.
4. Inspect the result with `--base out/t1/new.bin --guide out/t1/fitted.png`. Register the accepted file in `crates/render/src/model/paint.rs` for that kind and rebuild. Verify matched camera views for both teams and check exterior ownership, damage, template sharing and mesh cost. Keep the guide, ImageGen art and comparison with the asset. Stock painting preserves the physical body. Registered root paints also select fitted planar rendering. Check the unpainted baseline and any detached pieces.

Use `--review FRESH_DIRECTORY` alongside `--out` for serialized record counts, source hashes and aligned projections. For a registered local edit use [a face mask](../../data/asset-studio/tank-t1/facets/mask.json) and `--base`. Only opt into `--ivory` for exposed ivory armour. To enlarge a small repeated feature within one volume use [an isolated box mask](../../data/asset-studio/crawler/tracks.json) in both guide and bake commands. Check visible directions, finishes and reflected quadrant order. Retain the previous binary if any protected record changes.

Combine disjoint local face passes in a [mask recipe](../../data/asset-studio/crawler/recipe.json). Run `--unit Crawler --recipe data/asset-studio/crawler/recipe.json --ivory --guides FRESH_DIRECTORY` on the skin script. Edit each guide independently. Replace `--guides FRESH_DIRECTORY` with `--out PAINT.bin --review FRESH_DIRECTORY` and check per-pass counts. Distinct masks can address the same layer if their selected faces never intersect.

Use `studio RECIPE --cut ID z 32 --out FRESH_DIRECTORY` to test an interior in the engine. A cut reassigns core seats and removes cells from that diagnostic copy. Use the complete recipe for gameplay. If a horizontal cut separates support piers, inspect a vertical cut or the unmodified layers in `inspect.html`.

### Articulated and repeated parts

For walkers and overlapping panels, follow the [Strider example](../../data/asset-studio/strider/README.md). Run `python scripts/asset-studio-skin.py --unit Strider --inventory` to see identical shells and the paintable faces visible in the rest pose. Inspect the template before selecting the groups.

1. Make separate guides for the body, one copy of each moving part and the angled panels. Use `--recipe path/to/recipe.json --guides out/walk/templates` for all templates before generating artwork. For a single guide, repeat `--part N` to stack parts in local coordinates. Preserve that order for the ImageGen passes and bake. Match graphics across all four long faces of a limb. Keep joints free of marks that only line up in a single pose.
2. Use a [JSON recipe](../../data/asset-studio/strider/recipe.json) with disjoint target groups. Use `repeat_matching` only if all matching shells should share artwork. Use `bridge_to_root` only on verified fixed panels intersecting the root. Rebuild the recipe when changing these panels. Run `python scripts/asset-studio-skin.py --unit Strider --recipe data/asset-studio/strider/recipe.json --out out/walk/paint.bin` and inspect a fitted guide.
3. Compare both sides and the same route before and after the edit. Check the inside of a raised leg, repeated bands, edge continuity and team identity. Check that the player and ordinary unit render paths agree. Record any breaks or extra mesh cost.

## Cloud passes for generated bodies

Use the [relay workflow](../../data/asset-studio/raster-bodies/normals.md). Generate art in the cloud. Keep geometry assembly, sampling and validation deterministic. Do not install local inference models for this workflow.

1. For a registered raster recipe run `python scripts/asset-studio.py cloud-pass RECIPE --asset ID --channel normal --provider imagegen --out JOB`. Use a new folder per attempt. Select `grid` for colour on the locked shape, `depth` for recesses, then optionally `normal` for broad bevels. For a custom prompt pass `--prompt-file FILE`. Preserve the layout, palette contract and camera axes. Compare the same camera before accepting physical edits.
2. With ImageGen, send the reference PNGs in the order printed by the tool and the exact text of prompt.txt. For an authorized Gemini Apps edit use `--provider gemini`, send only those inputs to Nano Banana and get the original download. For an explicitly delegated Antigravity run use `--provider antigravity --run-agy` once. The CLI must be signed in. Omit `--run-agy` to just prepare the job. Keep existing service permissions. Do not infer success from available quota, retry charges or use paid API credentials. If a provider rejects the task, preserve its request, disclose the error and use a separate job for any permitted fallback.
3. Save the original image, then run `python scripts/asset-studio.py cloud-build RECIPE JOB RESPONSE --out VARIANT` with the optimized checker. Use the resulting recipe.json as the next pass input. Verify the raw overlap and applied depth by side, including “Только фаски” in inspect.html. A normal map estimates local orientation only. Use explicit decks for interiors. Preserve the baseline if a pass gives no useful change.

## Generated bodies

Use the [grid example](../../data/asset-studio/raster-bodies/grid.md) and [recipe](../../data/asset-studio/raster-bodies/grid.json) for new units and buildings. Generate the artwork with the image generation tool. Keep guides, accepted PNGs and recipe together. Use the same dimensions through all passes. Work in 100 mm cells where the physical size permits.

1. For a new asset, run `python scripts/asset-studio.py grid-guide X Y Z --out blank.png` before generating the shape. Give ImageGen this exact template as the edit target. Request six flat orthographic blockouts in place. Fill unused cells with pure magenta. Use large ivory, graphite, steel and teal regions. Keep the 3 by 2 layout and common voxel pitch. The first row shows front, side facing right, top facing right. The second row shows rear, opposite profile facing left, underside facing right. Save the result as `blockout.png`.
2. Run `grid-guide X Y Z --blueprint blockout.png --out guide.png` and set `raster.blueprint`. For an existing three-view silhouette use `--sheet shape.png` and `raster.sheet` instead. This projects one connected volume into six registered views. Keep this volume fixed when iterating on materials.
3. Edit `guide.png` in ImageGen. Treat every guide square as a voxel. Preserve the magenta mask, all padding, stepped boundaries, contact patches and panel positions. Replace grid lines with flat materials, clean grouped details, a few half-cell markings, straight seams, unbroken tinted glass and sparse lights. Keep scale, trim endpoints and slope angles consistent across all views. Supply the entire 3:2 PNG as `raster.grid`. For an overlap error, send back the original guide and failed attempt with the affected panel named. Never rescale views independently.
4. For high-detail bodies, add the [depth pass](../../data/asset-studio/raster-bodies/depth.md). Edit the accepted colour sheet in ImageGen. Preserve all six views and the magenta mask. Ask for flat white surfaces with only the intended recesses in grey. White leaves the exterior flush, #aaaaaa removes one layer, #555555 two, black three. Keep glazing, lights, thin corners and underside white. Use the resulting PNG as `raster.depth`. Inspect the applied depth by side, compare with the colour-only build from the same camera and check ground contacts, silhouettes, interior clearance and functional nodes. Changing depth rebuilds the physical volume.
   For repeated discs, plan one evenly spaced horizontal row on the guide before the colour pass. Request equal radii, one compact white hub per disc surrounded by an unbroken grey ring in the depth sheet, and matching blade counts and angles across passes. Follow the [radial example](../../data/asset-studio/raster-bodies/radial.md). Set `raster.radial` with `view`, `count` and `radius` in cells. Use `paired` for opposite sides or `seat` for flat roof pads. Inspect the logged centres and fold counts. Compare both source and fitted panels, actual recesses and neighbouring trim. The depth sheet controls blade geometry. Regenerate if the fit erases unique markings or the seating shift distorts nearby features.
5. For interiors define deck bounds and `raster.interior.grid`. Run `deck-guide RECIPE --out plans.png`. Edit the template inside the white outlines. Use solid black for air, white walls, orange machinery, cyan consoles, blue seats, gray storage, magenta outside. Keep aisles and a continuous machine footprint for the drive module. Preserve the square canvas.
6. Use `raster.paint.grid` with `paint.mask` for protected revisions. Verify unchanged occupancy and roles everywhere, plus unchanged voxel bytes and decoded `micro` records outside the mask. Editing the blockout or plans can change geometry.
7. Compile with `--inspect out/asset-studio/inspect.html`. Check the raw overlap before snapping, per-view finish differences and exposed sections. A perfect clipped silhouette alone says nothing about generation quality. Inspect the same front and rear native cameras across iterations. Check for stripes where views disagree, displaced lights and cropped trim. For in-game sections set `raster.cut` on a copy. Run the movement probe on a clear lane for tracked units. Report visible differences and limits of the physical chassis.

The [older recipe](../../data/asset-studio/raster-bodies/generation.md) remains available for separate `detail`, `reverse` and `interior.atlas` sheets.
