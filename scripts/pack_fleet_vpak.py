"""Build FLPK v1 or verify the installed pack against the Foundry catalog."""
import argparse
from hashlib import sha256
from pathlib import Path
import re
import struct
from tempfile import NamedTemporaryFile

ROOT = Path(__file__).resolve().parents[1]
FOUNDRY = ROOT / "data/asset-studio/foundry"
OUTPUT = ROOT / "assets/packs/fleet.vpak"
HEADER = struct.Struct("<4sIII16s")
ROW = struct.Struct("<32sQQ32s")
VARIANTS = ("SkobaDrone/compact", "SkobaDrone/cargo")


def catalog(root):
    text = (root / "catalog.in").read_text(encoding="ascii")
    match = re.fullmatch(r"\s*foundry_models!\s*\(([^()]*)\)\s*;?\s*", text)
    if not match:
        raise ValueError("Invalid foundry_models! catalog")
    units = [s.strip() for s in match[1].rstrip().removesuffix(",").split(",")]
    if len(set(units)) != 35 or len(units) != 35 or "SkobaDrone" not in units:
        raise ValueError("Expected 35 distinct units including SkobaDrone")
    if any(not re.fullmatch(r"[a-zA-Z_]\w{0,31}", key, re.ASCII) for key in units):
        raise ValueError("Invalid unit key or key longer than 32 bytes")
    return sorted(units + list(VARIANTS))


def manifest(root):
    keys = catalog(root)
    table = bytearray(HEADER.pack(b"FLPK", 1, len(keys), 0, bytes(16)))
    offset = HEADER.size + len(keys) * ROW.size
    for key in keys:
        raw = (root / key / "model.vxm").read_bytes()
        if raw[:4] not in (b"VXM1", b"VXM2"):
            raise ValueError(f"Bad VXM magic for {key}")
        offset += -offset % 8
        table.extend(ROW.pack(key.encode("ascii"), offset, len(raw), sha256(raw).digest()))
        offset += len(raw)
    return table


def transfer(stream, root, writing):
    """Hash the exact byte stream, bounding memory by the largest individual VXM."""
    digest = sha256()

    def consume(expected):
        if writing:
            stream.write(expected)
        elif stream.read(len(expected)) != expected:
            raise ValueError(f"FLPK mismatch at byte {stream.tell() - len(expected)}")
        digest.update(expected)

    table = manifest(root)
    consume(table)
    for name, offset, length, checksum in ROW.iter_unpack(table[HEADER.size:]):
        key = name.rstrip(b"\0").decode("ascii")
        consume(bytes(offset - stream.tell()))
        if writing:
            raw = (root / key / "model.vxm").read_bytes()
        else:
            raw = stream.read(length)
        if len(raw) != length or sha256(raw).digest() != checksum:
            raise ValueError(f"Changed or damaged payload for {key}")
        if writing:
            stream.write(raw)
        digest.update(raw)
    consume(digest.digest())
    if not writing and stream.read(1):
        raise ValueError("Trailing FLPK bytes")
    return digest.hexdigest()


def verify(path=OUTPUT, root=FOUNDRY):
    with path.open("rb") as stream:
        return transfer(stream, root, False)


def build(path=OUTPUT, root=FOUNDRY):
    path.parent.mkdir(parents=True, exist_ok=True)
    with NamedTemporaryFile(dir=path.parent, delete=False) as stream:
        tmp = Path(stream.name)
        try:
            checksum = transfer(stream, root, True)
            stream.close()
            tmp.replace(path)
        finally:
            stream.close()
            tmp.unlink(missing_ok=True)
    return checksum


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", action="store_true", help="Check all sources, offsets, padding and hashes")
    args = parser.parse_args()
    checksum = verify() if args.verify else build()
    print(OUTPUT, "37 entries", OUTPUT.stat().st_size, "bytes", checksum)
