"""V5 authoring contracts. Safe to import on machines without Blender."""
from dataclasses import asdict, dataclass
import hashlib
import json
from pathlib import Path
import re

SCHEMA = "rts-vox.aaa/5"
MAPS = ("albedo", "normal", "orm", "emissive")
SCENES = ("scene", "duel", "rear", "rot90", "impact")


def sha(path):
    with Path(path).open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def fingerprint(value):
    canonical = json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(canonical.encode()).hexdigest()


@dataclass(frozen=True)
class PartSpec:
    id: str
    frame: str
    material: str
    visibility: str = "ordinary"
    uv_priority: float = 1.
    bevel: str = "silhouette"
    checks: tuple[str, ...] = ()

    def bind(self, obj):
        if self.frame not in ("hull", "turret") or not 0 < self.uv_priority <= 4:
            raise ValueError(f"Bad frame or UV priority for {self.id}")
        obj["part_id"], obj["frame"] = self.id, self.frame
        obj["uv_priority"], obj["visibility"] = self.uv_priority, self.visibility
        return obj


@dataclass(frozen=True)
class PhysicsSpec:
    bearing: tuple[float, float, float]
    length: float
    mm: int = 200
    scale: str = "snap_bearing"
    bore: str = "central"
    impact_at: tuple[int, int] = (350, 180)
    min_contacts: int = 1


@dataclass(frozen=True)
class ModelSpec:
    id: str
    title: str
    callsign: str
    builder: str
    physics: PhysicsSpec
    emission: float
    sources: tuple[str, ...]
    glb: str = "model.glb"
    emissive_size: int = 256

    def manifest(self):
        if not re.fullmatch("[a-z0-9_]+", self.id) or self.physics.mm not in (100, 200):
            raise ValueError("Invalid id or pitch")
        if self.physics.scale not in ("snap_bearing", "authored_metres"):
            raise ValueError("Unknown scale policy")
        return asdict(self)


TRACK = "track_tread_albedo.jpg"
RELIEF = "scifi_armor_height.jpg"
MODELS = {s.id: s for s in (
    ModelSpec("eclipse_t1", "ECLIPSE T1", "ECL-01", "aaa_eclipse_t1",
              PhysicsSpec((-.125, 1.4, 0.), 6.84, scale="authored_metres", bore="port"),
              5.4, ("eclipse_obsidian_albedo.jpg", TRACK, RELIEF)),
    ModelSpec("aegis_vortex_t1", "T-3000 AEGIS-VORTEX", "AEG-T1", "aaa_aegis_vortex_t1",
              PhysicsSpec((0., 1.40625, 0.), 7., impact_at=(400, 130)),
              6.5, ("aegis_desert_armor_albedo.jpg", RELIEF)),
    ModelSpec("behemoth", "T-3000 BEHEMOTH", "BHM-3K", "aaa_behemoth_t3000",
              PhysicsSpec((-.28, 1.84, 0.), 9.8), 6.5,
              ("behemoth_armor_albedo.jpg", TRACK), "behemoth_t3000.glb"),
    ModelSpec("nimbus", "T-3000 NIMBUS", "NMB-3K", "aaa_nimbus_t3000",
              PhysicsSpec((-.18, 1.82, 0.), 9.8), 6.6,
              ("nimbus_carapace_albedo.jpg", TRACK), "nimbus_t3000.glb"),
)}


def verify_manifest(folder):
    root = Path(folder)
    data = json.loads((root / "manifest.json").read_text(encoding="utf8"))
    if data["schema"] != SCHEMA or data["key"] != fingerprint(data["provenance"]):
        raise ValueError("Invalid V5 manifest")
    files = data["provenance"]["files"]
    if data["quality"] != data["provenance"]["quality"]:
        raise ValueError("Manifest quality mismatch")
    if data["complete"] and (not files or any(row["status"] not in ("ok", "imported")
                                               for row in data["stages"].values())):
        raise ValueError("Incomplete publication")
    for slot, path in data.get("slots", {}).items():
        folder = "showcase" if slot == "clean" else slot
        stem = "01-aim" if slot == "rot90" else "0000"
        allowed = {f"shots/{slot}/0000.preview.jpg", f"captures/{folder}/{stem}.preview.jpg"}
        if path not in files or path not in allowed or slot not in data["provenance"]["captures"]:
            raise ValueError(f"Unverified capture {slot}")
    for name, digest in files.items():
        path = (root / name).resolve()
        if not path.is_relative_to(root.resolve()) or sha(path) != digest:
            raise ValueError(f"Changed artifact {name}")
    return data
