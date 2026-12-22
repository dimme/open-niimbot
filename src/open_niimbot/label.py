"""The label model: what is on a label, independent of how it is drawn.

Labels are stored as JSON. Positions and sizes are in millimetres. Text, QR
and barcode contents may contain ``{field}`` placeholders that are filled in
when printing. Write ``{{`` and ``}}`` for literal braces.
"""

from __future__ import annotations

import base64
import binascii
import json
import re
from collections.abc import Mapping
from dataclasses import asdict, dataclass, field, fields, replace
from typing import Any, ClassVar

from .errors import LabelError

FORMAT_VERSION = 1
MAX_WIDTH = 60.0
MAX_HEIGHT = 300.0
MAX_ELEMENTS = 200
LABEL_TYPES = ("gaps", "black_mark", "transparent")
BARCODE_FORMATS = ("code128", "code39", "ean13", "ean8", "upca", "itf")

_PLACEHOLDER = re.compile(r"\{\{|\}\}|\{([A-Za-z_][A-Za-z0-9_.-]*)\}")


@dataclass
class Element:
    kind: ClassVar[str] = ""
    content: ClassVar[str | None] = None  # the attribute that may hold placeholders
    choices: ClassVar[dict[str, tuple]] = {}

    x: float = 0.0
    y: float = 0.0
    w: float = 10.0
    h: float = 10.0
    rotation: int = 0

    def validate(self) -> None:
        for item in fields(self):
            value = getattr(self, item.name)
            setattr(self, item.name, _coerce(self.kind, item.name, value, item.default))
        for name, allowed in {"rotation": (0, 90, 180, 270), **self.choices}.items():
            if getattr(self, name) not in allowed:
                options = ", ".join(map(str, allowed))
                raise LabelError(f"{self.kind}: '{name}' must be one of {options}.")
        if self.w <= 0 or self.h <= 0:
            raise LabelError(f"{self.kind}: width and height must be positive.")
        if max(abs(self.x), abs(self.y), self.w, self.h) > 2 * MAX_HEIGHT:
            raise LabelError(f"{self.kind}: position or size is out of range.")


@dataclass
class Text(Element):
    kind: ClassVar[str] = "text"
    content: ClassVar[str] = "text"
    choices: ClassVar[dict[str, tuple]] = {
        "align": ("left", "center", "right"),
        "valign": ("top", "middle", "bottom"),
    }

    text: str = "Text"
    font: str = "sans"
    size: float = 12.0  # points
    bold: bool = False
    italic: bool = False
    align: str = "left"
    valign: str = "top"
    shrink: bool = True  # reduce the size until the text fits its box
    inverted: bool = False  # white text on a black box

    def validate(self) -> None:
        super().validate()
        if not 3 <= self.size <= 400:
            raise LabelError("text: 'size' must be between 3 and 400 points.")


@dataclass
class QR(Element):
    kind: ClassVar[str] = "qr"
    content: ClassVar[str] = "data"
    choices: ClassVar[dict[str, tuple]] = {"error_correction": ("L", "M", "Q", "H")}

    data: str = "https://example.com"
    error_correction: str = "M"


@dataclass
class Barcode(Element):
    kind: ClassVar[str] = "barcode"
    content: ClassVar[str] = "data"
    choices: ClassVar[dict[str, tuple]] = {"format": BARCODE_FORMATS}

    data: str = "123456"
    format: str = "code128"
    show_text: bool = True


@dataclass
class Picture(Element):
    kind: ClassVar[str] = "image"
    choices: ClassVar[dict[str, tuple]] = {
        "mode": ("threshold", "dither"),
        "fit": ("contain", "stretch"),
    }

    # A data URI. Paths and links are refused on purpose: label files may come
    # from someone else, and must not be able to read files or reach the network.
    src: str = ""
    mode: str = "threshold"
    threshold: int = 128
    fit: str = "contain"

    def validate(self) -> None:
        super().validate()
        if self.src:
            decode_data_uri(self.src)


@dataclass
class Rect(Element):
    kind: ClassVar[str] = "rect"

    thickness: float = 0.3
    filled: bool = False
    radius: float = 0.0  # of the corners


@dataclass
class Line(Element):
    """A straight line along the longer side of its box."""

    kind: ClassVar[str] = "line"

    thickness: float = 0.3


ELEMENT_TYPES: dict[str, type[Element]] = {
    cls.kind: cls for cls in (Text, QR, Barcode, Picture, Rect, Line)
}


