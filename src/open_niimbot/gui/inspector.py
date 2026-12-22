"""The side panel that edits the selected element, or the label itself."""

from __future__ import annotations

from pathlib import Path

from PySide6.QtCore import QSignalBlocker, Signal
from PySide6.QtGui import QFont
from PySide6.QtWidgets import (
    QCheckBox,
    QComboBox,
    QDoubleSpinBox,
    QFileDialog,
    QFontComboBox,
    QFormLayout,
    QLabel,
    QLineEdit,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QSpinBox,
    QVBoxLayout,
    QWidget,
)

from ..errors import LabelError
from ..label import MAX_HEIGHT, MAX_WIDTH, Element, Label, Picture, encode_data_uri

IMAGE_KINDS = {"jpg": "jpeg"}
TITLES = {
    "text": "Text", "qr": "QR code", "barcode": "Barcode",
    "image": "Picture", "rect": "Box", "line": "Line",
}  # fmt: skip
CHOICE_TITLES = {
    "align": "Align", "valign": "Position", "error_correction": "Robustness",
    "format": "Type", "mode": "Shading", "fit": "Fit",
}  # fmt: skip
WORDS = {
    "code128": "Code 128", "code39": "Code 39", "ean13": "EAN-13", "ean8": "EAN-8",
    "upca": "UPC-A", "itf": "ITF", "threshold": "Black and white", "dither": "Dots (photos)",
    "contain": "Keep proportions", "stretch": "Fill the box", "gaps": "Labels with gaps",
    "black_mark": "Black marks", "transparent": "Transparent labels",
    "L": "Low", "M": "Medium", "Q": "High", "H": "Highest",
}  # fmt: skip


