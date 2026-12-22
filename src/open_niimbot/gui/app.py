"""The main window of the label designer."""

from __future__ import annotations

import copy
import ctypes
import sys
from pathlib import Path

from PySide6.QtCore import Qt, QThread, QTimer, Signal
from PySide6.QtGui import QAction, QCloseEvent, QIcon, QKeySequence
from PySide6.QtWidgets import (
    QApplication,
    QDockWidget,
    QFileDialog,
    QInputDialog,
    QLabel,
    QMainWindow,
    QMessageBox,
    QScrollArea,
    QToolBar,
)

from .. import store
from ..errors import NiimbotError, PrinterBusy
from ..label import ELEMENT_TYPES, Element, Label
from ..menu import ICONS
from ..printer import find_ports, open_printer
from .canvas import Canvas
from .dialogs import DesignDialog, PrintDialog, PrinterDialog, TemplateDialog
from .inspector import TITLES, Inspector

STATUS_INTERVAL_MS = 15_000
UNDO_STEPS = 100
# Starting sizes in mm, and settings that differ from the model's defaults.
NEW_ELEMENTS = {
    "text": {"w": 30, "h": 7},
    "qr": {"w": 18, "h": 18},
    "barcode": {"w": 40, "h": 12},
    "image": {"w": 20, "h": 15},
    "rect": {"w": 25, "h": 12},
    "line": {"w": 30, "h": 1},
}


class StatusThread(QThread):
    result = Signal(str)

    def __init__(self, port: str | None, parent=None) -> None:
        super().__init__(parent)
        self._port = port

    def run(self) -> None:
        try:
            with open_printer(self._port, lock_timeout=0) as printer:
                status = printer.status()
        except PrinterBusy:
            self.result.emit("Printer: busy")
            return
        except NiimbotError as error:
            self.result.emit(str(error))
            return
        bluetooth = status.port.startswith("bt:")
        parts = [f"Printer: {status.model}{' (Bluetooth)' if bluetooth else ''}"]
        if status.lid_closed is False:
            parts.append("lid open")
        if status.labels_loaded is False:
            parts.append("no labels")
        if status.battery is not None:
            parts.append(f"battery {status.battery}%")
        if status.roll_total is not None and status.roll_used is not None:
            parts.append(f"{status.roll_used} of {status.roll_total} labels used")
        self.result.emit(", ".join(parts))


