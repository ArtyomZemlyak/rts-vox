"""Collect verified, complete V9 runs for the four-project Foundry importer."""
import argparse
import json
from pathlib import Path
import shutil

from aaa_measure import compare_package, validate_v9
from aaa_recipe import MODELS, verify_manifest
from vxm2_to_foundry import MODELS as PROJECTS, convert


def collect(homes, output, concepts):
    if output.exists():
        raise ValueError(f"Choose a fresh collection directory: {output}")
    staged = []
    for kind, model in PROJECTS.items():
        home = homes[model].resolve()/model
        run = (home/(home/"CURRENT").read_text().strip()).resolve()
        if run.parent != home:
            raise ValueError("Invalid run pointer")
        manifest = verify_manifest(run)
        provenance = manifest["provenance"]
        if (not manifest["complete"] or manifest["id"] != run.name
                or provenance.get("surface",{}).get("model") != model
                or provenance["surface"]["version"] != 9):
            raise ValueError(f"Wrong V9 manifest for {model}")
        convert(kind,run/"studio",preserve_body=True,check_only=True)
        metrics = compare_package(run,model)
        validate_v9(metrics,manifest["audit"])
        src = concepts[model]
        entry = dict(id=model,title=src["title"],subtitle=src["subtitle"],concept=src["concept"],
                     baked_dir=str(run/"baked"),studio_dir=str(run/"studio"),glb_name=MODELS[model].glb,
                     slots={key:str(run/manifest["slots"][key]) for key in ("clean","rear","break")})
        staged.append((model,run,metrics,entry))
        print(kind, metrics["cells"], metrics["sha"],flush=True)
    for model,run,metrics,_ in staged:
        destination = output/model
        shutil.copytree(run/"studio",destination/"studio")
        (destination/"panel-metrics.json").write_text(json.dumps(metrics,indent=2),encoding="utf8")
    (output/"showcase.json").write_text(json.dumps([row[-1] for row in staged],indent=2,
                                                   ensure_ascii=False),encoding="utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs",type=Path,required=True)
    parser.add_argument("--override",action="append",default=[],metavar="MODEL=RUNS")
    parser.add_argument("--concepts",type=Path,required=True,help="Existing Showcase config for titles and concepts")
    parser.add_argument("--out",type=Path,required=True)
    args = parser.parse_args()
    roots = dict.fromkeys(PROJECTS.values(),args.runs)
    for option in args.override:
        key,folder = option.split("=",1)
        if key not in roots:
            parser.error(f"Unknown model: {key}")
        roots[key] = Path(folder)
    collect(roots,args.out,{r["id"]:r for r in json.loads(args.concepts.read_text(encoding="utf-8-sig"))})
