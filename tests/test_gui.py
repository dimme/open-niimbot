import os

import pytest

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
pytest.importorskip("PySide6.QtWidgets")

from PySide6.QtCore import QPoint, Qt
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication, QLineEdit, QPlainTextEdit

from open_niimbot import bluetooth, gallery, store
from open_niimbot.errors import BluetoothUnavailable
from open_niimbot.gui import app as app_module
from open_niimbot.gui import dialogs
from open_niimbot.gui.app import NEW_ELEMENTS, MainWindow
from open_niimbot.gui.dialogs import DesignDialog, PrintDialog, PrinterDialog


@pytest.fixture
def app():
    return QApplication.instance() or QApplication([])


@pytest.fixture
def window(app, tmp_path):
    window = MainWindow(f"sim:{tmp_path / 'printed'}", watch_printer=False)
    window.show()
    yield window
    window._saved = window._current = window.label.to_json()
    window.close()


def drag(canvas, start, end):
    QTest.mousePress(canvas, Qt.MouseButton.LeftButton, pos=start)
    QTest.mouseMove(canvas, end)
    QTest.mouseRelease(canvas, Qt.MouseButton.LeftButton, pos=end)


def test_every_element_can_be_added_and_undone(window):
    for kind in NEW_ELEMENTS:
        window.add(kind)
        assert window.canvas.selection.kind == kind
    assert len(window.label.elements) == 6
    for _ in range(6):
        window.undo()
    assert window.label.elements == []
    window.redo()
    assert [e.kind for e in window.label.elements] == ["text"]


def test_move_and_resize_with_the_mouse(window):
    window.add("rect")
    canvas, element = window.canvas, window.canvas.selection
    x, w = element.x, element.w
    scale = canvas._scale()
    centre = canvas._box(element).center().toPoint()
    drag(canvas, centre, centre + QPoint(round(5 * scale), 0))
    assert element.x == pytest.approx(x + 5, abs=0.5)
    corner = canvas._box(element).bottomRight().toPoint()
    drag(canvas, corner, corner + QPoint(round(4 * scale), 0))
    assert element.w == pytest.approx(w + 4, abs=0.5)
    window.undo()
    window.undo()
    assert window.label.elements[0].x == x


def test_typing_updates_the_label_and_is_one_undo_step(window):
    window.add("text")
    editor = window.inspector.findChildren(QPlainTextEdit)[-1]
    editor.selectAll()
    QTest.keyClicks(editor, "Hello {name}")
    assert window.label.elements[0].text == "Hello {name}"
    window.undo()
    assert window.label.elements[0].text == "Text"


def test_delete_key_in_a_text_box_keeps_the_element(window):
    window.add("qr")
    window.activateWindow()
    edit = window.inspector.findChildren(QLineEdit)[0]
    edit.setFocus()
    edit.home(False)
    QTest.keyClick(edit, Qt.Key.Key_Delete)
    assert len(window.label.elements) == 1


def test_element_that_cannot_be_drawn_is_reported(window):
    window.add("barcode")
    window.canvas.selection.w = 2
    window.canvas.redraw()
    assert "too narrow" in window._problem.text()


def test_save_and_open(window):
    window.add("text")
    assert window._save_to("mine")
    assert not window.isWindowModified()
    assert store.load_template("mine") == window.label
    window.add("line")
    assert window.isWindowModified()


def test_new_from_design(window, monkeypatch):
    def choose(dialog):
        everything = dialog.list.count()
        dialog.category.setCurrentIndex(dialog.category.findText("Keys"))
        assert 0 < dialog.list.count() < everything
        return True

    monkeypatch.setattr(DesignDialog, "exec", choose)
    window.new_from_design()
    assert window.label == gallery.load(gallery.categories()["keys"][0])
    assert window.name is None  # saving asks for a name
    assert not window._problem.text()


def test_print(window, tmp_path):
    window.add("text")
    window.canvas.selection.text = "Hi {name}"
    dialog = PrintDialog(window.label, window.port, window)
    dialog.fields["name"].setText("Anna")
    dialog.copies.setValue(2)
    dialog.start()
    assert dialog._thread.wait(10_000)
    QApplication.processEvents()
    assert dialog._message.text() == "Printed."
    (page,) = (tmp_path / "printed").iterdir()
    assert page.name.endswith("x2.png")


def test_choose_printer(window, monkeypatch):
    monkeypatch.setattr(dialogs, "find_ports", lambda: ["/dev/ttyACM0"])
    monkeypatch.setattr(bluetooth, "find_names", lambda: ["B1-A1"])
    monkeypatch.setattr(window, "check_printer", lambda: None)
    dialog = PrinterDialog(window.port, window)
    assert dialog.port() == window.port  # the current choice stays selected
    assert dialog._thread.wait(10_000)
    QApplication.processEvents()
    assert dialog.list.count() == 4
    dialog.list.setCurrentRow(3)
    window._use_printer(dialog.port())
    assert (window.port, store.Config.load().printer) == ("bt:B1-A1", "bt:B1-A1")
    window._use_printer(None)
    assert store.Config.load().printer is None


def test_bluetooth_problem_is_shown_when_choosing(window, monkeypatch):
    def unavailable():
        raise BluetoothUnavailable("Bluetooth is off.")

    monkeypatch.setattr(bluetooth, "find_names", unavailable)
    dialog = PrinterDialog(None, window)
    assert dialog._thread.wait(10_000)
    QApplication.processEvents()
    assert dialog._message.text() == "Bluetooth is off."
    assert dialog.port() is None


def test_only_usb_is_checked_again_and_again(window, monkeypatch):
    checks, ports = [], []
    monkeypatch.setattr(window, "check_printer", lambda: checks.append(window.port))
    monkeypatch.setattr(app_module, "find_ports", lambda: ports)
    window._had_usb = False
    for port in ("bt:B1-A1", "bt", None):
        window.port = port
        window._poll_printer()
    assert checks == []
    ports.append("/dev/ttyACM0")
    window._poll_printer()
    ports.clear()
    window._poll_printer()  # unplugged, so look once more
    window._poll_printer()
    assert checks == [None, None]