class MainWindow(QMainWindow):
    def __init__(self, port: str | None = None, watch_printer: bool = True) -> None:
        super().__init__()
        self.port = port or store.Config.load().printer
        self.name: str | None = None
        self.label = Label()
        self._saved = ""
        self._undo: list[str] = []
        self._redo: list[str] = []
        self._current = ""
        self._status_thread: StatusThread | None = None

        self.canvas = Canvas()
        self.setCentralWidget(self.canvas)
        self.inspector = Inspector()
        scroll = QScrollArea(widgetResizable=True)
        scroll.setWidget(self.inspector)
        scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        dock = QDockWidget("Properties")
        dock.setFeatures(QDockWidget.DockWidgetFeature.NoDockWidgetFeatures)
        dock.setMinimumWidth(320)
        dock.setWidget(scroll)
        self.addDockWidget(Qt.DockWidgetArea.RightDockWidgetArea, dock)

        self._problem = QLabel()
        self._problem.setStyleSheet("color: #d93025")
        self.statusBar().addWidget(self._problem, 1)
        self._printer_status = QLabel("Looking for the printer...")
        self.statusBar().addPermanentWidget(self._printer_status)

        self._build_actions()
        self.canvas.selected.connect(lambda element: self._inspect(element))
        self.canvas.edited.connect(self.inspector.refresh_geometry)
        self.canvas.edit_finished.connect(self._remember)
        self.canvas.problem.connect(self._problem.setText)
        self.inspector.changed.connect(self._inspector_changed)

        # Typing is grouped into one undo step per pause.
        self._typing = QTimer(self, singleShot=True, interval=400)
        self._typing.timeout.connect(self._remember)

        config = store.Config.load()
        self.set_label(Label(width=config.width, height=config.height), None)
        self.resize(1080, 640)

        if watch_printer:
            self._poll = QTimer(self, interval=STATUS_INTERVAL_MS)
            self._poll.timeout.connect(self._poll_printer)
            self._poll.start()
            self._had_usb = bool(find_ports())
            self.check_printer()

    def _build_actions(self) -> None:
        keys = QKeySequence.StandardKey

        def action(title, function, shortcut=None) -> QAction:
            item = QAction(title, self)
            item.triggered.connect(lambda: function())
            if shortcut is not None:
                item.setShortcut(shortcut)
            return item

        new = action("New", self.new, keys.New)
        design = action("New from design...", self.new_from_design, "Ctrl+Shift+N")
        open_ = action("Open template...", self.open, keys.Open)
        save = action("Save", self.save, keys.Save)
        save_as = action("Save as...", self.save_as, "Ctrl+Shift+S")
        import_ = action("Import file...", self.import_file)
        export = action("Export file...", self.export_file)
        print_ = action("Print...", self.print, keys.Print)
        quit_ = action("Quit", self.close, keys.Quit)
        self.undo_action = action("Undo", self.undo, keys.Undo)
        self.redo_action = action("Redo", self.redo, keys.Redo)
        duplicate = action("Duplicate", self.duplicate, "Ctrl+D")
        delete = action("Delete", self.delete, keys.Delete)
        front = action("Bring to front", lambda: self.reorder(True), "Ctrl+]")
        back = action("Send to back", lambda: self.reorder(False), "Ctrl+[")
        choose = action("Choose printer...", self.choose_printer)
        check = action("Check printer now", self.check_printer_now)

        file = self.menuBar().addMenu("&File")
        file.addActions([new, design, open_, save, save_as])
        file.addSeparator()
        file.addActions([import_, export])
        file.addSeparator()
        file.addActions([print_, quit_])
        edit = self.menuBar().addMenu("&Edit")
        edit.addActions([self.undo_action, self.redo_action])
        edit.addSeparator()
        edit.addActions([duplicate, delete, front, back])
        self.menuBar().addMenu("&Printer").addActions([choose, check])

        bar = QToolBar("Tools", movable=False)
        self.addToolBar(bar)
        bar.addActions([new, design, open_, save])
        bar.addSeparator()
        insert = self.menuBar().addMenu("&Insert")
        for kind, title in TITLES.items():
            item = action(title, lambda kind=kind: self.add(kind))
            insert.addAction(item)
            bar.addAction(item)
        bar.addSeparator()
        bar.addAction(print_)

    # The label and its history

    def set_label(self, label: Label, name: str | None) -> None:
        self.label, self.name = label, name
        self._saved = self._current = label.to_json()
        self._undo, self._redo = [], []
        self._show()

    def _show(self) -> None:
        self.canvas.show_label(self.label)
        self._inspect(None)
        self._update_state()

    def _inspect(self, element: Element | None) -> None:
        self.inspector.show_target(element or self.label)

    def _inspector_changed(self) -> None:
        self.canvas.redraw()
        self._typing.start()

    def _remember(self) -> None:
        """Record the current state as an undo step, if anything changed."""
        self._typing.stop()
        now = self.label.to_json()
        if now != self._current:
            self._undo = [*self._undo, self._current][-UNDO_STEPS:]
            self._redo = []
            self._current = now
        self._update_state()

    def _update_state(self) -> None:
        self.undo_action.setEnabled(bool(self._undo))
        self.redo_action.setEnabled(bool(self._redo))
        self.setWindowTitle(f"{self.name or 'New label'}[*] - OpenNiimbot")
        self.setWindowModified(self._current != self._saved)

    def _travel(self, source: list[str], target: list[str]) -> None:
        self._remember()
        if source:
            target.append(self._current)
            self._current = source.pop()
            self.label = Label.from_json(self._current)
            self._show()

    def undo(self) -> None:
        self._remember()
        self._travel(self._undo, self._redo)

    def redo(self) -> None:
        self._travel(self._redo, self._undo)

    # Elements

    def add(self, kind: str) -> None:
        element = ELEMENT_TYPES[kind](**NEW_ELEMENTS[kind])
        element.w = min(element.w, self.label.width - 2)
        element.h = min(element.h, self.label.height - 2)
        # Step new elements down so that they do not hide each other.
        offset = 2 + 2 * (len(self.label.elements) % 6)
        element.x = min(offset, self.label.width - element.w)
        element.y = min(offset, self.label.height - element.h)
        element.validate()
        self._insert(element)

    def _insert(self, element: Element) -> None:
        self.label.elements.append(element)
        self.canvas.redraw()
        self.canvas.select(element)
        self._remember()

    def duplicate(self) -> None:
        if self.canvas.selection:
            element = copy.copy(self.canvas.selection)
            element.x += 2
            element.y += 2
            self._insert(element)

    def _selected_index(self) -> int | None:
        for index, element in enumerate(self.label.elements):
            if element is self.canvas.selection:
                return index
        return None

    def delete(self) -> None:
        index = self._selected_index()
        if index is not None:
            del self.label.elements[index]
            self.canvas.select(None)
            self.canvas.redraw()
            self._remember()

    def reorder(self, to_front: bool) -> None:
        index = self._selected_index()
        if index is not None:
            element = self.label.elements.pop(index)
            self.label.elements.insert(len(self.label.elements) if to_front else 0, element)
            self.canvas.redraw()
            self._remember()

    # Files

    def _guard(self, action):
        """Run an action and show its error, if any. Returns True on success."""
        try:
            action()
            return True
        except (NiimbotError, OSError) as error:
            QMessageBox.warning(self, "OpenNiimbot", str(error))
            return False

    def _may_discard(self) -> bool:
        self._remember()
        if not self.isWindowModified():
            return True
        buttons = QMessageBox.StandardButton
        answer = QMessageBox.question(
            self,
            "Unsaved changes",
            "Save the changes to this label first?",
            buttons.Save | buttons.Discard | buttons.Cancel,
        )
        if answer == buttons.Save:
            return self.save()
        return answer == buttons.Discard

    def new(self) -> None:
        if self._may_discard():
            self.set_label(Label(width=self.label.width, height=self.label.height), None)

    def new_from_design(self) -> None:
        dialog = DesignDialog(self)
        if dialog.exec() and self._may_discard():
            self.set_label(dialog.label(), None)

    def open(self) -> None:
        if not store.list_templates():
            QMessageBox.information(self, "Open template", "There are no saved templates yet.")
            return
        if not self._may_discard():
            return
        dialog = TemplateDialog(self)
        if dialog.exec() and dialog.name():
            name = dialog.name()
            self._guard(lambda: self.set_label(store.load_template(name), name))

    def save(self) -> bool:
        return self._save_to(self.name) if self.name else self.save_as()

    def save_as(self) -> bool:
        name, accepted = QInputDialog.getText(
            self, "Save template", "Name (the command line uses it too):",
            text=self.name or "",
        )  # fmt: skip
        name = name.strip()
        if not accepted or not name:
            return False
        if name != self.name and name in store.list_templates():
            answer = QMessageBox.question(self, "Save template", f"Replace the template {name!r}?")
            if answer != QMessageBox.StandardButton.Yes:
                return False
        return self._save_to(name)

    def _save_to(self, name: str) -> bool:
        self._remember()
        if not self._guard(lambda: store.save_template(name, self.label)):
            return False
        self.name, self._saved = name, self._current
        self._update_state()
        return True

    def import_file(self) -> None:
        if not self._may_discard():
            return
        path, _ = QFileDialog.getOpenFileName(self, "Import label", "", "Labels (*.json)")
        if path:
            self._guard(
                lambda: self.set_label(Label.from_json(Path(path).read_text("utf-8")), None)
            )

    def export_file(self) -> None:
        name = f"{self.name or 'label'}.json"
        path, _ = QFileDialog.getSaveFileName(self, "Export label", name, "Labels (*.json)")
        if path:
            self._guard(lambda: Path(path).write_text(self.label.to_json(), "utf-8"))

    # Printer

    def print(self) -> None:
        self._remember()
        if self._problem.text():
            QMessageBox.warning(self, "Print", self._problem.text())
            return
        PrintDialog(copy.deepcopy(self.label), self.port, self).exec()
        self.check_printer()

    def choose_printer(self) -> None:
        dialog = PrinterDialog(self.port, self)
        if dialog.exec():
            self._guard(lambda: self._use_printer(dialog.port()))

    def _use_printer(self, port: str | None) -> None:
        config = store.Config.load()
        config.printer = port
        config.save()
        self.port = port
        self.check_printer_now()

    def _poll_printer(self) -> None:
        """Keep the status current, but only over USB.

        Connecting over Bluetooth this often would keep the printer from
        switching itself off, and phones from reaching it.
        """
        if self.port:
            if not self.port.startswith("bt"):
                self.check_printer()
            return
        has_usb = bool(find_ports())
        if has_usb or self._had_usb:
            self.check_printer()
        self._had_usb = has_usb

    def check_printer_now(self) -> None:
        self._printer_status.setText("Looking for the printer...")
        self.check_printer()

    def check_printer(self) -> None:
        if self._status_thread and self._status_thread.isRunning():
            return
        self._status_thread = StatusThread(self.port, self)
        self._status_thread.result.connect(self._printer_status.setText)
        self._status_thread.start()

    def closeEvent(self, event: QCloseEvent) -> None:
        if not self._may_discard():
            event.ignore()
            return
        # A search over Bluetooth can take a few seconds to end.
        self.hide()
        QApplication.processEvents()
        for thread in self.findChildren(QThread):
            thread.wait()
        event.accept()


def main() -> int:
    app = QApplication(sys.argv[:1])
    app.setApplicationName("OpenNiimbot")
    app.setDesktopFileName("open-niimbot")
    app.setWindowIcon(QIcon(str(ICONS / ("icon.ico" if sys.platform == "win32" else "icon.svg"))))
    if sys.platform == "win32":
        # Otherwise the taskbar shows the icon of Python.
        ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("OpenNiimbot")
    try:
        window = MainWindow()
    except NiimbotError as error:
        QMessageBox.critical(None, "OpenNiimbot", str(error))
        return 1
    window.show()
    return app.exec()
