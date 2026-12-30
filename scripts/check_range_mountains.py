"""Compare two V10 packs for the same scene, before and after alpine shaping."""
from argparse import ArgumentParser
from hashlib import sha256
import json
from pathlib import Path

import numpy as np

if __package__:
    from . import world_survey as ws, terrain_repeats
else:
    import world_survey as ws, terrain_repeats


def compare(original, candidate):
    a,b = (terrain_repeats.unpack(raw) for raw in (original, candidate))
    if len(a)!=24 or original[:40]!=candidate[:40] or original[48:80]!=candidate[48:80]:
        raise ValueError("Expected V10 packs with identical map key, extent, lights and apron")
    for k in (0,5,6,7,12,13):
        if not np.array_equal(a[k],b[k]):
            raise ValueError(f"Changed gameplay surface, routes, water or inner belt in layer {k}")
    ws.terrain_horizon.audit_seams(a)
    seam = ws.terrain_horizon.audit_seams(b)

    def outer(planes):
        return planes[11,...,0].astype(np.int32)+256*planes[11,...,1].astype(np.int32)

    old, new = outer(a), outer(b)
    if np.array_equal(old,new):
        raise ValueError("No change to the outer relief")
    key = ws.HEADER.unpack_from(candidate)[7]
    return dict(terrain_key=f"{key:016x}", previous_sha256=sha256(original).hexdigest(),
                candidate_sha256=sha256(candidate).hexdigest(),
                playable_sha256=sha256(b[0].tobytes()).hexdigest(),
                peaks_dm=[int(old.max()),int(new.max())],
                height_change_dm=[int((new-old).min()), int((new-old).max())],
                outer_changed=int(np.count_nonzero(old!=new)), seams=seam)


if __name__=="__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("before",type=Path)
    parser.add_argument("after",type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(args.before.read_bytes(),args.after.read_bytes()),indent=2))
