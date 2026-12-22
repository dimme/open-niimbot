"""The ready-made designs that come with OpenNiimbot.

They are ordinary label files in ``designs/CATEGORY/NAME.json``. To add one, draw
it in the app, export it, and put the file there.
"""

from __future__ import annotations

from functools import lru_cache
from pathlib import Path

from PIL import Image, ImageDraw

from .label import Label
from .render import dots, load_font, render

FOLDER = Path(__file__).parent / "designs"


@lru_cache(maxsize=1)
def _files() -> dict[str, Path]:
    paths = sorted(FOLDER.glob("*/*.json"), key=lambda path: (path.parent.name, path.stem))
    return {path.stem: path for path in paths}


def categories() -> dict[str, list[str]]:
    """Return the names of the designs in each category."""
    result: dict[str, list[str]] = {}
    for name, path in _files().items():
        result.setdefault(path.parent.name, []).append(name)
    return result


def title(name: str) -> str:
    return name.replace("-", " ").capitalize()


def load(name: str) -> Label | None:
    path = _files().get(name)
    return Label.from_json(path.read_text("utf-8")) if path else None


def overview(names: list[str], columns: int = 6) -> Image.Image:
    """Draw the designs, with their example values, on one sheet."""
    gap, caption = dots(2), dots(5)
    font = load_font("sans", 9, False, False)
    images = [render(load(name).fill_samples()) for name in names]
    rows = [range(i, min(i + columns, len(names))) for i in range(0, len(names), columns)]
    column = max(image.width for image in images) + gap
    heights = [max(images[i].height for i in row) + caption + gap for row in rows]
    sheet = Image.new("L", (gap + column * min(columns, len(names)), gap + sum(heights)), 215)
    draw = ImageDraw.Draw(sheet)
    top = gap
    for row, height in zip(rows, heights, strict=True):
        for position, i in enumerate(row):
            left = gap + position * column
            draw.text((left, top), names[i], fill=0, font=font)
            sheet.paste(images[i], (left, top + caption))
        top += height
    return sheet
