"""Read existing world_build outputs without a sampler, graphics device or NumPy."""

from hashlib import sha256
import json
from pathlib import Path
import struct

ROOT = Path(__file__).resolve().parents[1]
# world_survey.encode, little-endian dimensions and sun/apron values
HEADER = struct.Struct("<8s6I2Q8f")
LAYERS = {b"RTSVGS05": 14, b"RTSVGS06": 16, b"RTSVGS07": 18,
          b"RTSVGS08": 22, b"RTSVGS09": 23, b"RTSVGS10": 24}


def read_build(folder, scene=None):
    record = json.loads((folder / "build.json").read_bytes())
    raw = (folder / "manifest.json").read_bytes()
    meta = json.loads(raw)
    outputs = record["outputs"]
    if (record["inputs"]["schema"] != "world-build/1"
            or sha256(raw).hexdigest() != outputs["manifest.json"]
            or record["sources"] != meta["inputs"]):
        raise ValueError(f"{folder} inconsistent build and manifest")
    if scene is not None:
        path = scene.resolve()
        key = (path.relative_to(ROOT) if path.is_relative_to(ROOT) else path).as_posix()
        if path.name != meta["scene"] or meta["inputs"].get(key) != sha256(path.read_bytes()).hexdigest():
            raise ValueError(f"{scene} does not match the survey source")
    pack = folder / "survey.bin"
    with pack.open("rb") as source:
        header = source.read(HEADER.size)
        if len(header) != HEADER.size:
            raise ValueError(f"{pack} truncated header")
        magic, x, z, step, count, _, _, ground, _, *lighting = HEADER.unpack(header)
        layout = meta["layer_layout"]
        if (LAYERS.get(magic) != count or magic.decode() != meta["format"]
                or [x, z] != meta["size_dm"] or step != 16 or step != meta["step_dm"]
                or any(n % step or not 8 <= n // step <= 1024 for n in (x, z))
                or f"{ground:016x}" != meta["ground_key"]
                or len(layout) != count or any(len(ch) != 4 for ch in layout)):
            raise ValueError(f"{pack} incompatible header or channel layout")
        stride = x // step * (z // step) * 4
        if pack.stat().st_size != HEADER.size + count * stride:
            raise ValueError(f"{pack} payload size mismatch")
        data = source.read()
    digest = sha256(header)
    digest.update(data)
    if not digest.hexdigest() == meta["sha256"] == outputs["survey.bin"]:
        raise ValueError(f"{pack} checksum mismatch")
    return meta, record["inputs"], data, stride, lighting


def check(scene, folder, *, kit=None, compare=None, only=None):
    meta, inputs, data, stride, lights = read_build(folder, scene)
    result = dict(format=meta["format"], size_dm=meta["size_dm"], ground_key=meta["ground_key"],
                  recipe=inputs["recipe"], layers=len(meta["layer_layout"]), editable=meta["editable"],
                  paint=sorted(inputs["paint"]), survey_sha256=meta["sha256"])
    if kit:
        if __package__:
            from . import world_kit
        else:
            import world_kit
        if (kit / "scene.ron").read_bytes() != scene.read_bytes():
            raise ValueError(f"{kit} world kit and survey need the same RON")
        world_kit.verify(kit)
        result["world_kit"] = str(kit)
    if only and not compare:
        raise ValueError("--only requires --compare")
    if compare:
        old, before, previous, _, old_lights = read_build(compare)
        if any(old[k] != meta[k] for k in ("size_dm", "step_dm", "layer_layout")):
            raise ValueError("cannot compare different survey dimensions or channel layouts")
        physical = before["physical"] != inputs["physical"] or old["ground_key"] != meta["ground_key"]
        changed = []
        # Compare packed bytes directly, including fields hidden in diagnostics.
        for index, layer in enumerate(meta["layer_layout"]):
            start = index * stride
            end = start + stride
            changed.extend(name for i, name in enumerate(layer)
                           if previous[start + i:end:4] != data[start + i:end:4])
        result.update(physical_changed=physical, sun_or_apron_changed=lights != old_lights,
                      changed_channels=changed)
        if only:
            if set(only) - set(meta["editable"]):
                raise ValueError(f"unknown or protected paint channels {sorted(set(only) - set(meta['editable']))}")
            if physical or lights != old_lights:
                raise ValueError("paint changed the physical map, sun or apron")
            if not changed:
                raise ValueError("paint changed no survey samples")
            outside = sorted(set(changed) - set(only))
            if outside:
                raise ValueError(f"paint changed other channels {outside}")
    return result
