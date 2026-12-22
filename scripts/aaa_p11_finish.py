"""Rebuild WPK3 offline, verify the Foundry fleet and stage the live gallery."""
from __future__ import annotations

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import struct
import subprocess
import sys

if __package__:
    from . import foundry_fleet, pack_fleet_vpak as fleet, vxm2_to_foundry as vxm
else:
    import foundry_fleet
    import pack_fleet_vpak as fleet
    import vxm2_to_foundry as vxm


ROOT = Path(__file__).resolve().parents[1]
HEROES = ("EclipseT1", "AegisVortexT1", "BehemothT3", "NimbusT4")


def run(script, *args, expected=None):
    command = [sys.executable, "-B", ROOT / "scripts" / script, *args]
    print("+", script, *args, flush=True)
    env = dict(os.environ, RAYON_NUM_THREADS="2", OMP_NUM_THREADS="2",
               OPENBLAS_NUM_THREADS="2", MKL_NUM_THREADS="2")
    if expected is None:
        subprocess.run(command, cwd=ROOT, env=env, check=True)
        return
    result = subprocess.run(command, cwd=ROOT, env=env, stdout=subprocess.PIPE,
                            text=True, errors="replace")
    lines = result.stdout.strip().splitlines()
    print(lines[-1] if lines else "No verifier output", flush=True)
    result.check_returncode()
    if expected not in result.stdout:
        raise RuntimeError(f"{script} did not confirm {expected!r}")


def hero_stats(folder):
    """Validate the bound source trio, then measure its single VXM2 v3 frame."""
    data = (folder / "model.vxm").read_bytes()
    if data[:5] != b"VXM2\x03":
        raise ValueError(f"{folder}: expected VXM2 v3")
    frames = vxm.read_frames(data, expected_frames=1)
    visual = vxm.visual_stats(folder, data, require_binding=True, frames=frames)
    old = (folder / "stats.json").read_bytes()
    original = json.loads(old)
    stats = original.copy()
    frame = frames[0]
    # Keep the original physical controls, including measured pivots and scale.
    # The v2 control also predates the new sliced mesh and texture byte sizes.
    for key in ("input_tris", "audit", "texture_bytes", "sections"):
        stats[key] = visual[key]
    stats.update(version=data[4], vxm_bytes=len(data))
    for key in ("sliced_verts", "sliced_tris", "intact_verts", "intact_tris"):
        stats[key] = frame[key]
    if not stats["intact_tris"] or sum(stats["sections"].values()) != len(data):
        raise ValueError(f"{folder}: incomplete intact frame or section accounting")
    if stats == original:
        return old, old
    encoded = json.dumps(stats, ensure_ascii=False, indent=2, allow_nan=False).encode("utf-8")
    if b"\r\n" in old:
        encoded = encoded.replace(b"\n", b"\r\n")
    return old, encoded


def rebound_glb(raw, old, new):
    """Replace only the fixed-width control digest in the GLB JSON chunk."""
    magic, version, size, length, tag = struct.unpack_from("<4sIII4s", raw)
    if (magic, version, size, tag) != (b"glTF", 2, len(raw), b"JSON") or length > size - 28:
        raise ValueError("Invalid GLB header")
    chunk = raw[20:20 + length]
    before = sha256(old).hexdigest()
    after = sha256(new).hexdigest()
    if json.loads(chunk)["extras"]["control_sha256"] != before or chunk.count(before.encode()) != 1:
        raise ValueError("Missing or ambiguous GLB control digest")
    return raw[:20] + chunk.replace(before.encode(), after.encode()) + raw[20 + length:]


def verify_fleet():
    run("foundry_fleet.py", "--verify", "--jobs", "2", expected="35 ok, 0 failed, catalog=35 ")
    run("pack_fleet_vpak.py", "--verify", expected="37 entries")


def harmonize(refresh_digests):
    root = fleet.FOUNDRY
    keys = fleet.catalog(root)
    if len(keys) != 37 or not set(HEROES).issubset(keys):
        raise ValueError("Unexpected Foundry catalog")
    changes = {}
    for key in keys:
        folder = root / key
        path = folder / "stats.json"
        if key in HEROES:
            old, new = hero_stats(folder)
            if old != new:
                changes[path] = (old, new)
            stats = json.loads(new)
            print(f"{key}: {stats['intact_verts']} intact vertices, {stats['intact_tris']} triangles")
        else:
            stats = json.loads(path.read_bytes())
        if (stats.get("format"), stats.get("version")) != ("VXM2", 3):
            raise ValueError(f"{path}: expected VXM2 v3")

    if changes and not refresh_digests:
        # visual_stats(require_binding=True) hashes the *exact bytes* of stats.json.
        # Never leave the fleet broken or report a baseline check as a migration.
        print(f"Deferred {len(changes)} stats writes. The GLB control digests would be stale. "
              "Verifying the unchanged fleet.", flush=True)
        verify_fleet()
        return False

    for path, (old, new) in list(changes.items()):
        glb = path.with_name("model.glb")
        raw = glb.read_bytes()
        changes[glb] = (raw, rebound_glb(raw, old, new))
    written = []
    try:
        for path, (old, new) in changes.items():
            if path.read_bytes() != old:
                raise RuntimeError(f"File changed during verification: {path}")
            foundry_fleet._write_file_atomic(path, new)
            written.append(path)
        for key in keys:
            stats = json.loads((root / key / "stats.json").read_bytes())
            if (stats["format"], stats["version"]) != ("VXM2", 3):
                raise ValueError(f"{key}: missing VXM2 v3 stats")
        verify_fleet()
    except BaseException:
        for path in reversed(written):
            old, new = changes[path]
            if path.read_bytes() == new:
                foundry_fleet._write_file_atomic(path, old)
        raise
    print("Verified 37/37 VXM2 v3 stats, 35/35 Foundry kinds and 37/37 fleet entries.")
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--skip-captures", action="store_true", help="Stage RON only until release is ready")
    parser.add_argument("--refresh-glb-digests", action="store_true",
                        help="Authorize updating the four model.glb control hashes alongside stats.json")
    args = parser.parse_args()
    run("world_props_pack.py", "--offline")
    run("test_world_props_pack.py")
    complete = harmonize(args.refresh_glb_digests)
    run("aaa_live_gallery.py", *(["--skip-captures"] if args.skip_captures else []))
    if not complete:
        raise SystemExit("Phase 11 incomplete. Hero stats require permission to refresh GLB control digests.")


if __name__ == "__main__":
    main()
