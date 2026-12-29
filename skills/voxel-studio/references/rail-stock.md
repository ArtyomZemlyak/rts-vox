# Production rolling stock

Use this path for `RailLoco`, `RailWagon`, `RailDeck` and `RailBorer`. It preserves
the physical volumes, movement and cargo simulation. Start from the
[production guide](../../../docs/voxel-studio/production-models.md), the
[actual frame constructors](../../../crates/voxel/src/unit/rail.rs) and their
[armour and running gear](../../../crates/voxel/src/unit/rail/stock.rs).

## Match the visual language

Inspect recent playable examples as well as the camera under which they ship.
Eclipse and Aegis show the division between continuous sloping plates, exposed
edges, recessed dark service channels and small signal lights. Commander, Spider
and Walker04 show how to split moving assemblies. Look up the relevant scripts
and log before choosing a silhouette. Compare one proposed shell with a playable
unit at matched camera angles and normalized widths before making the family.
Verify size against vehicles and rail clearances in the game.

Build roof and end silhouettes first. Leave negative space around couplings,
bogies, transfer arms, the hopper and tool drive. A large visible hinge must
bridge its load path. Group the small details into service zones. A rotating
head has fixed bearing supports, a drive and moving tools. Distinguish the
carrier, loader and passage through the hopper even from a gameplay camera.

## Sources and dimensions

* [rail_stock3d.py](../../../scripts/rail_stock3d.py) defines the four bodies
  plus one common two-axle bogie. Stations use dm along +X, height from the
  floor along +Y, and transverse Z relative to each lane centre. A bay is 60 dm
  long. Two adjacent lanes are 40 dm apart. Reuse the rail sockets from
  [coupler.rs](../../../crates/render/src/bin/blast/rail/coupler.rs).
* [rail_sculpt.py](../../../scripts/rail_sculpt.py) builds connected rings,
  milled panels, hard edge returns, UVs, normals, tangent signs, local ambient
  occlusion, team weights and motion groups. RSH1 stores 20 bytes per vertex
  at 0.5 mm resolution plus three little-endian 32-bit indices per triangle.
  A triangle belongs to one frame. Reserve groups 1 through 7 for the two ends,
  two internal joins, two side rails and interlane splice. Groups 8 through 12
  identify both fans, the rotary head and the two wheelsets.
* [rail_finish.py](../../../scripts/rail_finish.py) builds one deterministic
  atlas for the series. Use the same BC7 albedo, BC5 normal, linear ORM, burned
  ORM and QOI emission pipeline as the fleet. Preserve texture gutters through
  mips. Keep team weights separate from emissive glass. A material index is
  shared across sizes, so never use it alone to identify a mesh.
* [rolling.rs](../../../crates/render/src/model/series/rolling.rs) assembles
  8 locomotive widths, 8 × 4 platforms, one borer and one wagon. The widest
  two lane counts use 200 mm cells. Pivots supplied by the engine are in
  native cells. The output is in world dm. Wheel projection to the raised
  rail head happens after ownership is evaluated. Platform upper faces stop
  at 16 dm. Keep the live ore space clear above 16 dm between X 14 and 106
  and within 11 dm of the lane centre.

## Generate and verify

Use a repository Python environment with NumPy, SciPy, Pillow and the existing
[BC encoder](../../../scripts/aaa_bc.py) dependencies. Set `$bin` to the build
directory that contains the current `studio-volume` example. Keep the output
path under the current worktree. The encoder is the expensive step. Run it
only when the material sources change and use the active resource limits.

```powershell
$grid = 'out/rail-grid'
& "$bin/examples/studio-volume.exe" $grid RailLoco RailDeck RailWagon RailBorer
if ($LASTEXITCODE) { throw 'Volume export failed' }
# Rebuild the shared atlas only after material edits.
python -B scripts/rail_finish.py
# Generate all five registered modules and record hashes.
python -B scripts/rail_stock3d.py --grid $grid
python -B scripts/rail_stock3d.py --grid $grid --verify
python -B scripts/rail_review.py RailLoco --out out/rail
python -B scripts/rail_review.py RailLoco --reference data/asset-studio/foundry/EclipseT1/model.glb --out out/rail
```

The [manifest](../../../data/asset-studio/rail-pbr/manifest.json) records binary
hashes, grid hashes, occupied counts, triangle budgets and the maximum squared
cell offset of sampled supports on the four default templates. The exporter
checks the registered vertices against the volume before projecting wheels.
`--verify` compares regenerated geometry and the manifest with the committed
files. Regenerate the maps separately to test changes to the atlas generator.
The [projection tool](../../../scripts/rail_review.py) reads the packed meshes.
It generates `*.preview.jpg` sheets. Its optional comparison reads an embedded
Foundry GLB and samples the authoring maps under approximate lighting.

## Keep both halves of a fracture

The native witness and detached section paths render the same registered
surface. Never add an opaque stock body underneath it. Around a hit, split
triangles along the native cell planes and resolve supports on the immutable
original body. A lip or detail in free space can choose a nearby support within
eight fine or five coarse cells. Keep tie-breaking identical on the two sides.
A chip emits only its owners. A surviving panel cannot claim a lost neighbour.
Use the hull's internal bulkhead pass only where two original neighbours have
separated. Freeze affected moving parts into their registration pose while
other axles and drives continue. Inspect both the live hole and the chip.

```powershell
cargo test --locked --profile sim-test -p render -j 1 --lib --bin blast -- rail_shell --test-threads=1
cargo test --locked --profile sim-test -p render -j 1 --lib -- detached_rail_wheel --test-threads=1
```

Rebuild the actual client with its target features. Check F3, a through hole
against the sky, a loose wheel, a saved wreck and the optional ray view. Verify
loaded and empty cars on a curve, deck mounts, long and wide trains, couplers,
forward and reverse rolling, boring and pausing. Use the normal game and close
cameras. For PNG captures run `python -B scripts/image-preview.py <paths>` and
inspect the companion previews. Retain exact commands, baseline, frame IDs and
any gaps in the evidence.

## Fixed structures, couplers and visible loads

The client tracks the two opaque railway batches independently. The bed has
the same aggregate as the forward pass. Rail heads and webs select different
roughness and metalness from one image. Preserve the UV and vertex colours on
both. These batches are in world coordinates, so update the AABB when replacing
the contents of the mesh. Hiding the last section must remove the old bounds.

Use [the reflector registry](../../../crates/render/src/bin/blast/reflectors.rs)
for independent opaque geometry with no unit owner. Register the solid bed,
running surface and real fittings with `reflectors::Structure`. Keep guides,
selection, signal indicators and tunnel X-ray out of the ray scene. Wait for mesh
asset events before gathering a changed shape. Verify the first native dispatch
and the `RT_WATER structural meshes=` line. The geometry log alone does not
prove the light pass ran or that a particular light reached the receiver.

[Ore](../../../crates/render/src/bin/blast/rail/ore.rs) has a shared mesh and
one transform per visible load. Leave the cavity clear at local X ±46, Z ±11,
Y 16 through 30 in decimetres. Keep its origin at the bottom when changing
height. Read the published amount and the same interpolated pose as the wagon.
Hiding or emptying the wagon retires its visible load. Do not emit a second
cargo value, collision body or pile of recoverable material from the model.
