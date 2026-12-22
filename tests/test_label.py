import io

import pytest
import zxingcpp
from PIL import Image

from open_niimbot import render as render_module
from open_niimbot.errors import LabelError
from open_niimbot.label import Label, Text, encode_data_uri
from open_niimbot.render import render, to_png


def label(*elements, **options):
    return Label.from_dict({"elements": list(elements), **options})


def scan(image):
    # Scanners need white space around a code, as on a real label.
    page = Image.new("L", (image.width + 80, image.height + 80), 255)
    page.paste(image, (40, 40))
    return [result.text for result in zxingcpp.read_barcodes(page)]


def ink_box(image):
    return Image.eval(image.convert("L"), lambda v: 255 - v).getbbox()


def picture(size=(40, 20), color="black", mode="RGB"):
    buffer = io.BytesIO()
    Image.new(mode, size, color).save(buffer, "PNG")
    return encode_data_uri(buffer.getvalue())


def test_json_round_trip():
    original = label(
        {"type": "text", "text": "{a}", "size": 9},
        {"type": "qr"}, {"type": "barcode"}, {"type": "rect"}, {"type": "line"},
        {"type": "image", "src": picture()},
        samples={"a": "x"}, density=4,
    )  # fmt: skip
    assert Label.from_json(original.to_json()) == original


def test_fields():
    template = label(
        {"type": "text", "text": "{{literal}} {name} {order.id}"}, {"type": "qr", "data": "{name}"}
    )
    assert template.field_names() == ["name", "order.id"]
    filled = template.fill({"name": "{order.id}", "order.id": 7})
    assert filled.elements[0].text == "{literal} {order.id} 7"  # values are not expanded again
    assert template.elements[0].text.startswith("{{")
    with pytest.raises(LabelError, match="order.id"):
        template.fill({"name": "x"})


def test_samples_are_never_used_for_printing():
    template = label({"type": "text", "text": "{name}"}, samples={"name": "Anna"})
    assert template.fill_samples().elements[0].text == "Anna"
    with pytest.raises(LabelError):
        template.fill({})


@pytest.mark.parametrize(
    "bad",
    [
        [],
        {"width": 500},
        {"width": "wide"},
        {"width": float("nan")},
        {"width": 10**400},
        {"density": 9},
        {"label_type": []},
        {"version": 2},
        {"surprise": 1},
        {"elements": {}},
        {"elements": [{"type": "nope"}]},
        {"elements": [{"type": []}]},
        {"elements": [{"type": "text", "w": -1}]},
        {"elements": [{"type": "text", "bold": 1}]},
        {"elements": [{"type": "text", "size": 1e8}]},
        {"elements": [{"type": "text", "rotation": 45}]},
        {"elements": [{"type": "image", "src": "/etc/passwd"}]},
        {"elements": [{"type": "image", "src": "https://example.com/a.png"}]},
        {"elements": [{"type": "text"}] * 201},
    ],
)
def test_invalid_labels(bad):
    with pytest.raises(LabelError):
        Label.from_dict(bad)


@pytest.mark.parametrize("rotation", [0, 90, 180, 270])
def test_qr_codes_scan(rotation):
    content = "https://shop.example.com/orders/10042?q=åäö"
    element = {"type": "qr", "x": 5, "y": 3, "w": 20, "h": 24, "data": content}
    assert scan(render(label({**element, "rotation": rotation}))) == [content]


@pytest.mark.parametrize(
    "kind, data, expected",
    [
        ("code128", "ABC-12345", "ABC-12345"),
        ("code39", "ABC123", "ABC123"),
        ("ean13", "590123412345", "5901234123457"),
        ("ean8", "9638507", "96385074"),
        ("itf", "123456", "123456"),
    ],
)
def test_barcodes_scan(kind, data, expected):
    element = {"type": "barcode", "x": 1, "y": 2, "w": 48, "h": 20, "data": data, "format": kind}
    assert scan(render(label(element))) == [expected]


def test_barcodes_scan_even_inside_a_tight_box():
    area = {"x": 4, "y": 5, "w": 42, "h": 12}
    frame = {"type": "rect", **area}
    assert scan(render(label(frame, {"type": "barcode", "data": "B1-TEST", **area}))) == ["B1-TEST"]


