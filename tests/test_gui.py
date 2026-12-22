import os

import pytest

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
pytest.importorskip("PySide6.QtWidgets")

from PySide6.QtCore import QPoint, Qt
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication, QLineEdit, QMessageBox, QPlainTextEdit

from open_niimbot import store
from open_niimbot.gui.app import NEW_ELEMENTS, MainWindow
from open_niimbot.gui.dialogs import PrintDialog, WebsitesDialog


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


def test_websites(window, monkeypatch, tmp_path):
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path))
    warnings = []
    monkeypatch.setattr(QMessageBox, "warning", lambda *a: warnings.append(a[-1]))
    dialog = WebsitesDialog(window)
    dialog.address.setText("shop.example.com")
    dialog.allow()
    assert store.Config.load().allowed_origins == ["https://shop.example.com"]
    dialog.address.setText("ftp://x")
    dialog.allow()
    assert len(warnings) == 1
    dialog.list.setCurrentRow(0)
    dialog.remove()
    assert store.Config.load().allowed_origins == []
