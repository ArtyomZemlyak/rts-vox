"""Rebuild the transfer report from native tables retained after a reporting error."""

import json
import re
import sys
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
transfer = import_module("score-contact-followup-phase-transfer-v1")
SOURCE_RUN = "rts-vox-followup-phase-xfer-v1"
SOURCE = transfer.LAB / "runs" / SOURCE_RUN / "nodes/node_0"
RECORDINGS = transfer.LAB / "followup-phase-recovery-v1.json"
ORIGINAL_SCORER = transfer.LAB / "score-contact-followup-phase-transfer-original-v1.py"
ORIGINAL_LOG = SOURCE / "score.log"
OUTPUT = transfer.OUTPUT
ASSETS = {**transfer.ASSETS, "scorer": Path(__file__).resolve(), "transfer_scorer": transfer.ASSETS["scorer"],
          "recordings": RECORDINGS, "original_scorer": ORIGINAL_SCORER,
          "original_request": SOURCE / "label-freeze.json", "original_log": ORIGINAL_LOG}
digest = transfer.model.paired.digest


def table_names(case):
    return tuple(f"{transfer.case_name(case)}-{suffix}.tsv" for suffix in ("scout", "phase", "label"))


def record(cases):
    keys = [name for case in cases for name in table_names(case)]
    assert len(set(keys)) == 3 * len(cases)
    assert {path.name for path in SOURCE.glob("followup-phase-transfer-*.tsv")} == set(keys)
    data = {"tables": {name: digest(SOURCE / name) for name in sorted(keys)}}
    RECORDINGS.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def read_case(case, bank, prior, fixed, first, checks):
    names = table_names(case)
    paths = [SOURCE / name for name in names]
    assert [digest(p) for p in paths] == [checks[name] for name in names]
    menu, phases, labels = map(transfer.phases.horizons.load_table, paths)
    choices = transfer.choose_routes(menu, phases, bank, prior)
    states = transfer.verify_results(case, labels, phases, choices, fixed, first)
    return {**{k: case[k] for k in transfer.phases.KEYS}, "states": states,
            "tables": {name: checks[name] for name in names}}


def main():
    cases, bank, prior, fixed, first = transfer.inputs()
    if sys.argv[1:] == ["--record"]:
        record(cases)
        return
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen transfer recordings differ from the request")
    original = json.loads(ASSETS["original_request"].read_bytes())
    assert original == {key: digest(ORIGINAL_SCORER if key == "scorer" else path)
                        for key, path in transfer.ASSETS.items()}
    completed = re.findall(r"^Completed (\S+) cpu_seconds=(\d+\.\d+)$", ORIGINAL_LOG.read_text(encoding="utf-8"), re.MULTILINE)
    assert len(completed) == len(cases) and {name for name, _ in completed} == {transfer.case_name(c) for c in cases}
    checks = json.loads(RECORDINGS.read_bytes())["tables"]
    assert set(checks) == {name for case in cases for name in table_names(case)}
    recovered = [read_case(case, bank, prior, fixed, first, checks) for case in cases]
    original_cpu = round(sum(float(elapsed) for _, elapsed in completed), 2)
    result = dict(assets=frozen, replayed_from=SOURCE_RUN, verified_tables=len(checks),
                  recorded_cpu_seconds_rounded=original_cpu, native_simulations_in_recovery=0, **transfer.report(recovered))
    overall = result["overall"]
    Path(OUTPUT).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": overall["points"]["phase-80"], "points": overall["points"],
                      "recorded_cpu_seconds_rounded": original_cpu}), flush=True)


if __name__ == "__main__":
    main()
