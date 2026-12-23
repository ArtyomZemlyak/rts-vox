"""Publish complete world artefacts even when staging has a private Windows ACL."""
from hashlib import sha256
from uuid import uuid4


def publish(path, raw):
    pending = path.with_name(f".{path.name}.{uuid4().hex}")
    try:
        pending.write_bytes(raw)
        pending.replace(path)
    finally:
        pending.unlink(missing_ok=True)


def finish(products, *, verify=False):
    """Collect and validate all bakes first. Replace only changed files."""
    outputs = {}
    for path, data in products:
        if path in outputs:
            raise ValueError(f"Duplicated world asset: {path}")
        if not data:
            raise ValueError(f"Empty world asset: {path}")
        outputs[path] = data
    if not outputs:
        raise ValueError("No world assets")
    changed = [path for path, data in outputs.items()
               if not path.is_file() or path.read_bytes() != data]
    if verify and changed:
        raise ValueError("Missing or stale asset(s): " + ", ".join(p.name for p in changed))
    for path, data in outputs.items():
        if path in changed:
            publish(path, data)
        print(path.name, len(data), sha256(data).hexdigest()[:16],
              "updated" if path in changed else "verified")
