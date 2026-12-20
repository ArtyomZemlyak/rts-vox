## New units from scratch — image-unit (classic workflow and concept reference)

For a new unit, the model owns the shape. Do not start with a programmed solid, an
existing body, a hand-drawn mask, a box recipe, or generated guide geometry. The
first generation uses only a text brief. Keep original files and prompts. Choose
ImageGen or Nano Banana via an available authorized provider. Do not silently use
a local model or paid fallback.

1. Use [the sheet prompt](../../../data/asset-studio/image-units/kintsugi.txt) as a
   layout contract. Replace the subject, purpose and style. Require a square
   magenta 2×2 sheet with roof and side above, front and longitudinal cutaway
   below. Nose right except front. The fourth view must show air in magenta.
   Preview it. Reject mismatched objects, perspective, clipped views, text or
   disconnected designs. Regenerate the art when it fails.
2. Give the generator [the cell vocabulary](../../../data/asset-studio/image-units/blocks.txt)
   with the brief. Retain the concept as the visual target. Check one oblique
   view against the result at the same yaw and scale. Do not mix a perspective
   view into the orthographic intersection. If the opposite flank or underside
   matters, ask for a separate verification sheet and record any disagreement.
3. Request two registered edits from the same original. Save
   [discrete depth](../../../data/asset-studio/image-units/depth.txt) as
   `NAME-depth.png` and [colour and air plans](../../../data/asset-studio/image-units/layers.txt)
   as `NAME-cuts.png` beside `NAME.png` or `NAME.jpg`. Colour identifies material,
   solid black marks interior air and magenta is exterior. Preserve direction,
   spacing and the original footprint. Never paint missing evidence by hand.
   When one view hides another part or a fin gets extruded across the full
   body, request a registered width edit of the depth sheet. Save it as
   `NAME-width.png`. In the side panel, gray 0 to 255 represents centered
   thickness from zero to full width. Use this only for centered features.
   Check the opposite angle, section, and original silhouette after import.
   See [Solstice](../../../docs/voxel-studio/solstice.md) for a worked example.
   If floors read as solid blocks, request an additional edit of the four
   colour plans using [the room mask example](../../../data/asset-studio/era/atlas-v2-rooms.txt).
   Keep the same level order and footprint. Cyan marks air, white marks
   structure and magenta marks the exterior. Save as `NAME-rooms.png` for
   auto discovery or supply `--rooms` with the studio profile and colour cuts.
   Check the fit and clearances in `image_unit.rooms` and inspect the slices.
   See [the comparison](../../../docs/voxel-studio/rooms.md).
   To refine shape, compare a baseline with a registered second range pass
   from the original colour sheet. Use [the range example](../../../data/asset-studio/era/link-v2-range.txt)
   and adapt the object-specific paragraph to the source. Save as `NAME-range.png`.
   Use `--projection range` for reliable quantitative depth. For a square concept
   on magenta, try `--projection oblique --concept HERO.png --camera AZ EL 0 0 1000 1000`
   with measured angles and crop. Compare the unpainted volumes, depth
   conflicts, joint motion and destruction. The concept used in fitting
   cannot serve as independent verification. See [the control study](../../../docs/voxel-studio/projection.md).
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
   `cargo run -j 2 --profile sim-test --features foundry -p sim-cli --example studio-destruction -- out/<id>/scene.ron out/<id>-break`
   (include `--features foundry` whenever loading the resulting `.bin` snapshots into a Foundry-enabled `blast.exe` so `catalog_fingerprint()` matches, and pass a fresh non-existent output directory).
   For a fixture like Solstice that transfers an intact shaped remnant to
   debris within six ticks and leaves it undisturbed, append `--expect-transfer`.
   It compares the surviving cells against detached pieces through tick +180.
   For articulated imports run the same example separately with a new
   output directory and `--drive`. Check the moving snapshots in the native
   client for sliding feet, clipped arches and panels attached to a wheel.
   Inspect the live, breaking and settled snapshots in the native client.
   Preserve older profile replay and repaint-only workflows. See the
   [requirements audit](../../../docs/voxel-studio/audit.md) before changing defaults.
6. Deliver the validated scene, prompts, source sheets and report. This creates a
   playable range body with existing mechanics. Roster, production, original
   behaviour and custom joint layouts are separate integration work. Disclose that
   thickness, occluded faces and cavities are estimates. For other tasks and
   maintenance of existing models the older workflows below remain available.
