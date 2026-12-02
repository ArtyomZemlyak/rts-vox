"""Check whether an 80-tick forecast can filter a contact model's regressions."""

import hashlib
import json
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean


sys.path.insert(0, str(Path(__file__).resolve().parent))
contact = import_module("score-adaptive-contact-v1")
WORKER = contact.LAB / "scoring/train_battle_contact_preview_v1.exe"
RESULTS = contact.LAB / "runs/rts-vox-contact-phase-b-v1/nodes/node_0/late-contact-index.json"
WEIGHTS = contact.LAB / "close-opening/adaptive-contact-live-v1.txt"
ASSETS = {"worker": WORKER, "stock": contact.MODEL, "results": RESULTS, "weights": WEIGHTS,
          "scorer": Path(__file__).resolve(), "reader": contact.ASSETS["scorer"],
          "trainer": contact.ASSETS["trainer"], "moves": contact.ASSETS["moves"]}
PREVIEW_TICKS = 80
MARGIN = 12


def compare(case, weights):
    family, seed, deployment, opponent = (case[k] for k in ("family", "seed", "deployment", "opponent"))
    source = RESULTS.parent / case["table"]
    assert hashlib.sha256(source.read_bytes()).hexdigest() == case["sha256"]
    preview = Path(f"preview-{family}-{seed}-{opponent}.tsv")
    command = [str(WORKER), "--probe-adaptive-contact", str(contact.MODEL), str(preview), str(seed), "1",
               deployment, "--family", family, "--after-first-shot", f"--preview-ticks={PREVIEW_TICKS}"]
    if case["mixed"]:
        command.append("--mixed-armies")
    if opponent == "v18":
        command.append("--self-play")
    _, cpu = contact.run_worker(command, preview.stem)
    prefix = "approach" if deployment == "approach" else "generated"
    arena = f"{prefix}_{family}_{seed}_00"
    full = contact.load_trials(source, arena)
    short = contact.load_trials(preview, arena)
    rows = []
    for side in sorted(full):
        terminal, projected = full[side], short[side]
        assert terminal.keys() == projected.keys(), (arena, side)
        assert all((row[0], row[3]) == (projected[key][0], projected[key][3]) for key, row in terminal.items())
        baseline = terminal[contact.BASE][1]
        options = {key: (row[3], 0, 0) for key, row in terminal.items() if key != contact.BASE}
        action = contact.choose(options, weights) or contact.BASE
        preview_base = projected[contact.BASE][2]
        validated = action if projected[action][2] - preview_base >= MARGIN else contact.BASE
        best_preview = min(projected, key=lambda key: (-projected[key][2], key))
        if projected[best_preview][2] - preview_base < MARGIN:
            best_preview = contact.BASE
        rows.append(dict(side=side, baseline=baseline, learned=terminal[action][1],
                         validated=terminal[validated][1], preview=terminal[best_preview][1],
                         learned_action=action, validated_action=validated, preview_action=best_preview))
    summary = dict(family=family, seed=seed, opponent=opponent, deployment=deployment,
                   cpu_seconds=cpu, full_cpu_seconds=case["cpu_seconds"], states=rows)
    Path(f"result-{preview.stem}.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(f"Completed {preview.stem} cpu_seconds={cpu:.2f}", flush=True)
    return summary


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    for key, path in ASSETS.items():
        assert hashlib.sha256(path.read_bytes()).hexdigest() == request[key], path
    weights = [int(value) for value in WEIGHTS.read_text(encoding="ascii").split(",")]
    assert len(weights) == contact.FEATURE_COUNT
    cases = [compare(case, weights) for case in json.loads(RESULTS.read_bytes())["cases"]]
    rows = [row for case in cases for row in case["states"]]
    points = {arm: mean((row[arm] + 1) / 2 for row in rows)
              for arm in ("baseline", "learned", "validated", "preview")}
    report = dict(states=len(rows), ticks=PREVIEW_TICKS, margin=MARGIN, points=points,
                  validated_points=points["validated"],
                  rejected=sum(row["learned_action"] != row["validated_action"] for row in rows),
                  cpu_seconds=sum(case["cpu_seconds"] for case in cases),
                  full_cpu_seconds=sum(case["full_cpu_seconds"] for case in cases))
    Path("preview-index.json").write_text(json.dumps(dict(**report, cases=cases), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