@pytest.mark.parametrize(
    "element",
    [
        {"type": "barcode", "format": "ean13", "data": "hello"},
        {"type": "barcode", "data": "a very long text that cannot fit", "w": 10},
        {"type": "barcode", "data": "naïve ☃", "w": 48},
        {"type": "qr", "data": "x" * 200, "w": 5, "h": 5},
        {"type": "qr", "data": "x" * 5000, "w": 40, "h": 40},
        {"type": "image", "src": "data:image/png;base64,AAAA"},
    ],
)
def test_content_that_cannot_be_drawn_is_reported(element):
    with pytest.raises(LabelError):
        render(label(element))


def test_empty_fields_leave_blank_space():
    elements = [{"type": "text", "text": ""}, {"type": "qr", "data": ""}, {"type": "image"},
                {"type": "barcode", "data": ""}]  # fmt: skip
    assert ink_box(render(label(*elements))) is None


def test_text_shrinks_into_its_box():
    text = {"type": "text", "x": 5, "y": 5, "w": 20, "h": 8, "size": 40}
    image = render(label({**text, "text": "Donaudampfschifffahrt again and again"}))
    left, top, right, bottom = ink_box(image)
    assert left >= 40 and top >= 40 and right <= 200 and bottom <= 104


def test_text_alignment():
    def box(**options):
        element = {"type": "text", "x": 0, "y": 0, "w": 50, "h": 30, "text": "Hi", **options}
        return ink_box(render(label(element)))

    assert box(align="left")[0] < box(align="center")[0] < box(align="right")[0]
    assert box(valign="top")[1] < box(valign="middle")[1] < box(valign="bottom")[1]


def test_bold_is_heavier():
    def ink(bold):
        image = render(Label(elements=[Text(w=50, h=30, text="Weight", size=30, bold=bold)]))
        return image.convert("L").histogram()[0]

    assert ink(True) > ink(False) * 1.1


def test_pictures():
    solid = {"type": "image", "x": 5, "y": 5, "w": 20, "h": 20, "src": picture()}
    assert ink_box(render(label(solid))) == (40, 80, 200, 160)  # keeps its proportions
    assert ink_box(render(label({**solid, "fit": "stretch"}))) == (40, 40, 200, 200)
    clear = {**solid, "src": picture(color=(0, 0, 0, 0), mode="RGBA")}
    assert ink_box(render(label(clear))) is None  # transparent means paper


def test_elements_may_hang_over_the_edge():
    image = render(label({"type": "rect", "x": -5, "y": -5, "w": 100, "h": 100, "filled": True}))
    assert image.size == (400, 240)
    assert image.convert("L").getextrema() == (0, 0)


def test_png_carries_the_resolution():
    image = Image.open(io.BytesIO(to_png(render(Label()))))
    assert round(image.info["dpi"][0]) == 203


def test_white_on_black_text():
    element = {"type": "text", "text": "Hi", "w": 20, "h": 10, "size": 14}
    plain = render(label(element, width=20, height=10))
    inverted = render(label({**element, "inverted": True}, width=20, height=10))
    assert plain.getpixel((0, 0)) and not inverted.getpixel((0, 0))
    dark = [sum(not v for v in image.convert("L").tobytes()) for image in (plain, inverted)]
    assert sum(dark) == plain.width * plain.height  # the same letters, only swapped
    assert ink_box(render(label({**element, "inverted": True, "text": ""}))) is None


def test_round_corners():
    box = {"type": "rect", "w": 20, "h": 10, "filled": True}
    square = render(label(box, width=20, height=10))
    rounded = render(label({**box, "radius": 99}, width=20, height=10))
    assert not square.getpixel((0, 0)) and rounded.getpixel((0, 0))
    assert ink_box(rounded) == ink_box(square)


def test_fonts_on_windows(monkeypatch):
    fonts = ("arial", "arial bold", "times new roman italic", "consolas", "comic sans ms")
    monkeypatch.setattr(render_module, "_windows_fonts", lambda: {name: name for name in fonts})
    find = render_module._find_windows_font
    assert find("sans", True, False) == "arial bold"
    assert find("serif", False, True) == "times new roman italic"
    assert find("monospace", True, False) == "consolas"  # no bold one, so the nearest
    assert find("Comic Sans MS", False, False) == "comic sans ms"
    assert find("Missing", True, False) == "arial bold"
    assert find("Missing", True, True) is None
