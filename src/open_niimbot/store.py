"""Settings and saved templates, kept as plain JSON files."""

from __future__ import annotations

import json
import os
import re
import sys
import tempfile
from dataclasses import asdict, dataclass, fields
from pathlib import Path

from . import gallery
from .errors import LabelError, NiimbotError, TemplateNotFound
from .label import Label

_NAME = re.compile(r"\w[\w .-]{0,63}")


def config_dir() -> Path:
    override = os.environ.get("OPEN_NIIMBOT_CONFIG")
    if override:
        return Path(override)
    if sys.platform == "win32":
        base = os.environ.get("APPDATA") or Path.home() / "AppData/Roaming"
    elif sys.platform == "darwin":
        base = Path.home() / "Library/Application Support"
    else:
        base = os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config"
    return Path(base) / "open-niimbot"


def _write(path: Path, text: str) -> None:
    """Replace a file in one step, so readers never see half of it."""
    path.parent.mkdir(parents=True, exist_ok=True)
    handle, temporary = tempfile.mkstemp(dir=path.parent, prefix=".tmp-")
    try:
        with os.fdopen(handle, "w", encoding="utf-8") as file:
            file.write(text)
        os.replace(temporary, path)
    except BaseException:
        os.unlink(temporary)
        raise


@dataclass
class Config:
    printer: str | None = None  # as for --printer, or None to find it
    width: float = 50.0  # default label size in mm
    height: float = 30.0

    @classmethod
    def load(cls) -> Config:
        path = config_dir() / "config.json"
        try:
            data = json.loads(path.read_text("utf-8"))
            known = {f.name for f in fields(cls)}
            return cls(**{k: v for k, v in data.items() if k in known})
        except FileNotFoundError:
            return cls()
        except (ValueError, AttributeError) as error:
            raise NiimbotError(f"The settings file {path} is damaged: {error}") from error

    def save(self) -> None:
        _write(config_dir() / "config.json", json.dumps(asdict(self), indent=2) + "\n")


# Templates


def template_path(name: str) -> Path:
    if not _NAME.fullmatch(name):
        raise LabelError(
            f"{name!r} is not a usable template name. Use letters, digits, spaces, '.', '-', '_'."
        )
    return config_dir() / "templates" / f"{name}.json"


def list_templates() -> list[str]:
    folder = config_dir() / "templates"
    return sorted((p.stem for p in folder.glob("*.json")), key=str.lower)


def load_template(name: str) -> Label:
    """Load a saved template, or else the ready-made design of that name."""
    try:
        return Label.from_json(template_path(name).read_text("utf-8"))
    except FileNotFoundError:
        design = gallery.load(name)
        if design is None:
            raise TemplateNotFound(f"There is no template named {name!r}.") from None
        return design


def save_template(name: str, label: Label) -> Path:
    label.validate()
    path = template_path(name)
    _write(path, label.to_json())
    return path


def delete_template(name: str) -> None:
    try:
        template_path(name).unlink()
    except FileNotFoundError:
        raise TemplateNotFound(f"There is no template named {name!r}.") from None
