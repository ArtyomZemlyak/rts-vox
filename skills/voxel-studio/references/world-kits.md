# World kits

Run from the repository root.

```powershell
python -B scripts/asset-studio.py world-build data/asset-studio/world/alpine-kit.json --out out/world/alpine --jobs 2 --verify
& "$env:CARGO_TARGET_DIR/sim-test/blast.exe" --scene out/world/alpine/scene.ron --world-kit out/world/alpine/manifest.json --look golden
python -B -m unittest discover -s scripts -p test_world_kit.py
```

| Input | Meaning |
| --- | --- |
| `world_mm` | 100 mm per map cell, Y up, bounds exclude the maximum |
| `blocks_sha256` | Digest of ordered integer bounds and material IDs, including air cuts |
| `owners` | Explicit zero-based block indices by module. Air, duplicates and invalid indices fail |
| `mesh.bin` | WKM2, 16-byte name, three little-endian f32 PBR factors, u32 vertex count, 36-byte vertices with position, normal, UV and packed RGB |
| `tiles/index.json` | Ordered source blocks in each 128 × 128 XZ tile, including air cuts |
| `inspection.html` | Offline list of bounds, physical materials and assigned owners |
| `owners.bin` | UTF-8 JSON with original ground level, blocks and module names |

Use `quarries-kit.json`, `kamenets-kit.json`, `km-kit.json`, `ore-junction-kit.json`,
`wind-ridge-kit.json`, `basalt-rift-kit.json` or `caldera-kit.json` for the other
built-in battle maps.
Review the geometry digest whenever blocks change. Keep bridge piers, deck,
railings, hollow walls, hangars and roof steps separate. Assign authored trees
as one stem followed by three crown layers. Keep the four records together.
The compiler checks both job counts and reads the staged package back before
publishing the manifest last. For built-in changes copy the verified
`owners.bin` to the corresponding map's .bin and share one verified `mesh.bin`.
Run the parity test before rebuilding the renderer.

The runtime checks the ordered blocks after height translation and menu edits.
Later blocks carve the earlier owners. Only intact parts in the detail window
can replace cells. Unresolved cuts and distant columns retain physical rendering.
A missing trunk, support or destroyed crown invalidates the living tree model.
Explicit empty forest regions suppress procedural planting. Check the same
opening, cast shadow and F3 view before and after a blast. Use V on a controllable
ally. On an empty map use a capture with `RTS_VOX_WORLD_CAMERA=x,y,z,tx,ty,tz,0`
in world cells. A positive final value selects orthographic height.
Clear this variable before a normal camera run.
