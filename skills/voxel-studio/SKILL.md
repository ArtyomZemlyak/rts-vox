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

Use the [worked example](../../data/asset-studio/raster-bodies/generation.md) and its recipe. Keep the actual generated PNGs beside the recipe. Use the image generation tool for the art. When the user requests high detail, complete all four art passes and examine the compiled result.

1. Generate a clean three-view silhouette sheet for `raster.sheet`. Keep a pure magenta gutter around each view. Front, side and top are orthographic. Point the nose right in both side and top. Use the smallest supported cell (100 mm) that fits the requested physical dimensions.
2. Edit the shape sheet into a registered `raster.detail` sheet. Specify distinct ceramic panel clusters, mechanical recesses, copper pipes, tinted glazing and sparse luminous controls. Size details for the final cell count. Keep the three silhouettes aligned. Regenerate on overlap or connectivity errors.
3. Pass the detailed sheet to the generator for `raster.reverse`. Request rear, opposite profile with the nose left, and underside with the nose right. Inspect the rear as well as the front in the finished model.
4. Generate a 2×2 overhead floor-plan atlas for `raster.interior` using the detailed sheets as references. Encode black air, white walls, orange machinery, cyan consoles, blue seats, gray storage, magenta outside. Fit each deck into the usable volume and preserve shell clearance. Use the plan for actual fixtures and voids. Confirm that the drive module fits inside machinery.
5. For a protected revision, edit the existing art, supply the replacement via `raster.paint.sheet` and optionally `paint.reverse`, and constrain `paint.mask`. Compare before and after voxel bytes outside the mask and all roles everywhere. Changing `detail` or `interior` rebuilds geometry and can reposition functional nodes.
6. Build with `--inspect out/asset-studio/inspect.html` to deliver an offline rotating section view. For in-game section shots use a separate recipe and scene with `raster.cut` set just below the next level. Check the original full body in the game and run the movement probe on a clear lane for tracked units. Report any limits of the physical chassis and visible differences between generated artwork and final voxels.
