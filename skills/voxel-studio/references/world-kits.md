# World kits

Run from the repository root. Start with the [playable map workflow](../../../docs/voxel-studio/playable-map.md)
for physical RON authoring, survey fields, material candidates and bounded
native captures. Keep the kit and the survey in separate directories.

```powershell
python -B scripts/asset-studio.py world-build data/asset-studio/world/alpine-kit.json --out out/world/alpine --jobs 1
python -B -m unittest discover -s scripts -p test_world_kit.py
```

| Input | Meaning |
| --- | --- |
| `world_mm` | 100 mm per map cell, Y up, bounds exclude the maximum |
| `blocks_sha256` | Digest of ordered integer bounds and material IDs, including air cuts |
| `owners` | Explicit zero-based block indices by module. Air, duplicates and invalid indices fail |
| `mesh.bin` | WKM3, u16 byte count and UTF-8 name, f32 roughness and metallic, u8 surface and flags, u32 vertex count and 36-byte vertices with position, normal, UV and packed RGB. All multibyte fields are little-endian |
| `tiles/index.json` | Ordered source blocks in each 128 × 128 XZ tile, including air cuts |
| `inspection.html` | Offline list of bounds, physical materials and assigned owners |
| `owners.bin` | UTF-8 JSON with original ground level, blocks and module names |

For a new kit, copy the **recipe** and point `map` at a repository-relative RON.
Use [world_kit.py](../../../scripts/world_kit.py) to enumerate the ordered blocks.
Set `$map` to the new scene path. Review the indices before using this digest.

```powershell
python -B -c "import json,sys; from pathlib import Path; from hashlib import sha256; from scripts.world_kit import blocks; b=blocks(Path(sys.argv[1]).read_bytes()); print(len(b),sha256(json.dumps(b).encode()).hexdigest())" $map
```

Choose owner modules from `MATERIALS` excluding `NON_OWNER_MODULES`.
The pine family uses `pine`, `pine_mid` and `pine_far` for one authored owner.
Check bark, crown coverage, stump and exposed ground at the same root location.
For changes to the mesh library itself also check [WPK3 materials](../../../scripts/world_props_pack.py).

Use `proving-ground-v2-kit.json`, `quarries-kit.json`, `kamenets-kit.json`, `km-kit.json`, `ore-junction-kit.json`,
`wind-ridge-kit.json`, `basalt-rift-kit.json` or `caldera-kit.json` for the other
built-in battle maps.
Review the geometry digest whenever blocks change. Keep bridge piers, deck,
railings, hollow walls, hangars and roof steps separate. Assign authored trees
as one stem followed by three crown layers. Keep the four records together.
The compiler reads the staged package back before publishing the manifest last.
Add `--verify` to compare one and two workers when resources allow. For built-in changes copy the verified
`owners.bin` to the corresponding map's .bin and share one verified `mesh.bin`.
Run the parity test before rebuilding the renderer.

Pass the kit folder to `asset-studio.py survey-check --kit` and its
`manifest.json` to the client with `--world-kit`. Inspect the log for rejection.
The client can continue with built-ins. The runtime checks the ordered blocks
after height translation and menu edits.
Later blocks carve the earlier owners. Only intact parts in the detail window
can replace cells. Unresolved cuts and distant columns retain physical rendering.
A missing trunk, support or destroyed crown invalidates the living tree model.
Explicit empty forest regions suppress procedural planting. Check the same
opening, cast shadow and F3 view before and after a blast. Use V on a controllable
ally. On an empty map use a capture with `RTS_VOX_WORLD_CAMERA=x,y,z,tx,ty,tz,0`
in world cells. A positive final value selects orthographic height.
Clear this variable before a normal camera run.
