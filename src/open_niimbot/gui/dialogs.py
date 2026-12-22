"""Dialogs for printing, templates and website access."""

from __future__ import annotations

from PySide6.QtCore import QThread, Signal
from PySide6.QtWidgets import (
    QDialog,
    QDialogButtonBox,
    QFormLayout,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QListWidget,
    QMessageBox,
    QProgressBar,
    QPushButton,
    QSpinBox,
    QVBoxLayout,
)

from .. import service, store
from ..errors import NiimbotError
from ..label import Label
from ..printer import MAX_PAGES, open_printer
from ..protocol import LabelType
from ..render import render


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


class WebsitesDialog(QDialog):
    """Manages which websites may print, and the background agent."""

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle("Printing from websites")
        self.setMinimumWidth(460)
        intro = QLabel(
            "Websites on this list may print on this computer. They can also see the names and "
            "fields of your templates, and the printer status."
        )
        intro.setWordWrap(True)
        self.list = QListWidget()
        self.address = QLineEdit(placeholderText="https://shop.example.com")
        self.address.returnPressed.connect(self.allow)
        allow = QPushButton("Allow", autoDefault=False)
        allow.clicked.connect(self.allow)
        remove = QPushButton("Remove", autoDefault=False)
        remove.clicked.connect(self.remove)
        row = QHBoxLayout()
        for widget in (self.address, allow, remove):
            row.addWidget(widget)
        self._agent = QLabel()
        self._agent.setWordWrap(True)
        self._toggle = QPushButton(autoDefault=False)
        self._toggle.clicked.connect(self._toggle_agent)
        close = QDialogButtonBox(QDialogButtonBox.StandardButton.Close)
        close.rejected.connect(self.reject)
        layout = QVBoxLayout(self)
        layout.addWidget(intro)
        layout.addWidget(self.list)
        layout.addLayout(row)
        layout.addWidget(self._agent)
        layout.addWidget(self._toggle)
        layout.addWidget(close)
        self._refresh()

    def _refresh(self) -> None:
        self.list.clear()
        self.list.addItems(store.Config.load().allowed_origins)
        installed = service.is_installed()
        self._agent.setText(
            "The print agent runs in the background and starts at login."
            if installed
            else "The print agent is not set up to run in the background. "
            "Websites need it to reach the printer."
        )
        self._toggle.setText("Turn off" if installed else "Turn on")

    def _attempt(self, action) -> bool:
        try:
            action()
        except NiimbotError as error:
            QMessageBox.warning(self, "Websites", str(error))
            return False
        self._refresh()
        return True

    def allow(self) -> None:
        def action() -> None:
            origin = store.normalize_origin(self.address.text())
            config = store.Config.load()
            if origin not in config.allowed_origins:
                config.allowed_origins.append(origin)
                config.save()

        if self._attempt(action):
            self.address.clear()

    def remove(self) -> None:
        item = self.list.currentItem()
        if item:
            config = store.Config.load()
            config.allowed_origins = [o for o in config.allowed_origins if o != item.text()]
            config.save()
            self._refresh()

    def _toggle_agent(self) -> None:
        self._attempt(service.uninstall if service.is_installed() else service.install)
