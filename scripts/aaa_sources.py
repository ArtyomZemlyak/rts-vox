"""Reviewed Nano Banana originals. No globbing, previews or silent substitutions."""
from dataclasses import asdict
import json
from PIL import Image
from aaa_recipe import FINISHES, sha

SHEETS = {
    "07_clean_finish_fields": "f52555a5f0d901c6eb5188f6fb338ad98fd6db3f3e4e9ee620aaa7494d0dbbe6",
    "08_deposit_masks": "999e8964a3c467721e3c38b9e4183fe8fd1794b11c81e757c4aba0fef94248a6",
    "09_mechanical_relief": "e39d59d3459abe49db921872f4035d673a71910e3c938fac8c63796911b7fd36",
    "aegis_albedo": "970b13201058d11e465d613517a92a08eabbc3b2087869dda58257ba1a144b0e",
    "armor_height": "f9784e0d5c070e1c56c745b05ac7fe540b99c10f2f25b2a0e3be664839aad5f8",
    "behemoth_albedo": "403699c9e3ebb05b3f4d67eca5205939bbe02f3c2c9949ed85d3d6c95625e5bc",
    "eclipse_albedo": "724743a85c29c1161d7d789c04ede53c4a178b07f468f3419a523b2b330bbf02",
    "nimbus_albedo": "52261548e86c3a0631b0ecc323521cbbaF67ea8ea97c6a6df35831fe94498e96".lower(),
    "roughness_breakup": "6aafa26a60301ead7af26233b50028572c4849017f8447cee842946551dad27e",
}


def preflight(root, model, out):
    record = dict(model=model, version=9, finish=asdict(FINISHES[model]), root=str(root.resolve()),
                  origin="User-supplied Nano Banana", seed=None, prompt=None, files={})
    for name, digest in SHEETS.items():
        path = root/(name+".jpg")
        if sha(path) != digest:
            raise ValueError(f"Unreviewed V9 sheet: {path}")
        with Image.open(path) as im:
            if im.format != "JPEG" or im.width != im.height or im.width < 1024:
                raise ValueError(f"Invalid square JPEG: {path}")
            im.load()
            record["files"][path.name] = dict(sha256=digest, size=list(im.size),
                encoding="sRGB" if "albedo" in name or "finish" in name else "Non-Color")
    (out/"sources.json").write_text(json.dumps(record, indent=2), encoding="utf8")
    return record
