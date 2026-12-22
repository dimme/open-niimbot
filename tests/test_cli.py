import json
from pathlib import Path

import pytest
from PIL import Image

from open_niimbot import store
from open_niimbot.cli import main
from open_niimbot.errors import NiimbotError

ORDER = str(Path(__file__).parent.parent / "examples/order.json")
FIELDS = ["--set", "order_id=1", "--set", "customer=Anna", "--set", "items=Tea", "--set", "url=u"]


@pytest.fixture
def sim(tmp_path):
    folder = tmp_path / "printed"
    return ["--printer", f"sim:{folder}"], folder


def test_print_template(sim, capsys):
    port, folder = sim
    assert main(["templates", "import", ORDER]) == 0
    assert main(["templates", "import", ORDER]) == 1  # does not overwrite
    assert main(["print", "order", *FIELDS, "-n", "2", *port]) == 0
    (page,) = folder.iterdir()
    assert page.name.endswith("-x2.png")
    assert Image.open(page).size == (384, 240)
    assert "Printed 2 labels." in capsys.readouterr().out


def test_missing_field_prints_nothing(sim, capsys):
    port, folder = sim
    assert main(["print", ORDER, "--set", "order_id=1", *port]) == 1
    assert not folder.exists()
    assert "customer, items, url" in capsys.readouterr().err


def test_csv(sim, tmp_path):
    port, folder = sim
    data = tmp_path / "orders.csv"
    data.write_text("order_id,customer,items\n1,Åsa,Tea\n2,Bo,\n", "utf-8")
    assert main(["print", ORDER, "--csv", str(data), "--set", "url=u", *port]) == 0
    assert len(list(folder.iterdir())) == 2


@pytest.mark.parametrize(
    "command",
    [
        ["text", r"Hello\nWorld", "--bold"],
        ["qr", "https://example.com"],
        ["qr", "https://example.com", "--caption", "Scan me", "--size", "30x50"],
        ["barcode", "ABC-123"],
        ["image", "PICTURE", "--dither"],
    ],
)
def test_quick_labels(command, tmp_path):
    source, target = tmp_path / "in.png", tmp_path / "out.png"
    Image.linear_gradient("L").save(source)
    command = [str(source) if part == "PICTURE" else part for part in command]
    assert main([*command, "--preview", str(target)]) == 0
    assert Image.open(target).convert("L").getextrema() == (0, 255)


def test_status_json(sim, capsys):
    assert main(["status", "--json", *sim[0]]) == 0
    assert json.loads(capsys.readouterr().out)["battery"] == 100


def test_config(capsys):
    assert main(["config", "--size", "40x20", "--printer", "sim:/x"]) == 0
    assert (store.Config.load().width, store.Config.load().printer) == (40, "sim:/x")
    assert main(["config", "--size", "900x20"]) == 1
    assert store.Config.load().width == 40


def test_web_origins():
    assert main(["web", "allow", "Shop.example.com/orders"]) == 0
    assert main(["web", "allow", "http://localhost:3000"]) == 0
    assert store.Config.load().allowed_origins == [
        "https://shop.example.com", "http://localhost:3000",
    ]  # fmt: skip
    assert main(["web", "deny", "https://shop.example.com"]) == 0
    assert main(["web", "deny", "https://shop.example.com"]) == 1


def test_origin_forms():
    assert store.normalize_origin("https://a.se:443/") == "https://a.se"
    assert store.normalize_origin("http://[::1]:80") == "http://[::1]"
    assert store.normalize_origin("https://räksmörgås.se") == "https://xn--rksmrgs-5wao1o.se"
    for bad in ("", "ftp://a.se", "https://", "https://a.se:99999"):
        with pytest.raises(NiimbotError):
            store.normalize_origin(bad)


@pytest.mark.parametrize("name", ["../evil", "a/b", ".hidden", "", "x" * 65])
def test_template_names_stay_in_their_folder(name):
    with pytest.raises(NiimbotError):
        store.template_path(name)
