---
name: voxel-studio
description: Turn a prompt or concept image into an rts-vox scenario containing terrain, a rigid tracked unit, a static building, or destructible props. Use for generation, voxel import, and masked terrain revisions in this repository.
---

# Voxel Studio

Work from the repository root. Read `docs/19-asset-studio.md` for the recipe format and commands. Use `data/asset-studio/quarry.json` as a working example.

1. Pick a distinct asset id and a recipe under `out/asset-studio/`. Translate the user's prompt into the recipe. If an image would help, use the installed image generation tool for a concept or use the supplied reference. Translate the silhouette into integer cuboids and explicitly assign physical roles and materials. For supplied top-down height and material rasters use `raster-map`.
2. Keep the requested silhouette and physical role. Footprints need clear, level pads. A tracked body needs a connected core, engine, sensor, and fuel anchor. A building uses the static Base chassis. For a terrain edit with a protected area, keep the exact grid and use `patch-map` with a binary mask.
   For a large vehicle, use 200 mm cells when the default 100 mm cells cannot hold the full silhouette. Choose `finish` per cuboid for the visible materials and use `loadout` for an existing weapon preset. Validate the role on a scene with suitable targets and a clear driving lane.
   For detailed or kilometre-scale maps, prepare one orthographic elevation master and a registered material pass. Record the actual dimensions of the generated files. For additional detail passes, check alignment and height changes before mixing in local detail. Bake the resulting elevation and material IDs into a version 2 recipe as described in the guide. Keep the provider outputs, the bake inputs and the world-space sampling interval with the scene.
3. Compile with `python scripts/asset-studio.py build RECIPE --out SCENE`. Build the optimized checker once if it is missing. Resolve any placement, shape, or snapshot errors in the recipe and rerun. Keep the recipe and scene so the user can iterate.
4. Open the validated scene with `blast --range SCENE --skip-menu --realtime --view overview --fps-limit 200` when the user asks to see it in the game. For visual acceptance, use the current game build and inspect a native capture via `scripts/image-preview.py`. Return the scene, source recipe, and results actually verified.
