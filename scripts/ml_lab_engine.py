"""Experiment specifications and trainer command construction for the ML laboratory."""

from __future__ import annotations

import json
import math
from collections.abc import Mapping
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CATALOG_PATH = ROOT / "scripts/ml_lab_catalog.json"
CORE_PARAMETERS = {"epochs", "generations", "population", "threads", "base_ron", "tune_motor"}

LEGACY_CLI = {
    "walking": {
        "run_dir": "--report-dir",
        "threads": "--threads",
        "epochs": "--qat-epochs",
        "population": "--popsize",
        "generations": ["--cma-gens-intact", "--cma-gens-damaged", "--cma-gens-joint"],
        "base": "--init-ron",
    },
    "navigation": {
        "epochs": "--warmstart-epochs",
        "population": "--popsize",
        "generations": ["--gens"],
        "base": "--base-ron",
    },
    "battle": {
        "epochs": "--warmstart-epochs",
        "population": "--popsize",
        "generations": ["--gens"],
    },
}


class ExperimentError(ValueError):
    pass


def load_catalog(path: Path | None = None) -> dict[str, dict]:
    source = path or CATALOG_PATH
    entries = json.loads(source.read_text(encoding="utf-8"))
    if not isinstance(entries, list):
        raise ExperimentError("Каталог тренеров должен быть JSON-массивом")
    catalog = {}
    for entry in entries:
        if not isinstance(entry, dict) or not isinstance(entry.get("id"), str) or not entry["id"]:
            raise ExperimentError("У каждого тренера должен быть непустой строковый id")
        if entry["id"] in catalog:
            raise ExperimentError(f"Повторный тренер в каталоге: {entry['id']}")
        catalog[entry["id"]] = entry
        option_ids = set()
        for option in entry.get("options", []):
            option_id = option.get("id")
            if not isinstance(option_id, str) or not option_id or option_id in option_ids:
                raise ExperimentError(f"Неверный или повторный параметр в каталоге {entry['id']}")
            option_ids.add(option_id)
        if not isinstance(entry.get("rules", []), list):
            raise ExperimentError(f"rules тренера {entry['id']} должны быть массивом")
    return catalog


def load_experiment(source: str | Path | Mapping) -> dict:
    if isinstance(source, Mapping):
        data = dict(source)
    else:
        path = Path(source)
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except json.JSONDecodeError as error:
            raise ExperimentError(f"Ошибка JSON в {path}: {error}") from error
    if not isinstance(data, dict):
        raise ExperimentError("Эксперимент должен быть JSON-объектом")
    return data


def _integer(name: str, value, minimum: int, maximum: int) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise ExperimentError(f"{name}: нужно целое число")
    if not minimum <= value <= maximum:
        raise ExperimentError(f"{name}: допустим диапазон {minimum}..{maximum}")
    return value


def _boolean(name: str, value) -> bool:
    if not isinstance(value, bool):
        raise ExperimentError(f"{name}: нужно true или false")
    return value


def _option_value(option: dict, value):
    name = option["id"]
    kind = option.get("kind", "string")
    if kind == "integer":
        return _integer(name, value, option.get("min", -(2**31)), option.get("max", 2**31 - 1))
    if kind == "number":
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise ExperimentError(f"{name}: нужно конечное число")
        try:
            value = float(value)
        except (OverflowError, ValueError) as error:
            raise ExperimentError(f"{name}: нужно конечное число") from error
        if not math.isfinite(value):
            raise ExperimentError(f"{name}: нужно конечное число")
        if value < option.get("min", -math.inf) or value > option.get("max", math.inf):
            raise ExperimentError(f"{name}: значение вне допустимого диапазона")
        return value
    if kind == "boolean":
        return _boolean(name, value)
    if kind == "choice":
        if value not in option.get("choices", []):
            raise ExperimentError(f"{name}: выберите одно из {option.get('choices', [])}")
        return value
    if kind in {"string", "path"}:
        if not isinstance(value, str) or not value:
            raise ExperimentError(f"{name}: нужна непустая строка")
        return value
    if kind == "path_list":
        if not isinstance(value, list) or any(not isinstance(item, str) or not item for item in value):
            raise ExperimentError(f"{name}: нужен массив непустых путей")
        return list(value)
    raise ExperimentError(f"{name}: неизвестный тип параметра {kind}")


