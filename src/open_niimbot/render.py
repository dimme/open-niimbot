"""Draws a label into the exact dots the printer will burn.

Previews and prints both use this, so what you see is what comes out.
"""

from __future__ import annotations

import io
import math
import os
import subprocess
import sys
import warnings
from functools import lru_cache
from pathlib import Path

import barcode as python_barcode
import segno
from barcode.errors import BarcodeError
from PIL import Image, ImageDraw, ImageFont, ImageOps

from .errors import LabelError
from .label import QR, Barcode, Element, Label, Line, Picture, Rect, Text, decode_data_uri

DPI = 203
DOTS_PER_MM = 8  # 203 dpi is 7.99 dots per mm
MIN_POINTS = 4
MAX_IMAGE_PIXELS = 50_000_000
QUIET_MODULES = 10  # blank margin that scanners need beside a barcode
WHITE, BLACK = 1, 0


def dots(mm: float) -> int:
    return round(mm * DOTS_PER_MM)


def render(label: Label) -> Image.Image:
    """Render a label whose placeholders are already filled in."""
    image = Image.new("1", (dots(label.width), dots(label.height)), WHITE)
    for element in label.elements:
        box = (max(1, dots(element.w)), max(1, dots(element.h)))
        turned = element.rotation in (90, 270)
        tile = _DRAW[type(element)](element, box[::-1] if turned else box)
        if tile is None:
            continue
        # The mask holds the ink. Only ink is pasted, so elements can overlap.
        mask = ImageOps.invert(tile.convert("L")).convert("1")
        if element.rotation:
            mask = mask.rotate(-element.rotation, expand=True)
        image.paste(BLACK, (dots(element.x), dots(element.y)), mask)
    return image


def to_png(image: Image.Image) -> bytes:
    buffer = io.BytesIO()
    image.save(buffer, "PNG", dpi=(DPI, DPI))
    return buffer.getvalue()


# Text


@lru_cache(maxsize=256)
def find_font(family: str, bold: bool, italic: bool) -> tuple[str, int] | None:
    """Locate a font file, using the registry on Windows and fontconfig elsewhere."""
    if sys.platform == "win32":
        path = _find_windows_font(family, bold, italic)
        return (path, 0) if path else None
    # fontconfig gives these characters a meaning in patterns.
    name = "".join(c for c in family if c not in "\\:,=-\0").strip() or "sans"
    pattern = f"{name}:weight={200 if bold else 80}:slant={100 if italic else 0}"
    try:
        result = subprocess.run(
            ["fc-match", "-f", "%{file}\n%{index}", "--", pattern],
            capture_output=True,
            text=True,
            timeout=10,
            check=True,
        )
        path, index = result.stdout.split("\n")
        # The high bits select a named style of a variable font.
        return path, int(index) & 0xFFFF
    except (OSError, ValueError, subprocess.SubprocessError):
        return None


WINDOWS_FONTS = {"sans": "arial", "serif": "times new roman", "monospace": "consolas"}


def _find_windows_font(family: str, bold: bool, italic: bool) -> str | None:
    fonts = _windows_fonts()
    style = " bold" * bold + " italic" * italic
    family = family.lower()
    family = WINDOWS_FONTS.get(family, family)
    for name in (family + style, family, "arial" + style):
        if name in fonts:
            return fonts[name]
    return None


