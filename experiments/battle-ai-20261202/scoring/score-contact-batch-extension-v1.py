"""Verify exact reuse of shared extended RTS forecasts."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
batch = import_module("score-contact-forecast-batch-v1")
contact = batch.contact
WORKER = contact.LAB / "scoring/train_battle_contact_batch_extension_v1.exe"
EXPECTED = contact.LAB / "contact-abc-transfer-o-expected-pair-v1/expected-pair-two.txt"
CALIBRATION = contact.LAB / "contact-abco-calibration-v1/calibration.txt"
ASSETS = {**batch.ASSETS, "worker": WORKER, "scorer": Path(__file__).resolve(), "batch": Path(batch.__file__).resolve(),
          "expected-pair": EXPECTED, "calibration": CALIBRATION}
EXTENSION = "--forecast-ambiguous-extension=320"
CASES = (
    (("ridge", 20263003, "close", True, "rules", False), (EXTENSION,)),
    (("shield", 20263004, "close", False, "rules", False), (EXTENSION,)),
    (("crossing", 20263017, "approach", False, "rules", True),
     (EXTENSION, "--forecast-stop-min-finalists=2", "--forecast-diversity=50",
      f"--forecast-calibration={CALIBRATION}")),
)


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    zero = Path("zero.txt").resolve()
    width = len(batch.early.GATED.read_text(encoding="ascii").split(","))
    zero.write_text(",".join(["0"] * width), encoding="ascii")
    weights = (zero, batch.early.GATED, EXPECTED, batch.early.budget.STATIC)
    cases = [batch.evaluate(scope, weights, reverse=bool(index % 2), worker=WORKER,
                            threads=2, limit=3, extra_flags=flags)
             for index, (scope, flags) in enumerate(CASES)]
    separate = sum(case["separate_cpu_seconds"] for case in cases)
    grouped = sum(case["batch_cpu_seconds"] for case in cases)
    report = dict(checked_rows=sum(case["rows"] for case in cases),
                  logical_extended_branches=sum(case["logical_extended_branches"] for case in cases),
                  separate_cpu_seconds=separate, batch_cpu_seconds=grouped, speed_ratio=separate / grouped)
    assert report["logical_extended_branches"] > 0
    Path("batch-extension-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