def _present(value) -> bool:
    return value is not None and value is not False and value != "" and value != []


def _rule_matches(parameters: Mapping, when: Mapping) -> bool:
    for name, expected in when.items():
        actual = parameters.get(name)
        if isinstance(expected, Mapping):
            if "present" in expected and _present(actual) != expected["present"]:
                return False
            if "not" in expected and actual == expected["not"]:
                return False
        elif isinstance(expected, list):
            if actual not in expected:
                return False
        elif actual != expected:
            return False
    return True


def validate_rules(entry: dict, parameters: Mapping) -> None:
    for rule in entry.get("rules", []):
        if not _rule_matches(parameters, rule.get("when", {})):
            continue
        failed = False
        for name in rule.get("require", []):
            failed |= not _present(parameters.get(name))
        for name in rule.get("require_zero", []):
            value = parameters.get(name)
            if isinstance(value, list):
                failed |= any(value)
            else:
                failed |= bool(value)
        if failed:
            raise ExperimentError(rule.get("message", "Нарушена зависимость параметров эксперимента"))


def normalize_experiment(spec: Mapping, catalog: Mapping[str, dict]) -> dict:
    unknown = set(spec) - {"schema", "trainer", "profile", "name", "parameters"}
    if unknown:
        raise ExperimentError(f"Неизвестные поля эксперимента: {', '.join(sorted(unknown))}")
    if spec.get("schema", 1) != 1:
        raise ExperimentError("Поддерживается только schema=1")
    if not isinstance(spec.get("name", ""), str):
        raise ExperimentError("name должен быть строкой")
    trainer = spec.get("trainer")
    if trainer not in catalog:
        raise ExperimentError(f"Неизвестный тренер: {trainer}")
    entry = catalog[trainer]
    profile = spec.get("profile", "quick")
    if profile not in {"quick", "full"}:
        raise ExperimentError("profile должен быть quick или full")
    supplied = spec.get("parameters", {})
    if not isinstance(supplied, Mapping):
        raise ExperimentError("parameters должен быть объектом")
    options = {option["id"]: option for option in entry.get("options", [])}
    unknown = set(supplied) - CORE_PARAMETERS - set(options)
    if unknown:
        raise ExperimentError(f"Неизвестные параметры {trainer}: {', '.join(sorted(unknown))}")

    preset = entry[profile]
    generations = supplied.get("generations", preset["generations"])
    if isinstance(generations, int) and not isinstance(generations, bool):
        generations = [generations] * len(preset["generations"])
    if not isinstance(generations, list) or len(generations) != len(preset["generations"]):
        raise ExperimentError(
            f"generations: нужно одно число или {len(preset['generations'])} значений по этапам"
        )
    limits = entry["budget_limits"]

    def budget_int(name, value, label=None):
        limit = limits[name]
        return _integer(label or name, value, limit["min"], limit["max"])

    parameters = {
        "epochs": budget_int("epochs", supplied.get("epochs", preset["epochs"])),
        "generations": [
            budget_int("generations", value, f"generations[{index}]")
            for index, value in enumerate(generations)
        ],
        "population": budget_int("population", supplied.get("population", preset["population"])),
        "threads": budget_int("threads", supplied.get("threads", 2)),
    }
    if "base_ron" in supplied:
        parameters["base_ron"] = _option_value(
            {"id": "base_ron", "kind": "path"}, supplied["base_ron"]
        )
        if "base" not in entry.get("cli", LEGACY_CLI.get(trainer, {})):
            raise ExperimentError(f"{trainer} не поддерживает исходные веса base_ron")
    if "tune_motor" in supplied:
        parameters["tune_motor"] = _boolean("tune_motor", supplied["tune_motor"])
        if trainer != "navigation" and "tune_motor" not in options:
            raise ExperimentError("tune_motor поддерживается только тренером navigation")

    for name, option in options.items():
        if name in supplied:
            value = supplied[name]
        elif profile in option.get("profiles", {}):
            value = option["profiles"][profile]
        elif "default" in option:
            value = option["default"]
        else:
            continue
        parameters[name] = _option_value(option, value)
    validate_rules(entry, parameters)
    return {
        "schema": 1,
        "trainer": trainer,
        "profile": profile,
        "name": spec.get("name", ""),
        "provided": sorted(supplied),
        "parameters": parameters,
    }


