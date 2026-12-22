"""Dialogs for printing, templates and choosing a printer."""

from __future__ import annotations

from PySide6.QtCore import QSize, Qt, QThread, Signal
from PySide6.QtGui import QIcon, QPixmap
from PySide6.QtWidgets import (
    QComboBox,
    QDialog,
    QDialogButtonBox,
    QFormLayout,
    QLabel,
    QLineEdit,
    QListWidget,
    QListWidgetItem,
    QMessageBox,
    QProgressBar,
    QPushButton,
    QSpinBox,
    QVBoxLayout,
)

from .. import gallery, store
from ..errors import NiimbotError
from ..label import Label
from ..printer import MAX_PAGES, find_ports, open_printer
from ..protocol import LabelType
from ..render import render
from .canvas import to_qimage


class PrintThread(QThread):
    progress = Signal(int, int)
    failed = Signal(str)

    def __init__(self, label: Label, copies: int, port: str | None, parent=None) -> None:
        super().__init__(parent)
        self._label, self._copies, self._port = label, copies, port

    def run(self) -> None:
        try:
            image = render(self._label)
            with open_printer(self._port) as printer:
                printer.print_pages(
                    [image],
                    copies=self._copies,
                    density=self._label.density,
                    label_type=LabelType[self._label.label_type.upper()],
                    progress=self.progress.emit,
                )
        except NiimbotError as error:
            self.failed.emit(str(error))
        except Exception as error:
            self.failed.emit(f"Unexpected error: {error!r}")


class PrintDialog(QDialog):
    """Asks for field values and copies, then prints."""

    def __init__(self, label: Label, port: str | None, parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle("Print")
        self.setMinimumWidth(380)
        self._label, self._port = label, port
        self._thread: PrintThread | None = None
        self._error = ""

        layout = QVBoxLayout(self)
        form = QFormLayout()
        layout.addLayout(form)
        self.fields: dict[str, QLineEdit] = {}
        for name in label.field_names():
            self.fields[name] = QLineEdit()
            self.fields[name].setPlaceholderText("leave empty for blank")
            form.addRow(name, self.fields[name])
        self.copies = QSpinBox(minimum=1, maximum=MAX_PAGES)
        form.addRow("Copies", self.copies)
        self._message = QLabel()
        self._message.setWordWrap(True)
        layout.addWidget(self._message)
        self._bar = QProgressBar()
        self._bar.hide()
        layout.addWidget(self._bar)
        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Close)
        self.print_button = buttons.addButton("Print", QDialogButtonBox.ButtonRole.ActionRole)
        self.print_button.setDefault(True)
        self.print_button.clicked.connect(self.start)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)

    def start(self) -> None:
        filled = self._label.fill({name: edit.text() for name, edit in self.fields.items()})
        self.print_button.setEnabled(False)
        self._error = ""
        self._message.setText("Printing...")
        self._bar.setRange(0, 0)  # busy, until the first label is out
        self._bar.show()
        self._thread = PrintThread(filled, self.copies.value(), self._port, self)
        self._thread.progress.connect(self._show_progress)
        self._thread.failed.connect(self._fail)
        self._thread.finished.connect(self._finish)
        self._thread.start()

    def _show_progress(self, done: int, total: int) -> None:
        if done:
            self._bar.setRange(0, total)
            self._bar.setValue(done)

    def _fail(self, message: str) -> None:
        self._error = message

    def _finish(self) -> None:
        self._bar.hide()
        self.print_button.setEnabled(True)
        self._message.setText(self._error or "Printed.")

    def reject(self) -> None:
        # Closing halfway would cut the job off.
        if self._thread and self._thread.isRunning():
            self._message.setText("Still printing, please wait.")
            return
        super().reject()


class TemplateDialog(QDialog):
    """Lets the user pick a saved template."""

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle("Open template")
        self.list = QListWidget()
        self.list.addItems(store.list_templates())
        self.list.setCurrentRow(0)
        self.list.itemDoubleClicked.connect(self.accept)
        delete = QPushButton("Delete")
        delete.clicked.connect(self._delete)
        buttons = QDialogButtonBox(
            QDialogButtonBox.StandardButton.Open | QDialogButtonBox.StandardButton.Cancel
        )
        buttons.addButton(delete, QDialogButtonBox.ButtonRole.DestructiveRole)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout = QVBoxLayout(self)
        layout.addWidget(self.list)
        layout.addWidget(buttons)

    def name(self) -> str | None:
        item = self.list.currentItem()
        return item.text() if item else None

    def _delete(self) -> None:
        name = self.name()
        if not name:
            return
        answer = QMessageBox.question(self, "Delete template", f"Delete the template {name!r}?")
        if answer == QMessageBox.StandardButton.Yes:
            store.delete_template(name)
            self.list.takeItem(self.list.currentRow())