@dataclass
class Label:
    width: float = 50.0
    height: float = 30.0
    density: int = 3
    label_type: str = "gaps"
    elements: list[Element] = field(default_factory=list)
    # Example values, used for previews while designing. They are never printed.
    samples: dict[str, str] = field(default_factory=dict)

    def validate(self) -> None:
        for name in ("width", "height"):
            setattr(self, name, _coerce("label", name, getattr(self, name), 0.0))
        if not (5 <= self.width <= MAX_WIDTH and 5 <= self.height <= MAX_HEIGHT):
            raise LabelError(
                f"The label must be 5 to {MAX_WIDTH:g} mm wide and 5 to {MAX_HEIGHT:g} mm high."
            )
        self.density = _coerce("label", "density", self.density, 0)
        if not 1 <= self.density <= 5:
            raise LabelError("Density must be between 1 and 5.")
        if self.label_type not in LABEL_TYPES:
            raise LabelError(f"'label_type' must be one of {', '.join(LABEL_TYPES)}.")
        if len(self.elements) > MAX_ELEMENTS:
            raise LabelError(f"A label can hold at most {MAX_ELEMENTS} elements.")
        for element in self.elements:
            element.validate()

    # Placeholders

    def field_names(self) -> list[str]:
        """Names of the placeholders in use, in order of appearance."""
        names: dict[str, None] = {}
        for element in self.elements:
            if element.content:
                for match in _PLACEHOLDER.finditer(getattr(element, element.content)):
                    if match[1]:
                        names[match[1]] = None
        return list(names)

    def fill(self, values: Mapping[str, Any]) -> Label:
        """Return a copy with every placeholder replaced.

        A placeholder without a value is an error, so an incomplete label can
        never be printed by accident. Pass an empty string to leave it blank.
        """
        missing = [name for name in self.field_names() if values.get(name) is None]
        if missing:
            raise LabelError(f"Missing a value for: {', '.join(missing)}.")

        def substitute(match: re.Match) -> str:
            return str(values[match[1]]) if match[1] else match[0][0]

        elements = [
            replace(e, **{e.content: _PLACEHOLDER.sub(substitute, getattr(e, e.content))})
            if e.content
            else replace(e)
            for e in self.elements
        ]
        return replace(self, elements=elements)

    def fill_samples(self) -> Label:
        """Fill in example values, falling back to the field name itself."""
        names = self.field_names()
        return self.fill({name: self.samples.get(name) or name for name in names})

    # JSON

    def to_dict(self) -> dict:
        return {
            "version": FORMAT_VERSION,
            "width": self.width,
            "height": self.height,
            "density": self.density,
            "label_type": self.label_type,
            "samples": dict(self.samples),
            "elements": [{"type": e.kind, **asdict(e)} for e in self.elements],
        }

    def to_json(self) -> str:
        return json.dumps(self.to_dict(), indent=2, ensure_ascii=False) + "\n"

    @classmethod
    def from_dict(cls, data: Any) -> Label:
        if not isinstance(data, dict):
            raise LabelError("A label must be a JSON object.")
        data = dict(data)
        if data.pop("version", FORMAT_VERSION) != FORMAT_VERSION:
            raise LabelError("This label was made with a newer version of OpenNiimbot.")
        elements = data.pop("elements", [])
        samples = data.pop("samples", {})
        if not isinstance(elements, list) or not isinstance(samples, dict):
            raise LabelError("'elements' must be a list and 'samples' an object.")
        label = _build(cls, "label", data)
        label.elements = [_element_from_dict(item) for item in elements]
        label.samples = {str(k): str(v) for k, v in samples.items()}
        label.validate()
        return label

    @classmethod
    def from_json(cls, text: str) -> Label:
        try:
            return cls.from_dict(json.loads(text))
        except (json.JSONDecodeError, RecursionError) as error:
            raise LabelError(f"The label is not valid JSON: {error}") from error


def _element_from_dict(data: Any) -> Element:
    if not isinstance(data, dict):
        raise LabelError("Every element must be a JSON object.")
    data = dict(data)
    kind = data.pop("type", None)
    cls = ELEMENT_TYPES.get(kind) if isinstance(kind, str) else None
    if cls is None:
        raise LabelError(f"Unknown element type {kind!r}. Use {', '.join(ELEMENT_TYPES)}.")
    return _build(cls, cls.kind, data)


def _build(cls, name: str, data: dict):
    unknown = set(data) - {f.name for f in fields(cls)}
    if unknown:
        raise LabelError(f"{name}: unknown setting {', '.join(sorted(map(str, unknown)))}.")
    return cls(**data)


def _coerce(owner: str, name: str, value: Any, default: Any) -> Any:
    """Check a value from JSON against the type of the setting's default."""
    is_number = (
        isinstance(value, (int, float)) and not isinstance(value, bool) and abs(value) < 1e9
    )
    if isinstance(default, bool):
        if isinstance(value, bool):
            return value
    elif isinstance(default, str):
        if isinstance(value, str) or is_number:
            return str(value)
    elif isinstance(default, float):
        if is_number:
            return float(value)
    elif is_number and value == int(value):
        return int(value)
    raise LabelError(f"{owner}: '{name}' has an invalid value.")


def decode_data_uri(src: str) -> bytes:
    match = re.match(r"data:image/[\w.+-]+;base64,", src)
    if not match:
        raise LabelError("image: 'src' must be a data:image/...;base64 URI.")
    try:
        return base64.b64decode(src[match.end() :], validate=True)
    except (binascii.Error, ValueError) as error:
        raise LabelError("image: 'src' is not valid base64.") from error


def encode_data_uri(data: bytes, kind: str = "png") -> str:
    return f"data:image/{kind};base64,{base64.b64encode(data).decode()}"
