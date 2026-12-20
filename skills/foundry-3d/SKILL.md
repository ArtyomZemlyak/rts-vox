---
name: foundry-3d
description: Author, verify, capture, and package parametric 3D Foundry VXM1 fleet models (scripts/foundry/*.py -> model.glb, model.vxm, body.json) for rts-vox. Use for the registered catalog, kinematic segments, articulated legs, and SkobaDrone form sets.
---

# Foundry 3D (`VXM1` Parametric Fleet)

Child skill of [`voxel-studio`](../voxel-studio/SKILL.md). Use this pipeline for the registered parametric 3D fleet (`--features foundry`, default in modern 3D builds) where one closed-solid Python script produces both the `VXM1` faceted surface mesh (`model.glb`, `model.vxm`) and the integer-pitch physical occupancy grid (`body.json`, `stats.json`).

For ultra-detailed smooth/organic meshes with 2K baked PBR textures (`albedo`, `normal`, `ORM`, `emissive` + HDR Bloom), use [`aaa-3d-pbr`](../aaa-3d-pbr/SKILL.md) (`VXM2`) instead. For classic voxel/image-unit/terrain workflows, see [`voxel-studio`](../voxel-studio/SKILL.md).

See also [full-3D Foundry guide](../../docs/voxel-studio/full-3d.md) (Russian reference).

## Scope & Engine Contract

- **Registry.** Derive counts from the current revision, including Skoba forms. A Studio VXM2 directory has no automatic fleet registration.

```powershell
git rev-parse HEAD
python -B -c "import sys; sys.path.insert(0,'scripts'); import foundry_fleet as f; print(len(f.CANONICAL_KINDS), sum(len(f.KIND_FORMS.get(k, (None,))) for k in f.CANONICAL_KINDS), len(f.REGISTRY))"
```

The output gives kinds, compiled bodies and modules in that order.
- **Compile-time embedding:** Registered kinds embed `data/asset-studio/foundry/catalog.in` and `<Kind>/body.json` via `crates/sim-core/src/foundry.rs` and guard snapshots with `catalog_fingerprint()`.
- **Integer pitch.** The Foundry fleet requires `mm >= 200`. Studio VXM2 v1 accepts 100 or 200 mm. Keep rigid motion and joint metadata.
- **Strict authoring API (`scripts/foundry/form.py`):**
  - `Model` and `Frame`: `core=(x, y, z, side)` auto-places role `2` (`CORE`) on `base` without straddling `split`.
  - `segment(...)`: creates motion frames (`parent` for kinematics, `carrier` for physical support, `pads`, `faces`, `hold`, `drive`).
  - `Model.carry(child, parent)`: rebinds carriers without cycles.
  - `Model.leg(...)`: registers articulated multi-leg chains (4+ legs, e.g., 8-legged `Spider`).
  - Rest transforms require `rot=(0, 0, 0)` so `crates/sim-core/src/range_foundry_joints.rs` solves integer face (`6`), edge/corner (`20`), and single-voxel quantization-gap (`30`) contacts directly.
  - `SkobaDrone` `validate_form_set` enforces exact `670` solid cells across all 3 forms at `200` mm pitch with no extra segments.
  - `--from-glb` supports read-only GLB ingestion (incompatible with `--registry-only`).

## Standard Commands

Bound `--jobs` to `1..3` (default occupancy `--threshold 0.18`):

```powershell
# 1. Stage single unit or full fleet and verify
python scripts/foundry_fleet.py Spider --out out/foundry-stage --jobs 2
python scripts/foundry_fleet.py --out out/foundry-stage --jobs 3
python scripts/foundry_fleet.py --out out/foundry-stage --verify
python scripts/foundry_fleet.py --out out/foundry-stage --registry-only --verify

# 2. Focused Rust & joint trial checks
cargo test --locked --profile sim-test -j 2 --features foundry -p sim-core --lib
cargo run --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-joint-trials -- Spider list
cargo run --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-joint-trials -- ALL rep --powers 2450,4900,9800 --steps 40

# 3. Stock Classic baseline (before Foundry comparison in Refit.html — pass `--no-default-features` and separate target dir so Foundry default features are disabled!)
cargo run --locked --profile sim-test -j 2 --no-default-features --target-dir target/classic -p render --example studio-volume -- out/volumes-classic --fleet --joints
cargo build --release --locked -j 2 --no-default-features --target-dir target/classic -p render --bin blast

# 4. Foundry volume/joint export, assemblies, replay, comparison & gallery
cargo build --locked --profile sim-test -j 2 --features foundry -p sim-cli --example studio-assemblies
cargo build --release --locked -j 2 --features foundry -p render --bin blast
cargo run --locked --profile sim-test -j 2 --features foundry -p render --example studio-volume -- out/volumes-foundry --fleet --joints
python scripts/assembly_capture.py --foundry --root D:/ShowFoundry --sim target/sim-test/examples/studio-assemblies.exe --game target/release/blast.exe --resume
python scripts/assembly_films.py --manifest D:/ShowFoundry/manifest.json --frames D:/ShowFoundry/frames --out D:/ShowFoundry/video --reel
python scripts/assembly_replay.py --manifest D:/ShowFoundry/manifest.json --bindings out/volumes-foundry/attachments.json --out D:/ShowFoundry/Parts.html --embed
python scripts/assembly_compare.py --root D:/ShowFoundry --old target/classic/release/blast.exe --new target/release/blast.exe --grid out/volumes-classic --resume
python scripts/fleet_gallery.py --grid out/volumes-foundry --out D:/ShowFoundry/Gallery.html --foundry data/asset-studio/foundry
python scripts/fleet_release.py --binary target/release/blast.exe --foundry data/asset-studio/foundry --grid out/volumes-foundry --assemblies D:/ShowFoundry --out D:/ReleaseFoundry --zip
```

## Adding a New Foundry Unit

1. Create or extend a module under `scripts/foundry/`.
2. Register the kind in `REGISTRY` in `scripts/foundry_fleet.py`.
3. Stage-compile to `--out out/foundry-stage` and run `--verify` before copying into `data/asset-studio/foundry/`.
4. Run focused `sim-core` unit tests and `studio-joint-trials` (avoid expensive debug full-world tests).
5. Apply the [shared native checks](../voxel-studio/SKILL.md#shared-checks) to Classic and Foundry.
