"""Read existing world_build outputs without a sampler, graphics device or NumPy."""

from hashlib import sha256
import json
from pathlib import Path, PureWindowsPath
import re
import struct

if __package__:
    from .world_files import publish
else:
    from world_files import publish

ROOT = Path(__file__).resolve().parents[1]
# world_survey.encode, little-endian dimensions and sun/apron values
HEADER = struct.Struct("<8s6I2Q8f")
LAYERS = {b"RTSVGS05": 14, b"RTSVGS06": 16, b"RTSVGS07": 18,
          b"RTSVGS08": 22, b"RTSVGS09": 23, b"RTSVGS10": 24}


_BINDING = "source_binding"
_PREFIX = "@package/"


def _unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate survey metadata key {key!r}")
        result[key] = value
    return result


def _source_key(path):
    path = path.resolve()
    return (path.relative_to(ROOT) if path.is_relative_to(ROOT) else path).as_posix()


def _metadata(folder):
    record = json.loads((folder / "build.json").read_bytes(), object_pairs_hook=_unique)
    raw = (folder / "manifest.json").read_bytes()
    meta = json.loads(raw, object_pairs_hook=_unique)
    outputs = record["outputs"]
    if (record["inputs"]["schema"] != "world-build/1"
            or sha256(raw).hexdigest() != outputs["manifest.json"]
            or not isinstance(record["sources"], dict)
            or record["sources"] != meta["inputs"]):
        raise ValueError(f"{folder} inconsistent build and manifest")
    return record, meta


def _local_inputs(folder, scene, record, meta):
    """Derive a closed set of package members. Provenance keys are never paths to open."""
    root = folder.resolve().parent
    name = meta["scene"]
    if (not isinstance(name, str) or PureWindowsPath(name).name != name
            or ":" in name or "\x00" in name or Path(name).suffix.lower() != ".ron"):
        raise ValueError("invalid portable survey source name")
    path = root / name
    if scene is not None and (scene.name != name or scene.resolve() != path or scene.is_symlink()):
        raise ValueError(f"{scene} does not match the package survey source")
    members = {name: None}
    for channel, digest in record["inputs"]["paint"].items():
        if not re.fullmatch(r"[a-z][a-z0-9_]{0,63}", channel):
            raise ValueError("invalid portable paint channel")
        members[f"paint/{channel}.png"] = digest
    for key, expected in members.items():
        member = root / key
        if member.resolve() != member or member.is_symlink() or not member.is_file():
            raise ValueError(f"missing or redirected survey source {key}")
        digest = sha256(member.read_bytes()).hexdigest()
        if key != name and digest != expected:
            raise ValueError(f"{key} does not match the survey source paint")
        yield _PREFIX+key, member, digest


def _binding(meta, digest):
    return dict(schema="survey-source/1", scene=_PREFIX+meta["scene"], sha256=digest)


def _validate_binding(folder, scene, record, meta):
    local = {key: digest for key, _, digest in _local_inputs(folder, scene, record, meta)}
    expected = _binding(meta, local[_PREFIX+meta["scene"]])
    sources = meta["inputs"]
    # Multiple same-named scene candidates must never become a fallback.
    same_name = [key for key in sources
                 if PureWindowsPath(key).name.casefold() == meta["scene"].casefold()]
    if (record.get(_BINDING) != expected or meta.get(_BINDING) != expected
            or same_name != [expected["scene"]]
            or {key: sha for key, sha in sources.items() if key.startswith(_PREFIX)} != local):
        raise ValueError(f"{folder} does not match the portable survey source")


def seal_source(folder, scene):
    """Opt a verified staging build into sibling scene/paint binding before publication.

    Call after world_build's source-path/diagnostics checks, in the private
    staging tree. Only build.json and manifest.json change. Publish the whole
    tree after validation. An interrupted conversion fails closed.
    """
    folder, scene = Path(folder), Path(scene)
    read_build(folder, scene)
    record, meta = _metadata(folder)
    if _BINDING in record:
        return
    sources = dict(record["sources"])
    for key, member, digest in _local_inputs(folder, scene, record, meta):
        if sources.pop(_source_key(member), None) != digest:
            raise ValueError(f"{member} does not match the original survey source")
        sources[key] = digest
    record["sources"] = meta["inputs"] = sources
    record[_BINDING] = meta[_BINDING] = _binding(meta, sources[_PREFIX+meta["scene"]])
    _validate_binding(folder, scene, record, meta)

    def encode(value):
        return (json.dumps(value, indent=2, ensure_ascii=False)+"\n").encode("utf-8")

    raw = encode(meta)
    record["outputs"]["manifest.json"] = sha256(raw).hexdigest()
    publish(folder / "manifest.json", raw)
    publish(folder / "build.json", encode(record))


def read_build(folder, scene=None):
    folder = Path(folder)
    scene = Path(scene) if scene is not None else None
    record, meta = _metadata(folder)
    outputs = record["outputs"]
    if (_BINDING in record or _BINDING in meta
            or any(key.startswith(_PREFIX) for key in meta["inputs"])):
        _validate_binding(folder, scene, record, meta)
    elif scene is not None:
        path = scene.resolve()
        if path.name != meta["scene"] or meta["inputs"].get(_source_key(path)) != sha256(path.read_bytes()).hexdigest():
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
