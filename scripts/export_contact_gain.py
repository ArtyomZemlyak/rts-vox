import argparse
import json
from pathlib import Path


SCALE = 1_000_000
COEFFICIENTS = 18


def export_gain(source, output):
    policy = json.loads(source.read_text(encoding="utf-8-sig"))
    if not isinstance(policy, dict):
        raise ValueError("Expected a trained forecast policy object")
    weights = policy.get("forecast")
    cutoff = policy.get("cutoff")
    if not isinstance(weights, list) or len(weights) != COEFFICIENTS:
        raise ValueError("Expected 18 forecast coefficients")
    if type(cutoff) not in (int, float) or not 0 <= cutoff <= 1:
        raise ValueError("The cutoff must be between zero and one")
    if any(type(weight) not in (int, float) or not -1 <= weight <= 1 for weight in weights):
        raise ValueError("Each coefficient must be between minus one and one")
    coefficients = [round(value * SCALE) for value in [cutoff, *weights]]
    with output.open("x", encoding="ascii") as stream:
        stream.write(",".join(map(str, coefficients)) + "\n")


def main():
    parser = argparse.ArgumentParser(description="Export a trained 40/80/160 forecast gain policy for the battle worker.")
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    export_gain(args.source, args.output)


if __name__ == "__main__":
    main()
