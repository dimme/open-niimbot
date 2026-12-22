import pytest
import zxingcpp
from PIL import Image

from open_niimbot import gallery, store
from open_niimbot.cli import main
from open_niimbot.errors import LabelError
from open_niimbot.label import QR, Barcode, Text
from open_niimbot.render import MIN_POINTS, dots, load_font, render

NAMES = [name for names in gallery.categories().values() for name in names]


def scan(image):
    page = Image.new("L", (image.width + 80, image.height + 80), 255)
    page.paste(image, (40, 40))
    return {result.text for result in zxingcpp.read_barcodes(page)}


def test_names_are_unique():
    files = list(gallery.FOLDER.glob("*/*.json"))
    assert len(files) == len(NAMES) > 50


@pytest.mark.parametrize("name", NAMES)
def test_design(name):
    label = gallery.load(name)
    assert set(label.samples) == set(label.field_names())
    filled = label.fill_samples()
    for element in filled.elements:
        # The print head leaves 1 mm blank on each side of a 50 mm label.
        assert element.x >= 1 and element.x + element.w <= label.width - 1
        assert element.y >= 0 and element.y + element.h <= label.height
        if isinstance(element, Text):  # one line at the smallest size has to fit
            assert element.font in ("sans", "serif", "monospace")
            font = load_font(element.font, MIN_POINTS, element.bold, element.italic)
            turned = element.rotation in (90, 270)
            assert sum(font.getmetrics()) <= dots(element.w if turned else element.h)
    codes = {e.data for e in filled.elements if isinstance(e, (QR, Barcode))}
    assert codes <= scan(render(filled))
    # Fields may be left blank.
    assert render(label.fill(dict.fromkeys(label.field_names(), "")))


def test_print_a_design(tmp_path, capsys):
    target = tmp_path / "jar.png"
    command = ["print", "jar", "--set", "name=Sugar", "--preview", str(target)]
    assert main(command) == 1
    assert "note" in capsys.readouterr().err
    assert main([*command, "--set", "note="]) == 0
    assert Image.open(target).size == (400, 240)


def test_own_templates_go_first():
    mine = gallery.load("jar")
    mine.width = 40
    store.save_template("jar", mine)
    assert store.load_template("jar").width == 40
    store.delete_template("jar")
    assert store.load_template("jar").width == 50
    with pytest.raises(LabelError):
        store.load_template("no-such-design")


def test_list_and_overview(tmp_path, capsys):
    assert main(["designs"]) == 0
    output = capsys.readouterr().out
    assert all(f"  {name}  " in output for name in NAMES)
    assert main(["designs", "keys"]) == 0
    output = capsys.readouterr().out
    assert "key-tag" in output and "freezer" not in output
    target = tmp_path / "all.png"
    assert main(["designs", "cables", "--preview", str(target)]) == 0
    assert Image.open(target).height > 240
