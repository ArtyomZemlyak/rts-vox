---
name: voxel-studio
description: Turn a prompt or concept image into an rts-vox scenario containing terrain, a rigid tracked unit, a static building, or destructible props. Use for generation, voxel import, and masked terrain revisions in this repository.
---

# Voxel Studio

Work from the repository root. Read `docs/19-asset-studio.md` for the recipe format and commands. Use `data/asset-studio/quarry.json` as a working example.

1. Pick a distinct asset id and a recipe under `out/asset-studio/`. Translate the user's prompt into the recipe. For generated units and buildings, use the multipass workflow below. For cuboid recipes, explicitly assign physical roles and materials. For supplied top-down height and material rasters use `raster-map`.
2. Keep the requested silhouette and physical role. Footprints need clear, level pads. A tracked body needs a connected core, engine, sensor, and fuel anchor. A building uses the static Base chassis. For a terrain edit with a protected area, keep the exact grid and use `patch-map` with a binary mask.
   For a large vehicle, use 200 mm cells when the default 100 mm cells cannot hold the full silhouette. Choose `finish` per cuboid for the visible materials and use `loadout` for an existing weapon preset. Validate the role on a scene with suitable targets and a clear driving lane.
   For detailed or kilometre-scale maps, prepare one orthographic elevation master and a registered material pass. Record the actual dimensions of the generated files. For additional detail passes, check alignment and height changes before mixing in local detail. Bake the resulting elevation and material IDs into a version 2 recipe as described in the guide. Keep the provider outputs, the bake inputs and the world-space sampling interval with the scene.
3. Compile with `python scripts/asset-studio.py build RECIPE --out SCENE`. Build the optimized checker once if it is missing. Resolve any placement, shape, or snapshot errors in the recipe and rerun. Keep the recipe and scene so the user can iterate.
4. Open the validated scene with `blast --range SCENE --skip-menu --realtime --view overview --fps-limit 200` when the user asks to see it in the game. For visual acceptance, use the current game build and inspect a native capture via `scripts/image-preview.py`. Return the scene, source recipe, and results actually verified.

## Generated bodies

Use the [grid example](../../data/asset-studio/raster-bodies/grid.md) and [recipe](../../data/asset-studio/raster-bodies/grid.json) for new units and buildings. Generate the artwork with the image generation tool. Keep guides, accepted PNGs and recipe together. Use the same dimensions through all passes. Work in 100 mm cells where the physical size permits.

1. For a new asset, run `python scripts/asset-studio.py grid-guide X Y Z --out blank.png` before generating the shape. Give ImageGen this exact template as the edit target. Request six flat orthographic blockouts in place. Fill unused cells with pure magenta. Use large ivory, graphite, steel and teal regions. Keep the 3 by 2 layout and common voxel pitch. The first row shows front, side facing right, top facing right. The second row shows rear, opposite profile facing left, underside facing right. Save the result as `blockout.png`.
2. Run `grid-guide X Y Z --blueprint blockout.png --out guide.png` and set `raster.blueprint`. For an existing three-view silhouette use `--sheet shape.png` and `raster.sheet` instead. This projects one connected volume into six registered views. Keep this volume fixed when iterating on materials.
3. Edit `guide.png` in ImageGen. Treat every guide square as a voxel. Preserve the magenta mask, all padding, stepped boundaries, contact patches and panel positions. Replace grid lines with flat materials, clean grouped details, a few half-cell markings, straight seams, unbroken tinted glass and sparse lights. Keep scale, trim endpoints and slope angles consistent across all views. Supply the entire 3:2 PNG as `raster.grid`. For an overlap error, send back the original guide and failed attempt with the affected panel named. Never rescale views independently.
4. For interiors define deck bounds and `raster.interior.grid`. Run `deck-guide RECIPE --out plans.png`. Edit the template inside the white outlines. Use solid black for air, white walls, orange machinery, cyan consoles, blue seats, gray storage, magenta outside. Keep aisles and a continuous machine footprint for the drive module. Preserve the square canvas.
5. Use `raster.paint.grid` with `paint.mask` for protected revisions. Verify unchanged occupancy and roles everywhere, plus unchanged voxel bytes and decoded `micro` records outside the mask. Editing the blockout or plans can change geometry.
6. Compile with `--inspect out/asset-studio/inspect.html`. Check the raw overlap before snapping, per-view finish differences and exposed sections. A perfect clipped silhouette alone says nothing about generation quality. Inspect the same front and rear native cameras across iterations. Check for stripes where views disagree, displaced lights and cropped trim. For in-game sections set `raster.cut` on a copy. Run the movement probe on a clear lane for tracked units. Report visible differences and limits of the physical chassis.

The [older recipe](../../data/asset-studio/raster-bodies/generation.md) remains available for separate `detail`, `reverse` and `interior.atlas` sheets.