class DesignDialog(QDialog):
    """Lets the user start from one of the ready-made designs."""

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle("New from design")
        self.resize(940, 640)
        self.category = QComboBox()
        self.category.addItem("All designs", list(gallery.categories()))
        for category in gallery.categories():
            self.category.addItem(category.capitalize(), [category])
        self.category.currentIndexChanged.connect(self._show)
        self.list = QListWidget()
        self.list.setViewMode(QListWidget.ViewMode.IconMode)
        self.list.setResizeMode(QListWidget.ResizeMode.Adjust)
        self.list.setMovement(QListWidget.Movement.Static)
        self.list.setIconSize(QSize(200, 130))
        self.list.setSpacing(8)
        self.list.setStyleSheet("QListWidget { background: #dcdcdc; color: black }")
        self.list.itemDoubleClicked.connect(self.accept)
        buttons = QDialogButtonBox(
            QDialogButtonBox.StandardButton.Open | QDialogButtonBox.StandardButton.Cancel
        )
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout = QVBoxLayout(self)
        layout.addWidget(self.category)
        layout.addWidget(self.list)
        layout.addWidget(buttons)
        self._show()

    def _show(self) -> None:
        self.list.clear()
        for category in self.category.currentData():
            for name in gallery.categories()[category]:
                image = to_qimage(render(gallery.load(name).fill_samples()))
                picture = QPixmap.fromImage(image).scaled(
                    self.list.iconSize(),
                    Qt.AspectRatioMode.KeepAspectRatio,
                    Qt.TransformationMode.SmoothTransformation,
                )
                item = QListWidgetItem(QIcon(picture), gallery.title(name))
                item.setData(Qt.ItemDataRole.UserRole, name)
                self.list.addItem(item)
        self.list.setCurrentRow(0)

    def label(self) -> Label:
        return gallery.load(self.list.currentItem().data(Qt.ItemDataRole.UserRole))


class SearchThread(QThread):
    found = Signal(list)
    failed = Signal(str)

    def run(self) -> None:
        from .. import bluetooth

        self.found.emit(find_ports())
        try:
            self.found.emit([f"bt:{name}" for name in bluetooth.find_names()])
        except NiimbotError as error:
            self.failed.emit(str(error))


class PrinterDialog(QDialog):
    """Lets the user pick a printer on USB or in Bluetooth range."""

    def __init__(self, port: str | None, parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle("Choose printer")
        self.setMinimumWidth(420)
        self.list = QListWidget()
        self._add("Automatic (USB, or else Bluetooth)", None)
        if port:
            self._add_port(port)
        self.list.setCurrentRow(self.list.count() - 1)
        self.list.itemDoubleClicked.connect(self.accept)
        self._message = QLabel()
        self._message.setWordWrap(True)
        self._message.setMinimumHeight(2 * self.fontMetrics().lineSpacing())
        self._again = QPushButton("Search again", autoDefault=False)
        self._again.clicked.connect(self.search)
        buttons = QDialogButtonBox(
            QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel
        )
        buttons.addButton(self._again, QDialogButtonBox.ButtonRole.ActionRole)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout = QVBoxLayout(self)
        layout.addWidget(self.list)
        layout.addWidget(self._message)
        layout.addWidget(buttons)
        self.search()

    def port(self) -> str | None:
        return self.list.currentItem().data(Qt.ItemDataRole.UserRole)

    def search(self) -> None:
        self._again.setEnabled(False)
        self._error = ""
        self._message.setText("Searching...")
        self._thread = SearchThread(self)
        self._thread.found.connect(self._add_ports)
        self._thread.failed.connect(self._fail)
        self._thread.finished.connect(self._finish)
        self._thread.start()

    def _add(self, text: str, port: str | None) -> None:
        item = QListWidgetItem(text)
        item.setData(Qt.ItemDataRole.UserRole, port)
        self.list.addItem(item)

    def _add_port(self, port: str) -> None:
        known = [
            self.list.item(row).data(Qt.ItemDataRole.UserRole) for row in range(self.list.count())
        ]
        if port not in known:
            bluetooth = port.startswith("bt:")
            self._add(f"{port[3:]} (Bluetooth)" if bluetooth else port, port)

    def _add_ports(self, ports: list[str]) -> None:
        for port in ports:
            self._add_port(port)

    def _fail(self, message: str) -> None:
        self._error = message

    def _finish(self) -> None:
        self._again.setEnabled(True)
        self._message.setText(
            self._error
            or "Printer missing? Switch it on, and disconnect it from the Niimbot phone app."
        )