class Inspector(QWidget):
    changed = Signal()

    def __init__(self) -> None:
        super().__init__()
        self._layout = QVBoxLayout(self)
        self._layout.setContentsMargins(12, 12, 12, 12)
        self._content: QWidget | None = None
        self._geometry: dict[str, QDoubleSpinBox] = {}
        self._target: Element | Label | None = None

    def show_target(self, target: Element | Label) -> None:
        self._target = target
        if self._content:
            self._content.hide()
            self._content.deleteLater()
        self._content = QWidget()
        self._geometry = {}
        form = QFormLayout(self._content)
        form.setContentsMargins(0, 0, 0, 0)
        title = QLabel("Label" if isinstance(target, Label) else TITLES[target.kind])
        font = title.font()
        font.setBold(True)
        title.setFont(font)
        form.addRow(title)
        if isinstance(target, Label):
            self._label_rows(form, target)
        else:
            self._element_rows(form, target)
        self._layout.insertWidget(0, self._content)
        self._layout.addStretch()

    def refresh_geometry(self) -> None:
        """Show positions after the element was dragged."""
        for name, box in self._geometry.items():
            with QSignalBlocker(box):
                box.setValue(getattr(self._target, name))

    # Rows

    def _set(self, name: str, value) -> None:
        setattr(self._target, name, value)
        self.changed.emit()

    def _number(self, form, title, name, low, high, step=0.5, suffix=" mm") -> QDoubleSpinBox:
        box = QDoubleSpinBox(minimum=low, maximum=high, singleStep=step, suffix=suffix)
        box.setDecimals(2)
        box.setValue(getattr(self._target, name))
        box.valueChanged.connect(lambda value: self._set(name, value))
        form.addRow(title, box)
        return box

    def _choice(self, form, title, name, options) -> None:
        box = QComboBox()
        for option in options:
            box.addItem(WORDS.get(option, str(option).capitalize()), option)
        box.setCurrentIndex(options.index(getattr(self._target, name)))
        box.currentIndexChanged.connect(lambda i: self._set(name, options[i]))
        form.addRow(title, box)

    def _check(self, form, title, name) -> None:
        box = QCheckBox(title)
        box.setChecked(getattr(self._target, name))
        box.toggled.connect(lambda value: self._set(name, value))
        form.addRow("", box)

    def _label_rows(self, form: QFormLayout, label: Label) -> None:
        self._number(form, "Width", "width", 5, MAX_WIDTH, 1)
        self._number(form, "Height", "height", 5, MAX_HEIGHT, 1)
        self._choice(form, "Material", "label_type", ("gaps", "black_mark", "transparent"))
        density = QSpinBox(minimum=1, maximum=5, value=label.density)
        density.valueChanged.connect(lambda value: self._set("density", value))
        form.addRow("Darkness", density)
        names = label.field_names()
        if names:
            form.addRow(QLabel("\nExample values, for this preview only:"))
        for name in names:
            edit = QLineEdit(label.samples.get(name, ""))
            edit.textChanged.connect(lambda text, name=name: self._set_sample(name, text))
            form.addRow(name, edit)
        if not names:
            hint = QLabel(
                "\nWrite {name} in a text or code to make a field that is filled in when printing."
            )
            hint.setWordWrap(True)
            form.addRow(hint)

    def _set_sample(self, name: str, text: str) -> None:
        self._target.samples[name] = text
        self.changed.emit()

    def _element_rows(self, form: QFormLayout, element: Element) -> None:
        if element.kind == "text":
            editor = QPlainTextEdit(element.text)
            editor.setFixedHeight(90)
            editor.textChanged.connect(lambda: self._set("text", editor.toPlainText()))
            form.addRow(editor)
            fonts = QFontComboBox()
            if element.font != "sans":
                fonts.setCurrentFont(QFont(element.font))
            else:
                fonts.setCurrentIndex(-1)
                fonts.setEditText("Default")
            fonts.currentFontChanged.connect(lambda font: self._set("font", font.family()))
            form.addRow("Font", fonts)
            self._number(form, "Size", "size", 3, 400, 1, " pt")
            self._check(form, "Bold", "bold")
            self._check(form, "Italic", "italic")
            self._check(form, "Shrink to fit", "shrink")
            self._check(form, "White on black", "inverted")
        elif element.content:
            edit = QLineEdit(getattr(element, element.content))
            edit.textChanged.connect(lambda text: self._set(element.content, text))
            form.addRow("Content", edit)
        elif isinstance(element, Picture):
            button = QPushButton("Choose picture...")
            button.clicked.connect(self._choose_picture)
            form.addRow(button)

        for name, options in element.choices.items():
            self._choice(form, CHOICE_TITLES[name], name, options)
        if element.kind == "barcode":
            self._check(form, "Show the number", "show_text")
        if isinstance(element, Picture):
            level = QSpinBox(minimum=1, maximum=255, value=element.threshold)
            level.valueChanged.connect(lambda value: self._set("threshold", value))
            form.addRow("Black level", level)
        if hasattr(element, "thickness"):
            self._number(form, "Thickness", "thickness", 0.1, 20, 0.1)
        if hasattr(element, "radius"):
            self._number(form, "Round corners", "radius", 0, 50)
        if hasattr(element, "filled"):
            self._check(form, "Filled", "filled")

        limit = 2 * MAX_HEIGHT
        for title, name, low in (("X", "x", -limit), ("Y", "y", -limit), ("Width", "w", 0.25),
                                 ("Height", "h", 0.25)):  # fmt: skip
            self._geometry[name] = self._number(form, title, name, low, limit)
        self._choice(form, "Rotation", "rotation", (0, 90, 180, 270))

    def _choose_picture(self) -> None:
        name, _ = QFileDialog.getOpenFileName(
            self, "Choose a picture", "", "Pictures (*.png *.jpg *.jpeg *.gif *.bmp *.webp)"
        )
        if name:
            self.load_picture(Path(name))

    def load_picture(self, path: Path) -> None:
        kind = path.suffix.lower().lstrip(".")
        try:
            src = encode_data_uri(path.read_bytes(), IMAGE_KINDS.get(kind, kind))
        except (OSError, LabelError) as error:
            QMessageBox.warning(self, "Picture", str(error))
            return
        self._set("src", src)
