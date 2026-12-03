"""Label fresh paired routes in RTS Vox, with additional independent Ridge starts."""

import hashlib
import json
import sys
from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from pathlib import Path


sys.path.insert(0, str(Path(__file__).resolve().parent))
corpus = import_module("score-contact-paired-move-corpus-v1")
contact, pairs = corpus.contact, corpus.pairs
ASSETS = {**corpus.ASSETS, "scorer": Path(__file__).resolve(), "corpus": Path(corpus.__file__).resolve()}
OUTPUT = "contact-ridge-corpus-index.json"


def scopes():
    families = ("ridge",) * 4 + tuple(family for family in contact.FAMILIES if family != "ridge")
    for distance, deployment in enumerate(("close", "approach")):
        for i, family in enumerate(families):
            seed = 20264061 + distance * len(families) + i
            for opponent in contact.OPPONENTS:
                yield family, seed, (i + distance) % 2 == 0, deployment, opponent


def evaluate(scope):
    family, seed, mixed, deployment, opponent = scope
    return pairs.evaluate(family, seed, mixed, deployment=deployment, opponent=opponent)


def main():
    request = json.loads(Path(sys.argv[1]).read_bytes())
    if request != {name: hashlib.sha256(path.read_bytes()).hexdigest() for name, path in ASSETS.items()}:
        raise ValueError("Frozen Ridge corpus assets differ from the request")
    with ThreadPoolExecutor(max_workers=3) as pool:
        cases = list(pool.map(evaluate, scopes()))
    corpus.write_report(cases, "ridge-corpus-v1", OUTPUT)


if __name__ == "__main__":
    main()