@lru_cache(maxsize=1)
def _windows_fonts() -> dict[str, str]:
    """Return the font files by name, such as "arial bold italic"."""
    import winreg

    folder = Path(os.environ.get("WINDIR", "C:/Windows")) / "Fonts"
    fonts = {}
    for root in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
        try:
            key = winreg.OpenKey(root, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts")
        except OSError:
            continue
        with key:
            for index in range(winreg.QueryInfoKey(key)[1]):
                title, file, _ = winreg.EnumValue(key, index)
                # A collection lists its fonts as "One & Two (TrueType)". Only the
                # first can be used, as the others need their place in the file.
                name = title.partition(" (")[0].partition(" & ")[0].lower()
                fonts[name] = str(folder / str(file))  # an absolute path stays as it is
    return fonts


@lru_cache(maxsize=512)
def load_font(family: str, points: float, bold: bool, italic: bool):
    size = max(1, round(points * DPI / 72))
    found = find_font(family, bold, italic)
    if found:
        try:
            font = ImageFont.truetype(found[0], size, index=found[1])
            _select_weight(font, bold)
            return font
        except OSError:
            pass
    return ImageFont.load_default(size)


def _select_weight(font: ImageFont.FreeTypeFont, bold: bool) -> None:
    """Variable fonts hold every weight in one file, so pick the right one."""
    try:
        axes = font.get_variation_axes()
    except (OSError, NotImplementedError):
        return
    values = []
    for axis in axes:
        name = axis.get("name", b"")
        name = name.decode("ascii", "replace") if isinstance(name, bytes) else str(name)
        wanted = (700 if bold else 400) if name.lower() == "weight" else axis["default"]
        values.append(max(axis["minimum"], min(axis["maximum"], wanted)))
    font.set_variation_by_axes(values)


def _wrap(text: str, font, width: int) -> list[str]:
    lines = []
    for paragraph in text.replace("\r\n", "\n").split("\n"):
        line = ""
        for word in paragraph.split(" "):
            candidate = f"{line} {word}" if line else word
            if font.getlength(candidate) <= width:
                line = candidate
                continue
            if line:
                lines.append(line)
            # A word that is wider than the box has to be broken up.
            while len(word) > 1 and font.getlength(word) > width:
                cut = len(word) - 1
                while cut > 1 and font.getlength(word[:cut]) > width:
                    cut -= 1
                lines.append(word[:cut])
                word = word[cut:]
            line = word
        lines.append(line)
    return lines


def _layout(element: Text, points: float, width: int):
    font = load_font(element.font, points, element.bold, element.italic)
    ascent, descent = font.getmetrics()
    return font, _wrap(element.text, font, width), ascent + descent


def _breaks_words(element: Text, font, width: int) -> bool:
    return any(font.getlength(word) > width for word in element.text.split())


def _draw_text(element: Text, box: tuple[int, int]) -> Image.Image | None:
    if not element.text.strip():
        return None
    # Keep letters away from the edge of a black box.
    inset = dots(1) if element.inverted else 0
    width, height = max(1, box[0] - 2 * inset), box[1]
    points = element.size
    font, lines, line_height = _layout(element, points, width)
    if element.shrink:
        while points > MIN_POINTS and (
            len(lines) * line_height > height or _breaks_words(element, font, width)
        ):
            points = max(MIN_POINTS, points - 0.5)
            font, lines, line_height = _layout(element, points, width)
    image = Image.new("1", box, WHITE)
    draw = ImageDraw.Draw(image)
    draw.fontmode = "1"  # no smoothing, the printer has no grey
    spare = height - len(lines) * line_height
    top = {"top": 0, "middle": spare // 2, "bottom": spare}[element.valign]
    for number, line in enumerate(lines):
        gap = width - font.getlength(line)
        left = {"left": 0, "center": gap / 2, "right": gap}[element.align]
        position = (inset + round(left), top + number * line_height)
        draw.text(position, line, fill=BLACK, font=font)
    if element.inverted:
        image = ImageOps.invert(image.convert("L")).convert("1")
    return image


# Codes


def _draw_qr(element: QR, box: tuple[int, int]) -> Image.Image | None:
    if not element.data:
        return None
    try:
        code = segno.make(element.data, error=element.error_correction, micro=False)
    except (segno.DataOverflowError, ValueError) as error:
        raise LabelError(f"The QR code cannot hold this content: {error}") from error
    matrix = [bytes(row) for row in code.matrix]
    size = len(matrix)
    scale = min(box) // size
    if scale < 1:
        raise LabelError(
            f"The QR code is too small for its content. Make it at least "
            f"{math.ceil(size / DOTS_PER_MM)} mm wide, or shorten the content."
        )
    code_image = Image.new("1", (size, size), WHITE)
    code_image.putdata([BLACK if dark else WHITE for row in matrix for dark in row])
    code_image = code_image.resize((size * scale, size * scale), Image.Resampling.NEAREST)
    image = Image.new("1", box, WHITE)
    image.paste(code_image, ((box[0] - size * scale) // 2, (box[1] - size * scale) // 2))
    return image


def _draw_barcode(element: Barcode, box: tuple[int, int]) -> Image.Image | None:
    if not element.data:
        return None
    width, height = box
    options = {"add_checksum": False} if element.format == "code39" else {}
    try:
        code = python_barcode.get_barcode_class(element.format)(element.data, **options)
        bars = "".join(code.build()).strip("0")
        caption = code.get_fullcode()
    except (BarcodeError, ValueError, KeyError, IndexError) as error:
        detail = str(error) or "unsupported content"
        raise LabelError(f"Invalid {element.format} barcode {element.data!r}: {detail}") from error
    needed = len(bars) + 2 * QUIET_MODULES
    module = width // needed
    if module < 1:
        raise LabelError(
            f"The barcode is too narrow for {element.data!r}. "
            f"Make it at least {math.ceil(needed / DOTS_PER_MM)} mm wide."
        )
    image = Image.new("1", box, WHITE)
    draw = ImageDraw.Draw(image)
    bar_height = height
    if element.show_text:
        font = load_font("sans", 7, False, False)
        ascent, descent = font.getmetrics()
        if height > 2 * (ascent + descent):
            bar_height = height - ascent - descent
            left = (width - font.getlength(caption)) / 2
            draw.fontmode = "1"
            draw.text((round(left), bar_height), caption, fill=BLACK, font=font)
    start = (width - len(bars) * module) // 2
    for position, bar in enumerate(bars):
        if bar == "1":
            x = start + position * module
            draw.rectangle((x, 0, x + module - 1, bar_height - 1), fill=BLACK)
    return image


# Graphics


@lru_cache(maxsize=16)
def _load_picture(src: str) -> Image.Image:
    data = decode_data_uri(src)
    try:
        with warnings.catch_warnings():
            warnings.simplefilter("ignore", Image.DecompressionBombWarning)
            picture = Image.open(io.BytesIO(data), formats=["PNG", "JPEG", "GIF", "BMP", "WEBP"])
        if picture.width * picture.height > MAX_IMAGE_PIXELS:
            raise LabelError("The image is too large.")
        picture = ImageOps.exif_transpose(picture).convert("RGBA")
    except LabelError:
        raise
    except Exception as error:  # Pillow raises many types for damaged files
        raise LabelError(f"The image could not be read: {error}") from error
    paper = Image.new("RGBA", picture.size, "white")
    return Image.alpha_composite(paper, picture).convert("L")


def _draw_picture(element: Picture, box: tuple[int, int]) -> Image.Image | None:
    if not element.src:
        return None
    picture = _load_picture(element.src)
    size = box
    if element.fit == "contain":
        factor = min(box[0] / picture.width, box[1] / picture.height)
        size = tuple(max(1, round(side * factor)) for side in picture.size)
    if size != picture.size:
        picture = picture.resize(size, Image.Resampling.LANCZOS)
    if element.mode == "dither":
        picture = picture.convert("1")
    else:
        picture = picture.point(lambda v: 255 if v >= element.threshold else 0).convert("1")
    image = Image.new("1", box, WHITE)
    image.paste(picture, ((box[0] - size[0]) // 2, (box[1] - size[1]) // 2))
    return image


def _draw_rect(element: Rect, box: tuple[int, int]) -> Image.Image:
    image = Image.new("1", box, WHITE)
    ImageDraw.Draw(image).rounded_rectangle(
        (0, 0, box[0] - 1, box[1] - 1),
        radius=max(0, min(dots(element.radius), min(box) // 2)),
        outline=BLACK,
        width=max(1, dots(element.thickness)),
        fill=BLACK if element.filled else None,
    )
    return image


def _draw_line(element: Line, box: tuple[int, int]) -> Image.Image:
    image = Image.new("1", box, WHITE)
    thickness = max(1, dots(element.thickness))
    if box[0] >= box[1]:
        area = (0, 0, box[0] - 1, min(thickness, box[1]) - 1)
    else:
        area = (0, 0, min(thickness, box[0]) - 1, box[1] - 1)
    ImageDraw.Draw(image).rectangle(area, fill=BLACK)
    return image


_DRAW: dict[type[Element], object] = {
    Text: _draw_text,
    QR: _draw_qr,
    Barcode: _draw_barcode,
    Picture: _draw_picture,
    Rect: _draw_rect,
    Line: _draw_line,
}
