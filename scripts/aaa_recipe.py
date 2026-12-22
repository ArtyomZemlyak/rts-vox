"""V5 authoring contracts. Safe to import on machines without Blender."""
from dataclasses import asdict, dataclass
import hashlib
import json
from pathlib import Path
import re

SCHEMA = "rts-vox.aaa/5"
MAPS = ("albedo", "normal", "orm", "emissive")
SCENES = ("scene", "duel", "rear", "rot90", "impact")


@dataclass(frozen=True)
class Bespoke:
    seed: int
    quadrant: int
    pigment: str
    primary: str
    roughness: float
    spread: float
    lightness: float
    dust: float
    serial: str
    vehicle_panel: str


FINISHES = {
    "eclipse_t1": Bespoke(61709, 0, "eclipse", "obsidian", .49, .26, 23, .19, "E-01", "wing|skirt|cheek"),
    "aegis_vortex_t1": Bespoke(90217, 1, "aegis", "sand", .55, .30, 69, .28, "AV-17", "scute"),
    "behemoth": Bespoke(61909, 2, "behemoth", "armor_primary", .53, .34, 36, .37, "07", "shield|cassette"),
    "nimbus": Bespoke(61309, 3, "nimbus", "carapace_silver", .255, .185, 72, .08, "N-04", "cowl|carapace"),
}

# Hand-traced paint keep-outs in the 1024² source, including wrap partners.
# Leave the diagonal joints and their fasteners outside the polygons.
AEGIS_G = (
    ((0,282),(111,282),(111,320),(0,320)),
    ((913,282),(1023,282),(1023,320),(913,320)),
    ((260,148),(365,254),(296,254),(260,212)),
    ((285,121),(320,121),(394,196),(394,230)),
    ((600,114),(702,115),(600,217)),
    ((706,0),(747,0),(747,81),(706,40)),
    ((706,984),(747,943),(747,1023),(706,1023)),
    ((461,339),(564,339),(544,373),(481,373)),
    ((461,685),(564,685),(544,651),(481,651)),
    ((0,719),(78,719),(78,744),(0,744)),
    ((946,719),(1023,719),(1023,744),(946,744)),
    ((655,770),(726,770),(764,807),(764,876)),
    ((631,794),(742,903),(705,903),(631,828)),
    ((140,0),(173,32),(173,50),(140,22)),
    ((140,1023),(173,992),(173,974),(140,1002)),
    ((884,0),(851,32),(851,50),(884,22)),
    ((884,1023),(851,992),(851,974),(884,1002)),
)
# Nimbus has separate IFF geometry. Protect the smooth central coating from
# printed weave without crossing the curved seam or the four corner bolts.
NIMBUS_G = (((446,426),(578,426),(588,452),(588,572),(578,598),
             (446,598),(436,572),(436,452)),)


@dataclass(frozen=True)
class Finish:
    paint: tuple = ()
    grain: float = 0.
    scratches: bool = False
    rolled: float = 0.
    oxide: float = 0.
    lathe_pitch_m: float = 0.
    seed: int = 603
    repeat_m: float = 1.6
    primer: float = .24
    bare: float = .68

    def __post_init__(self):
        if not (0 <= self.primer < self.bare <= 1 and self.repeat_m > 0
                and self.lathe_pitch_m >= 0 and all(0 <= v <= 1 for v in
                                                     (self.grain, self.rolled, self.oxide))):
            raise ValueError("Invalid finish parameters")


def tile_record(path, size):
    return dict(size=size, sha=sha(path), role="height" if path.name == RELIEF else "pigment",
                color_space="Non-Color" if path.name == RELIEF else "sRGB",
                origin="local registered tile", prompt=None, prompt_version=None, seed=None)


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
              5.4, (TRACK,)),
    ModelSpec("aegis_vortex_t1", "T-3000 AEGIS-VORTEX", "AEG-T1", "aaa_aegis_vortex_t1",
              PhysicsSpec((0., 1.40625, 0.), 7., impact_at=(400, 130)),
              6.5, ()),
    ModelSpec("behemoth", "T-3000 BEHEMOTH", "BHM-3K", "aaa_behemoth_t3000",
              PhysicsSpec((-.28, 1.84, 0.), 9.8), 6.5,
              (TRACK,), "behemoth_t3000.glb"),
    ModelSpec("nimbus", "T-3000 NIMBUS", "NMB-3K", "aaa_nimbus_t3000",
              PhysicsSpec((-.18, 1.82, 0.), 9.8), 6.6,
              (TRACK,), "nimbus_t3000.glb"),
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