def parse_assignment(assignment: str, entry: dict) -> tuple[str, object]:
    name, separator, raw = assignment.partition("=")
    if not separator or not name:
        raise ExperimentError("--set ожидает ИМЯ=ЗНАЧЕНИЕ")
    options = {option["id"]: option for option in entry.get("options", [])}
    if name not in CORE_PARAMETERS and name not in options:
        raise ExperimentError(f"Неизвестный параметр: {name}")
    kind = options.get(name, {}).get("kind")
    try:
        if kind == "path_list":
            value = json.loads(raw) if raw.lstrip().startswith("[") else [raw]
        elif name == "generations" and raw.lstrip().startswith("["):
            value = json.loads(raw)
        elif name in {"epochs", "generations", "population", "threads"} or kind == "integer":
            value = int(raw)
        elif kind == "number":
            value = float(raw)
        elif name == "tune_motor" or kind == "boolean":
            if raw.lower() not in {"true", "false", "1", "0", "yes", "no"}:
                raise ValueError
            value = raw.lower() in {"true", "1", "yes"}
        else:
            value = raw
    except (ValueError, json.JSONDecodeError) as error:
        raise ExperimentError(f"Неверное значение для {name}: {raw}") from error
    return name, value


def command_for(
    spec: Mapping,
    entry: dict,
    directory: Path,
    worker: Path,
    base: Path | None = None,
    python: str | None = None,
) -> list[str]:
    import sys

    parameters = spec["parameters"]
    cli = entry.get("cli", LEGACY_CLI.get(spec["trainer"], {}))
    command = [
        python or sys.executable,
        "-u",
        str(ROOT / "scripts" / entry["script"]),
        "--rust-bin",
        str(worker),
        "--out-ron",
        str(directory / "model.ron"),
    ]
    for key, value in (
        ("run_dir", directory),
        ("threads", parameters["threads"]),
        ("epochs", parameters["epochs"]),
        ("population", parameters["population"]),
    ):
        if key in cli:
            command.extend([cli[key], str(value)])
    generation_flags = cli.get("generations", [])
    if len(generation_flags) != len(parameters["generations"]):
        raise ExperimentError(f"{spec['trainer']}: не описаны флаги всех этапов generations")
    for flag, value in zip(generation_flags, parameters["generations"], strict=True):
        command.extend([flag, str(value)])
    if base is not None and "base" in cli:
        command.extend([cli["base"], str(base)])

    emitted = set()
    provided = set(spec.get("provided", parameters))
    for option in entry.get("options", []):
        name = option["id"]
        if (
            name not in parameters
            or "flag" not in option
            or (name not in provided and not option.get("emit_default", False))
        ):
            continue
        value = parameters[name]
        if isinstance(value, bool):
            flag = option.get("flag") if value else option.get("false_flag")
            if flag:
                command.append(flag)
        elif isinstance(value, list):
            for item in value:
                command.extend([option["flag"], str(item)])
        else:
            command.extend([option["flag"], str(value)])
        emitted.add(name)
    if parameters.get("tune_motor") and "tune_motor" not in emitted:
        command.append("--no-freeze-motor")
    return command
