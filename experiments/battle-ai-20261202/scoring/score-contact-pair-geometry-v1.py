"""Join pair geometry at the original decision to existing RTS outcome labels."""

import csv
import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
contact = import_module("score-adaptive-contact-v1")
WORKER = contact.LAB / "scoring/train_battle_contact_pair_geometry_v1.exe"
AF = contact.LAB / "runs/rts-vox-contact-paired-move-corpus-v1/nodes/node_0/paired-move-corpus-index.json"
AG = contact.LAB / "runs/rts-vox-contact-pair-weak-starts-v1/nodes/node_0/paired-move-weak-starts-index.json"
AE = contact.LAB / "runs/rts-vox-contact-paired-moves-v1/nodes/node_0/paired-moves-index.json"
LABELS = {"af": AF, "ag": AG, "ae": AE}
FIXED_ASSETS = {"scorer": Path(__file__).resolve(), "worker": WORKER, "stock": contact.MODEL,
                "reader": Path(contact.__file__).resolve()}
ASSETS = {**FIXED_ASSETS, "af": AF, "ae": AE}
GEOMETRY_WIDTH = 12


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read(path):
    rows = {}
    with path.open(newline="", encoding="utf-8") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["arena"], row["side"], int(row["tick"]), tuple(json.loads(row["action"]))
            if key in rows:
                raise ValueError(f"Repeated geometry identity {key} in {path}")
            rows[key] = row
    return rows


def joined_pairs(observations, outcomes):
    pairs = []
    matched_singles = 0
    for key, label in outcomes.items():
        action = key[-1]
        if action[0] == 1:
            observed = observations[key]
            assert all(json.loads(label[field]) == json.loads(observed[field]) for field in ("features", "context")), key
            matched_singles += 1
        elif action[0] == 4:
            geometry = json.loads(observations[key]["geometry"])
            assert len(geometry) == GEOMETRY_WIDTH and all(type(value) is int and abs(value) <= contact.FEATURE_SCALE
                                                           for value in geometry), key
            pairs.append(dict(side=key[1], tick=key[2], action=action, inputs=geometry))
    return matched_singles, pairs


def evaluate(case, label_index):
    original = label_index.parent / case["table"]
    assert sha(original) == case["sha256"]
    family, seed, deployment, opponent = (case[field] for field in ("family", "seed", "deployment", "opponent"))
    path = Path(f"pair-geometry-{family}-{seed}-{opponent}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(path), str(seed), "1", deployment,
               "--family", family, "--pair-geometry-only"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    stdout, cpu = contact.run_worker(command, path.stem, threads=2)
    observations = read(path)
    assert stdout.strip() == f"ADAPTIVE_CONTACT 2 {len(observations)}"
    singles, pairs = joined_pairs(observations, read(original))
    assert len(pairs) == sum(row["pairs"] for row in case["states"])
    result = dict(family=family, seed=seed, deployment=deployment, opponent=opponent, label_sha256=case["sha256"],
                  geometry_sha256=sha(path), observer_cpu_seconds=cpu, label_cpu_seconds=case["cpu_seconds"],
                  matched_singles=singles, pairs=pairs)
    Path(f"{path.stem}.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(f"Completed {path.stem} with {len(pairs)} matched pairs", flush=True)
    return result


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    labels = {key: path for key, path in LABELS.items() if key in request}
    assert labels
    for key, path in {**FIXED_ASSETS, **labels}.items():
        assert sha(path) == request[key], path
    cases = []
    for source in labels.values():
        index = json.loads(source.read_bytes())
        for case in index["cases"]:
            # The original pilot used close starts against Rules only.
            if source == AE:
                case = {"deployment": "close", "opponent": "rules", **case}
            cases.append(evaluate(case, source))
    identities = {(case["family"], case["seed"], case["deployment"], case["opponent"]) for case in cases}
    assert len(identities) == len(cases)
    summary = dict(configurations=len(cases), paired_rows=sum(len(case["pairs"]) for case in cases),
                   matched_singles=sum(case["matched_singles"] for case in cases),
                   observer_cpu_seconds=sum(case["observer_cpu_seconds"] for case in cases),
                   label_cpu_seconds=sum(case["label_cpu_seconds"] for case in cases))
    Path("pair-geometry-index.json").write_text(json.dumps(dict(**summary, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(summary), flush=True)


if __name__ == "__main__":
    main()
